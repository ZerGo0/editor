//! Nodes: plain values that describe UI, built with free functions and chained methods.
//!
//! A `Node` is a small handle into the arena of the view that is rendering. `render`
//! (and list item builders) set the arena up; building a node anywhere else panics.

use crate::app::{Cx, Entity, View};
use crate::event::Event;
use crate::geom::{Rect, Size};
use crate::style::*;
use std::any::{Any, TypeId};
use std::cell::{Cell, RefCell};
use std::fmt::{Display, Write};
use std::hash::{Hash, Hasher};
use std::ops::Range;
#[cfg(not(target_arch = "wasm32"))]
use std::rc::Rc;
use std::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, Once, OnceLock};

pub(crate) const NONE: u32 = u32::MAX;

/// A piece of UI. Build with `row()`, `col()`, `text(..)`, etc., then chain methods.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use = "a node does nothing until it's returned from render or added with .child()"]
pub struct Node {
    pub(crate) idx: u32,
    pub(crate) serial: u32,
}

/// One change to a field's text: put `replacement` over `range`, then select `selection`. Byte offsets; `selection` is in the new text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub range: Range<usize>,
    pub replacement: String,
    pub selection: Range<usize>,
}

/// A range into a tree's string buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Str {
    pub start: u32,
    pub len: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ImageSrc {
    Path(Str),
    Symbol(Str),
    /// Encoded bytes that live for the whole program (`include_bytes!`).
    Bytes(&'static [u8]),
    /// Index into `Tree::pixels`.
    Pixels(u32),
}

/// How a virtual collection places its items.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Collection {
    /// One column of fixed-height rows.
    List { item_height: f32 },
    /// Columns at least `column_width` wide; items are `item_height` tall, or sized by `aspect` (masonry).
    Masonry { column_width: f32, item_height: f32, aspect: u32 },
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Kind {
    Box,
    Text(Str),
    Image(ImageSrc),
    /// `line_style` is `line_style_id`'s number.
    Input { value: Str, placeholder: Str, multiline: bool, line_style: u16, edit: Option<EditFn> },
    Items { count: u32, layout: Collection, item: u32 },
    View { entity: u32, generation: u32, render: RenderFn },
    Canvas(u32),
    /// A hosted AppKit or UIKit control. The browser's `NativeControl` is uninhabited.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code, reason = "shared layout matches this variant but web cannot construct it"))]
    Native(crate::platform::native::NativeControl),
}

/// How a node takes part in hit testing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Hit {
    /// The topmost one under the pointer gets the event.
    #[default]
    Target,
    /// Looked through, and so is what's inside it unless that's interactive.
    Pass,
    /// A target with or without handlers, hiding what's beneath it, its ancestors included, from
    /// everything but scrolling.
    Opaque,
}

/// What a node is, to assistive tech: `.ax(Role::Checkbox)`. Nodes get one from what they are (text,
/// a clickable box, an input, a list), and `Role::Auto` leaves that alone. The names are
/// NSAccessibility's roles without the `AX`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
    /// Whatever the node's kind and handlers say: text is static text, a box with `on_click` a button.
    #[default]
    Auto,
    /// A button (`AXButton`); `button(..)` boxes are.
    Button,
    /// A checkbox (`AXCheckBox`); `.ax_value(1)` when checked.
    Checkbox,
    /// A radio button (`AXRadioButton`).
    Radio,
    /// A pop-up button (`AXPopUpButton`), whose `.ax_value(..)` is the chosen title.
    PopUpButton,
    /// A button that opens a menu (`AXMenuButton`).
    MenuButton,
    /// A text field (`AXTextField`); inputs are.
    TextField,
    /// Static text (`AXStaticText`); text nodes are.
    StaticText,
    /// A picture (`AXImage`).
    Image,
    /// A set of related elements (`AXGroup`); a box with a `.label(..)` is.
    Group,
    /// A scrolling container (`AXScrollArea`).
    ScrollArea,
    /// A list (`AXList`); `list(n)` is.
    List,
    /// An outline of disclosable rows (`AXOutline`).
    Outline,
    /// A table (`AXTable`).
    Table,
    /// A row of an outline or table (`AXRow`); `.ax_level(n)` is its disclosure level.
    Row,
    /// A column of a table (`AXColumn`).
    Column,
    /// A cell of a table row (`AXCell`).
    Cell,
    /// A slider (`AXSlider`), its `.ax_value(..)` the number.
    Slider,
    /// A stepper (`AXIncrementor`).
    Incrementor,
    /// Tabs and the pane they show (`AXTabGroup`).
    TabGroup,
    /// A toolbar (`AXToolbar`).
    Toolbar,
    /// Panes divided by splitters (`AXSplitGroup`).
    SplitGroup,
    /// The divider between panes (`AXSplitter`).
    Splitter,
    /// A triangle that opens a row (`AXDisclosureTriangle`).
    DisclosureTriangle,
    /// A scroll bar (`AXScrollBar`).
    ScrollBar,
    /// A progress bar or spinner (`AXProgressIndicator`).
    ProgressIndicator,
    /// A colour well (`AXColorWell`).
    ColorWell,
    /// A combo box (`AXComboBox`).
    ComboBox,
    /// A link (`AXLink`).
    Link,
    /// Any other role by its NSAccessibility name, such as `Role::Other("AXSheet")`.
    Other(&'static str),
}

impl Role {
    const FIXED: &[Role] = &[
        Self::Auto, Self::Button, Self::Checkbox, Self::Radio, Self::PopUpButton, Self::MenuButton,
        Self::TextField, Self::StaticText, Self::Image, Self::Group, Self::ScrollArea, Self::List,
        Self::Outline, Self::Table, Self::Row, Self::Column, Self::Cell, Self::Slider, Self::Incrementor,
        Self::TabGroup, Self::Toolbar, Self::SplitGroup, Self::Splitter, Self::DisclosureTriangle,
        Self::ScrollBar, Self::ProgressIndicator, Self::ColorWell, Self::ComboBox, Self::Link,
    ];

    /// The NSAccessibility role string; empty for `Auto`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn name(self) -> &'static str {
        match self {
            Role::Auto => "",
            Role::Button => "AXButton",
            Role::Checkbox => "AXCheckBox",
            Role::Radio => "AXRadioButton",
            Role::PopUpButton => "AXPopUpButton",
            Role::MenuButton => "AXMenuButton",
            Role::TextField => "AXTextField",
            Role::StaticText => "AXStaticText",
            Role::Image => "AXImage",
            Role::Group => "AXGroup",
            Role::ScrollArea => "AXScrollArea",
            Role::List => "AXList",
            Role::Outline => "AXOutline",
            Role::Table => "AXTable",
            Role::Row => "AXRow",
            Role::Column => "AXColumn",
            Role::Cell => "AXCell",
            Role::Slider => "AXSlider",
            Role::Incrementor => "AXIncrementor",
            Role::TabGroup => "AXTabGroup",
            Role::Toolbar => "AXToolbar",
            Role::SplitGroup => "AXSplitGroup",
            Role::Splitter => "AXSplitter",
            Role::DisclosureTriangle => "AXDisclosureTriangle",
            Role::ScrollBar => "AXScrollBar",
            Role::ProgressIndicator => "AXProgressIndicator",
            Role::ColorWell => "AXColorWell",
            Role::ComboBox => "AXComboBox",
            Role::Link => "AXLink",
            Role::Other(name) => name,
        }
    }

    /// A control: one element, whose text and pictures are its label rather than children.
    pub(crate) fn is_control(self) -> bool {
        matches!(
            self,
            Role::Button
                | Role::Checkbox
                | Role::Radio
                | Role::PopUpButton
                | Role::MenuButton
                | Role::Slider
                | Role::Incrementor
                | Role::DisclosureTriangle
                | Role::ColorWell
                | Role::ComboBox
                | Role::Link
        )
    }

    /// Whether `AXValue` is a number for this role, as AppKit's controls report it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn has_number_value(self) -> bool {
        matches!(
            self,
            Role::Checkbox | Role::Radio | Role::Slider | Role::Incrementor | Role::ScrollBar | Role::Splitter | Role::ProgressIndicator | Role::DisclosureTriangle
        )
    }
}

/// A node's accessibility details and tooltip; `NodeData::ax` indexes `Tree::ax`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Ax {
    pub label: Str,
    /// The system tooltip's text, empty for none.
    pub tooltip: Str,
    pub id: Str,
    pub value: Option<Str>,
    pub subrole: &'static str,
    pub level: Option<i32>,
    pub selected: Option<bool>,
    /// Assistive tech is told it can't be used.
    pub disabled: bool,
    /// The node and everything in it is left out.
    pub hidden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HandlerKind {
    #[cfg(all(feature = "preheat", target_os = "macos"))]
    Preload,
    Press,
    Click,
    RightClick,
    Pinch,
    Change,
    Adjust,
    AxSelect,
    AxAction,
    Commit,
    Focus,
    Blur,
    Key,
    KeyUp,
    AnyKey,
    Drop,
    Hover,
    Drag,
    MiddleDrag,
    DragOver,
    Scroll,
    Wheel,
    Move,
}

/// Renders a type-erased view value. One per view type, created where the type is known.
pub(crate) type RenderFn = fn(&mut dyn Any, &mut Cx) -> Node;

/// Handles an editing command for an input: the field's text and selection, and the AppKit selector name.
pub(crate) type EditFn = fn(&str, Range<usize>, &str) -> Option<TextEdit>;

/// How an editor draws one line of its text (`Node::line_style`). The default changes nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LineStyle {
    /// The byte length of the line's prefix that wrapped rows align after: a hanging indent. 0 aligns them with the line's start.
    pub hang: usize,
    /// How many of the line's leading spaces to widen, and the points each advances.
    pub indent: (usize, f32),
    /// The byte offset of one character and the one drawn in its place, of the same UTF-16 length. The text keeps its own.
    pub marker: Option<(usize, char)>,
}

pub(crate) type LineStyleFn = fn(&str) -> LineStyle;

thread_local! {
    /// The functions given to `Node::line_style`, once each. A node, a field and a shaped string name one by
    /// its number here from 1, which fits where 0, for none, costs them nothing.
    static LINE_STYLES: RefCell<Vec<LineStyleFn>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn line_style_id(f: LineStyleFn) -> u16 {
    LINE_STYLES.with_borrow_mut(|fns| {
        let i = fns.iter().position(|g| std::ptr::fn_addr_eq(*g, f)).unwrap_or_else(|| {
            fns.push(f);
            fns.len() - 1
        });
        u16::try_from(i + 1).expect("an app has fewer than 65535 line style functions")
    })
}

/// The function `line_style_id` numbered `id`.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn line_style_fn(id: u16) -> LineStyleFn {
    LINE_STYLES.with_borrow(|fns| fns[id as usize - 1])
}

pub(crate) fn render_fn<T: View>() -> RenderFn {
    |v, cx| v.downcast_mut::<T>().expect("render called with the wrong view type").render(cx)
}

/// A hosted view's `on_change`, shared past its tree's next render (platform/native.rs).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type HandlerFn = Rc<dyn Fn(&mut dyn Any, &Event, &mut Cx)>;

pub(crate) struct Handler {
    pub next: u32,
    pub kind: HandlerKind,
    /// The key chord for `Key` handlers, e.g. "cmd-f", or the name of a custom AX action.
    pub chord: Str,
    /// The view type the closure expects, checked before it runs.
    pub expects: (TypeId, &'static str),
    /// The closure, in `Tree::handler_fns`; run it with `Tree::run_handler`.
    f: Packed<HandlerCall>,
}

/// Where a closure sits in its `Closures`, and the fn that calls it.
#[derive(Clone, Copy)]
struct Packed<C> {
    at: u32,
    call: C,
}

type HandlerCall = unsafe fn(&Closures, u32, &mut dyn Any, &Event, &mut Cx);
#[cfg(all(feature = "preheat", target_os = "macos"))]
pub(crate) struct PreloadHandler(Rc<Closures>, Packed<HandlerCall>);

#[cfg(all(feature = "preheat", target_os = "macos"))]
impl PreloadHandler {
    pub fn cancel(&self, value: &mut dyn Any, cx: &mut Cx) {
        let event = Event { phase: crate::Phase::Cancelled, ..Event::default() };
        // SAFETY: the packed function and its buffer were retained together by `preload_handler`.
        unsafe { (self.1.call)(&self.0, self.1.at, value, &event, cx) }
    }
}

type ItemCall = unsafe fn(&Closures, u32, &dyn Any, usize) -> Node;
/// Read the masonry ratios, returning true only if the count and all bits match.
/// One call per read, so the view is downcast once and the closure inlines into the loop.
type AspectCall = unsafe fn(&Closures, u32, &dyn Any, &mut Vec<f32>, usize) -> bool;
type CanvasCall = unsafe fn(&Closures, u32, &mut crate::canvas::Canvas, Rect);

/// The unit `Closures::buf` grows by: 16 bytes, 16-aligned on Apple silicon.
type Chunk = std::mem::MaybeUninit<u128>;

/// Drops the closure at the pointer in place.
type DropFn = unsafe fn(*mut u8);

/// A tree's closures of one kind packed into one buffer instead of a box each, so a re-render that
/// makes the same closures reuses the buffer and allocates nothing. Each closure is dropped when
/// the tree is cleared or dropped, in the order they were made, as a box each would be.
#[derive(Default)]
struct Closures {
    buf: Vec<Chunk>,
    /// The start of each closure that has drop glue, and the fn that drops it.
    drops: Vec<(u32, DropFn)>,
    /// The closures can hold anything, so this stays on the main thread.
    _not_send: std::marker::PhantomData<*const ()>,
}

impl Closures {
    /// Whether an `F` is aligned past `Chunk`, so it goes in a box that goes in the buffer.
    const fn boxes<F>() -> bool {
        align_of::<F>() > align_of::<Chunk>()
    }

    /// Moves `f` into the buffer and returns where it starts; read it back with `get::<F>`.
    fn push<F: 'static>(&mut self, f: F) -> u32 {
        if Self::boxes::<F>() { self.write(Box::new(f)) } else { self.write(f) }
    }

    fn write<F>(&mut self, f: F) -> u32 {
        assert!(!Self::boxes::<F>());
        unsafe fn drop_at<F>(p: *mut u8) {
            // SAFETY: `p` is where `write` wrote an `F`, and `clear` drops each one once.
            unsafe { p.cast::<F>().drop_in_place() }
        }
        let at = self.buf.len();
        self.buf.resize(at + size_of::<F>().div_ceil(size_of::<Chunk>()), Chunk::uninit());
        // SAFETY: the chunks from `at` hold at least `size_of::<F>()` bytes, aligned for `F` (asserted
        // above), and nothing else lives there. Moving the buffer moves `F` with it, which is fine.
        unsafe { self.buf.as_mut_ptr().add(at).cast::<F>().write(f) };
        if std::mem::needs_drop::<F>() {
            self.drops.push((at as u32, drop_at::<F>));
        }
        at as u32
    }

    /// The closure `push::<F>` returned `at` for.
    ///
    /// # Safety
    /// `at` came from `push::<F>` on this buffer since it was last cleared.
    unsafe fn get<F>(&self, at: u32) -> &F {
        let p = self.buf.as_ptr().wrapping_add(at as usize);
        // SAFETY: per the contract, a live `F` (or a box holding it) starts at `p`, and it stays
        // until `clear`, which needs `&mut self`.
        unsafe { if Self::boxes::<F>() { &*p.cast::<Box<F>>() } else { &*p.cast::<F>() } }
    }

    /// Drops every closure, keeping the buffer.
    fn clear(&mut self) {
        for (at, drop) in self.drops.drain(..) {
            // SAFETY: each entry is a live closure `write` wrote at `at`, dropped only here.
            unsafe { drop(self.buf.as_mut_ptr().add(at as usize).cast()) };
        }
        self.buf.clear();
    }
}

impl Drop for Closures {
    fn drop(&mut self) {
        self.clear();
    }
}

/// The `this` type of a handler in library code hosted under many views, which can't name the one
/// rendering it: `.on_right_click(|_: &mut AnyView, e, cx| ..)`. It runs under any view, with this
/// empty placeholder in place of the view's value.
pub struct AnyView;

/// A list item builder plus the view type it expects.
pub(crate) struct Item {
    pub expects: (TypeId, &'static str),
    /// The builder, in `Tree::item_fns`; run it with `Tree::build_item`.
    f: Packed<ItemCall>,
}

fn type_of<V: 'static>() -> (TypeId, &'static str) {
    (TypeId::of::<V>(), std::any::type_name::<V>())
}

/// The target of `node.style`. Keep the cached predicates beside the layout stamp,
/// not on the last cache line of the style. Valid until the next private edit.
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct Styled {
    layout_stamp: u64,
    fixed: bool,
    pub(crate) plain_grow: bool,
    paint: Option<crate::paint::StyleFlags>,
    pub style: Style,
}

impl Styled {
    fn new(style: Style) -> Self {
        Self {
            layout_stamp: Self::stamp(&style), fixed: Self::fixed(&style), plain_grow: Self::plain_grow(&style),
            paint: Some(crate::paint::StyleFlags::of(&style)), style,
        }
    }

    fn plain_grow(s: &Style) -> bool {
        s.grow == 1.0 && s.shrink == 1.0 && s.position == Position::Relative
            && matches!(s.align_self, None | Some(Align::Stretch))
            && matches!((s.w, s.h, s.min_w, s.min_h, s.max_w, s.max_h),
                (Len::Auto, Len::Auto, Len::Auto, Len::Auto, Len::Auto, Len::Auto))
            && s.margin == [0.0; 4] && s.border == [0.0; 4] && !(s.aspect > 0.0 && s.aspect.is_finite())
    }

    fn fixed(s: &Style) -> bool {
        matches!((s.w, s.h), (Len::Px(w), Len::Px(h)) if w.is_finite() && w >= 0.0 && h.is_finite() && h >= 0.0 && s.aspect == 0.0)
    }

    #[inline]
    pub(crate) fn paint_flags(&self) -> crate::paint::StyleFlags {
        self.paint.unwrap_or_else(|| crate::paint::StyleFlags::of(&self.style))
    }

    fn stamp(s: &Style) -> u64 {
        let mut h = BuildStamp(0);
        for len in [s.w, s.h, s.min_w, s.min_h, s.max_w, s.max_h] {
            h.word(match len {
                Len::Auto => 0,
                Len::Px(v) => (1 << 32) | v.to_bits() as u64,
                Len::Frac(v) => (2 << 32) | v.to_bits() as u64,
            });
        }
        for edge in [s.pad, s.margin, s.border] {
            for v in edge { h.word(v.to_bits() as u64); }
        }
        for v in [
            s.grow, s.shrink, s.gap_x, s.gap_y, s.aspect, s.font_size, s.weight,
            s.tracking, s.stroke, s.line_height,
        ] {
            h.word(v.to_bits() as u64);
        }
        for i in 0..4 {
            h.word(s.inset.get(i).map_or(0, |v| (1 << 32) | v.to_bits() as u64));
        }
        h.word(s.dir as u64 | (s.align as u64) << 2 | (s.justify as u64) << 4
            | s.align_self.map_or(0, |a| a as u64 + 1) << 7
            | (s.position as u64) << 10 | (s.overflow as u64) << 11
            | (s.flags as u64 & (Style::CENTER_X | Style::CENTER_Y | Style::WRAP) as u64) << 16
            | (s.italic as u64) << 24 | (s.text_align as u64) << 25 | (s.lines as u64) << 32);
        h.word(s.font.0 as u64);
        h.0
    }
}

const PAGE: usize = 64;
const FIRST: usize = PAGE / 4;
const SHARED_CAP: usize = 2048;
const MAX_SLOTS: usize = 1 << 20;
const ROLE_SHIFT: u32 = 24;
const SLOT_MASK: u32 = MAX_SLOTS as u32 - 1;
const UNSAVED: u32 = MAX_SLOTS as u32;
const _: () = assert!(MAX_SLOTS.is_power_of_two() && MAX_SLOTS < 1 << ROLE_SHIFT);
static SLABS: [AtomicPtr<Styled>; MAX_SLOTS / PAGE] = [const { AtomicPtr::new(std::ptr::null_mut()) }; MAX_SLOTS / PAGE];

#[derive(Clone, Copy, PartialEq, Eq)]
struct StyledId(u32);

const BLANK: StyledId = StyledId(0);
const ROW: StyledId = StyledId(1);
const STACK: StyledId = StyledId(2);
const SPACER: StyledId = StyledId(3);

impl StyledId {
    #[inline(always)]
    fn ptr(self) -> *mut Styled {
        let i = self.0 as usize;
        SLABS[i / PAGE].load(Ordering::Acquire).wrapping_add(i % PAGE)
    }

    fn private(self) -> bool {
        self.0 >= SHARED_CAP as u32
    }

    #[inline(always)]
    fn step_set(self, hash: usize) -> usize {
        (hash ^ self.0 as usize ^ (self.0 >> 8) as usize) & (STEP_SETS - 1)
    }

    fn page_len(page: usize) -> usize {
        match page {
            0 => FIRST,
            1 => PAGE - FIRST,
            _ => PAGE,
        }
    }

    fn allocate_page(page: usize) {
        let slots = Box::<[Styled]>::new_uninit_slice(Self::page_len(page));
        SLABS[page].store(Box::into_raw(slots).cast::<Styled>(), Ordering::Release);
    }

    /// # Safety
    /// Nothing may use a slot of this page again, nor allocate the page at the same time.
    #[cfg(target_os = "macos")]
    unsafe fn free_page(page: usize) {
        let slots = SLABS[page].swap(std::ptr::null_mut(), Ordering::Acquire);
        if !slots.is_null() {
            let slots = std::ptr::slice_from_raw_parts_mut(slots.cast::<std::mem::MaybeUninit<Styled>>(), Self::page_len(page));
            // SAFETY: `allocate_page` leaked a box of exactly this type and length, taken back once by
            // the swap. `Styled` is Copy, so no slot needs dropping.
            drop(unsafe { Box::from_raw(slots) });
        }
    }

    fn init_templates() {
        static INIT: Once = Once::new();
        INIT.call_once(|| {
            Self::allocate_page(0);
            for (id, style) in [
                (BLANK, Style::DEFAULT),
                (ROW, Style { dir: Dir::Row, ..Style::DEFAULT }),
                (STACK, Style { dir: Dir::Stack, ..Style::DEFAULT }),
                (SPACER, Style { grow: 1.0, ..Style::DEFAULT }),
            ] {
                // SAFETY: the only writer, before the first build on any thread.
                unsafe { id.ptr().write(Styled::new(style)) };
            }
        });
    }

    fn shared() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(4);
        static INIT: [Once; SHARED_CAP / PAGE] = [const { Once::new() }; SHARED_CAP / PAGE];
        let n = NEXT.fetch_add(1, Ordering::Relaxed) as usize;
        if n < FIRST {
            return Self(n as u32);
        }
        let i = if n < PAGE { PAGE + n - FIRST } else { PAGE + n };
        let page = i / PAGE;
        INIT[page].call_once(|| Self::allocate_page(page));
        Self(i as u32)
    }
}

struct PrivatePool {
    next: u32,
    free: Vec<u32>,
}

static PRIVATE: Mutex<PrivatePool> = Mutex::new(PrivatePool { next: SHARED_CAP as u32, free: Vec::new() });

impl PrivatePool {
    fn take(&mut self) -> u32 {
        if let Some(slot) = self.free.pop() {
            return slot;
        }
        let slot = self.next;
        assert!(slot < MAX_SLOTS as u32, "too many live private node styles");
        if slot.is_multiple_of(PAGE as u32) {
            StyledId::allocate_page(slot as usize / PAGE);
        }
        self.next += 1;
        slot
    }
}

/// How many `NodeList`s there are, or `FREED` once `retire` has freed what their nodes point at.
static LISTS: AtomicU32 = AtomicU32::new(0);
const FREED: u32 = 1 << 31;

/// Counts the `NodeList` that holds it. Style slots are only read through nodes, and nodes only
/// live in a `NodeList`, so at a count of zero nothing can still point at a style.
struct Counted;

impl Default for Counted {
    fn default() -> Self {
        let lists = LISTS.fetch_add(1, Ordering::Relaxed);
        assert!(lists < FREED, "a tree was made in a build that a hot update has replaced, after its styles were freed");
        Self
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        LISTS.fetch_sub(1, Ordering::Release);
    }
}

/// Frees every style page and the step table, for the hot update that replaced this build. Frees
/// nothing and returns false while a tree is left: its nodes point into them. After this, making a
/// tree panics.
#[cfg(target_os = "macos")]
pub(crate) fn retire() -> bool {
    if LISTS.compare_exchange(0, FREED, Ordering::Acquire, Ordering::Relaxed).is_err() {
        return false;
    }
    let mut private = PRIVATE.lock().unwrap();
    private.free = Vec::new();
    for page in 0..(private.next as usize).div_ceil(PAGE) {
        // SAFETY: there is no tree, and `Counted` stops a new one, so no node names a slot and no
        // build allocates one.
        unsafe { StyledId::free_page(page) };
    }
    let steps = STEPS.swap(std::ptr::null_mut(), Ordering::Acquire);
    if !steps.is_null() {
        // SAFETY: `steps` leaked this box, taken back once by the swap. Only a build borrows the
        // table, and there is none, as above.
        drop(unsafe { Box::from_raw(steps) });
    }
    true
}

/// No Clone or Copy: a private slot belongs exclusively to one node. The handle
/// itself is Copy, and there is no per-node drop glue, even for a private style.
#[repr(C, align(32))]
pub(crate) struct NodeCore {
    pub parent: u32,
    pub last_child: u32,
    pub next: u32,
    pub first_child: u32,
    styled_role: u32,
    tag_flags: u32,
    payload_b: u32,
    payload_a: u32,
}

pub(crate) type NodeData = NodeCore;
const _: () = assert!(size_of::<NodeCore>() == 32 && !std::mem::needs_drop::<NodeCore>());

/// Interaction details, independent of the optional out-of-line Kind. A keyed
/// box stays a box: it never has to allocate a full kind payload.
pub(crate) struct ColdNode {
    pub key: u64,
    pub hover: u32,
    pub active: u32,
    pub ax: u32,
    pub first_handler: u32,
}

const EMPTY: ColdNode = ColdNode { key: 0, hover: NONE, active: NONE, ax: NONE, first_handler: NONE };
const _: () = assert!(size_of::<ColdNode>() == 24 && !std::mem::needs_drop::<ColdNode>());
const BOX: u32 = 0;
const TEXT: u32 = 1;
const SYMBOL: u32 = 2;
const HAS_COLD: u32 = 4;
const TAG: u32 = 3;
const OUT_OF_LINE: u32 = 3;
const TITLEBAR: u32 = 1 << 3;
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
const BELOW: u32 = 1 << 4;
const ABOVE: u32 = 1 << 5;
const HIT_SHIFT: u32 = 6;
const TEXT_SHIFT: u32 = 8;

impl NodeCore {
    #[cfg(target_os = "macos")]
    pub(crate) fn plain_box(&self) -> bool {
        self.tag_flags == BOX
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn plain_text(&self) -> Option<Str> {
        (self.tag_flags & ((1 << TEXT_SHIFT) - 1) == TEXT)
            .then_some(Str { start: self.payload_a, len: self.payload_b })
    }

    /// Exact identity in the style arena, without a dependent slab load.
    pub(crate) fn same_style(&self, other: &Self) -> bool {
        self.styled() == other.styled()
    }

    #[inline(always)]
    pub(crate) fn kind(&self, t: &Tree) -> Kind {
        self.kind_in(&t.kinds)
    }

    /// `kind` for a caller that holds other parts of its tree mutably.
    #[inline(always)]
    pub(crate) fn kind_in(&self, kinds: &[Kind]) -> Kind {
        let s = Str { start: self.payload_a, len: self.payload_b };
        match self.tag_flags & TAG {
            BOX => Kind::Box,
            TEXT => Kind::Text(s),
            SYMBOL => Kind::Image(ImageSrc::Symbol(s)),
            _ => kinds[self.payload_a as usize],
        }
    }

    #[inline]
    pub(crate) fn extra<'a>(&self, t: &'a Tree) -> &'a ColdNode {
        if self.tag_flags & HAS_COLD != 0 { &t.cold_nodes[self.payload_b as usize] } else { &EMPTY }
    }

    #[inline]
    pub(crate) fn text_memo<'a>(&self, t: &'a Tree) -> Option<&'a Cell<crate::text::NodeText>> {
        t.text_memo.get((self.tag_flags >> TEXT_SHIFT) as usize)
    }

    pub(crate) fn hit(&self) -> Hit {
        match (self.tag_flags >> HIT_SHIFT) & 3 {
            1 => Hit::Pass,
            2 => Hit::Opaque,
            _ => Hit::Target,
        }
    }

    fn set_hit(&mut self, hit: Hit) {
        self.tag_flags = (self.tag_flags & !(3 << HIT_SHIFT)) | ((hit as u32) << HIT_SHIFT);
    }

    pub(crate) fn titlebar_drag(&self) -> bool { self.tag_flags & TITLEBAR != 0 }
    pub(crate) fn above(&self) -> bool { self.tag_flags & ABOVE != 0 }
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn below(&self) -> bool { self.tag_flags & BELOW != 0 }
}

impl Tree {
    /// Promote once. Keep flags and any interaction details on the core.
    pub(crate) fn kind_mut(&mut self, idx: usize) -> &mut Kind {
        let n = &mut self.nodes.data[idx];
        if n.tag_flags & TAG != OUT_OF_LINE {
            self.kinds.push(n.kind_in(&self.kinds));
            n.payload_a = self.kinds.len() as u32 - 1;
            n.tag_flags |= OUT_OF_LINE;
        }
        &mut self.kinds[n.payload_a as usize]
    }

    fn extra_mut(&mut self, idx: usize) -> &mut ColdNode {
        let n = &self.nodes[idx];
        if n.tag_flags & HAS_COLD == 0 {
            if matches!(n.tag_flags & TAG, TEXT | SYMBOL) {
                self.kind_mut(idx);
            }
            let n = &mut self.nodes.data[idx];
            n.tag_flags |= HAS_COLD;
            n.payload_b = self.cold_nodes.len() as u32;
            self.cold_nodes.push(EMPTY);
        }
        &mut self.cold_nodes[self.nodes[idx].payload_b as usize]
    }
}

impl NodeData {
    fn styled(&self) -> StyledId {
        StyledId(self.styled_role & SLOT_MASK)
    }

    fn set_styled(&mut self, id: StyledId) {
        self.styled_role = (self.styled_role & !SLOT_MASK) | id.0;
    }

    fn private_mut(&mut self) -> &mut Styled {
        let id = self.styled();
        assert!(id.private());
        // SAFETY: private slots are initialized before use, unique to their node,
        // and cannot be relinquished while the node is borrowed.
        unsafe { &mut *id.ptr() }
    }
}

impl std::ops::Deref for NodeData {
    type Target = Styled;

    #[inline(always)]
    fn deref(&self) -> &Styled {
        // SAFETY: templates and published transitions are immutable. For a private
        // slot the node is the only owner, and this borrow prevents mutation/reuse.
        unsafe { &*self.styled().ptr() }
    }
}

/// The vector cannot expose ownership of a node independent of its private slots.
/// A single sparse vector serves as both the list of private indices and spare IDs:
/// the first `used` entries are indices; all entries after that are vacant slots.
#[derive(Default)]
pub(crate) struct NodeList {
    data: Vec<NodeData>,
    private: Vec<u32>,
    used: usize,
    edited: bool,
    batch: Batch,
    /// Drops after `NodeList::drop` has given the private slots back.
    _counted: Counted,
}

const _: () = assert!(size_of::<NodeList>() == size_of::<(Vec<NodeData>, Vec<u32>, usize, bool, Batch)>());

#[derive(Clone, Copy, Default)]
struct Batch {
    start: u16,
    prefix: u16,
    copies: u16,
}

impl Batch {
    const LIMIT: usize = 128 * 1024 / size_of::<NodeData>();

    fn estimate(self, len: usize) -> usize {
        let added = len.min(Self::LIMIT) - self.start as usize;
        (self.prefix as usize + added * self.copies as usize).min(Self::LIMIT)
    }

    #[cold]
    fn begin(nodes: &mut NodeList, count: usize) -> Self {
        let prev = nodes.batch;
        let len = nodes.len();
        let prefix = if prev.copies == 0 { len } else { prev.estimate(len) };
        let copies = prev.copies.max(1).saturating_mul(count.min(Self::LIMIT) as u16);
        nodes.batch = Self { start: len as u16, prefix: prefix as u16, copies };
        prev
    }
}

struct Sample<'a>(&'a Building, Batch);

impl Sample<'_> {
    #[cold]
    fn reserve(self) {
        self.0.with_tree(|t| {
            let nodes = &mut t.nodes;
            let len = nodes.len();
            if len == nodes.batch.start as usize { return; }
            let estimate = nodes.batch.estimate(len);
            if estimate > nodes.data.capacity() {
                if nodes.data.capacity() <= 8 || self.1.copies != 0 {
                    nodes.data.reserve_exact(estimate - len);
                } else {
                    nodes.reserve(estimate - len);
                }
            }
        });
    }
}

impl Drop for Sample<'_> {
    fn drop(&mut self) {
        self.0.with_tree(|t| t.nodes.batch = self.1);
    }
}

impl std::ops::Deref for NodeList {
    type Target = [NodeData];

    fn deref(&self) -> &[NodeData] {
        &self.data
    }
}

impl<'a> IntoIterator for &'a NodeList {
    type Item = &'a NodeData;
    type IntoIter = std::slice::Iter<'a, NodeData>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl NodeList {
    pub(crate) fn reserve(&mut self, additional: usize) {
        self.data.reserve(additional);
    }

    #[inline(always)]
    fn edit(&mut self, idx: usize) -> &mut NodeData {
        let node = &mut self.data[idx];
        if !node.styled().private() {
            let slot = if self.used == self.private.len() {
                let slot = PRIVATE.lock().unwrap().take();
                self.private.push(idx as u32);
                slot
            } else {
                std::mem::replace(&mut self.private[self.used], idx as u32)
            };
            self.used += 1;
            let id = StyledId(slot);
            // SAFETY: we just acquired this slot from the free pool or from a prior
            // build after all its nodes (and hence borrows) were cleared. Copy
            // the shared slot directly. DerefMut invalidates paint and plain_grow
            // on mutation, and seal refreshes the stamp and fixed.
            unsafe { id.ptr().write(**node) };
            node.set_styled(id);
        }
        self.edited = true;
        node
    }

    fn seal(&mut self) {
        for &i in &self.private[..self.used] {
            let s = self.data[i as usize].private_mut();
            s.layout_stamp = Styled::stamp(&s.style);
            s.fixed = Styled::fixed(&s.style);
            s.plain_grow = Styled::plain_grow(&s.style);
            s.paint = Some(crate::paint::StyleFlags::of(&s.style));
        }
        self.edited = false;
    }

    fn clear(&mut self) -> bool {
        for i in &mut self.private[..self.used] {
            *i = self.data[*i as usize].styled().0;
        }
        self.used = 0;
        self.data.clear();
        !std::mem::take(&mut self.edited)
    }
}

impl Drop for NodeList {
    fn drop(&mut self) {
        if !self.private.is_empty() {
            self.clear();
            PRIVATE.lock().unwrap().free.append(&mut self.private);
        }
    }
}

impl std::ops::Index<usize> for NodeList {
    type Output = NodeData;

    fn index(&self, i: usize) -> &NodeData {
        &self.data[i]
    }
}

impl std::ops::IndexMut<usize> for NodeList {
    #[cold]
    fn index_mut(&mut self, i: usize) -> &mut NodeData {
        self.edit(i)
    }
}

impl std::ops::DerefMut for NodeData {
    #[inline]
    fn deref_mut(&mut self) -> &mut Styled {
        let s = self.private_mut();
        s.paint = None;
        s.plain_grow = false;
        s
    }
}

/// A builder transition key. Keep every input bit, including signed zero and NaN payloads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    H(u32),
    W(u32),
    Px(u32, u32),
    P(u32),
    Gap(u32, u32),
    Grow,
    Align(Align),
    Size(u32),
    Mono,
    Weight(u32),
    Round(u32),
    Bg([u32; 4]),
    Color([u32; 4]),
    Py(u32, u32),
    Shrink(u32),
    Justify(Justify),
    Overflow(Overflow),
    Opacity(u32),
    Cursor(Cursor),
    TextAlign(TextAlign),
    Lines(u16),
    WFrac(u32),
    HFrac(u32),
}

impl Op {
    #[inline(always)]
    fn key(self) -> (usize, u64) {
        fn fold([r, g, b, a]: [u32; 4]) -> u32 {
            r ^ g.rotate_left(7) ^ b.rotate_left(15) ^ a.rotate_left(23)
        }
        let (tag, bits) = match self {
            Self::H(v) => (0, v),
            Self::W(v) => (1, v),
            Self::Px(v, _) => (2, v),
            Self::P(v) => (3, v),
            Self::Gap(v, _) => (4, v),
            Self::Grow => (5, 0),
            Self::Align(a) => (6, a as u32),
            Self::Size(v) => (7, v),
            Self::Mono => (8, 0),
            Self::Weight(v) => (9, v),
            Self::Round(v) => (10, v),
            Self::Bg(v) => (11, fold(v)),
            Self::Color(v) => (12, fold(v)),
            Self::Py(v, _) => (13, v),
            Self::Shrink(v) => (14, v),
            Self::Justify(v) => (15, v as u32),
            Self::Overflow(v) => (16, v as u32),
            Self::Opacity(v) => (17, v),
            Self::Cursor(_) => (18, 0),
            Self::TextAlign(v) => (19, v as u32),
            Self::Lines(n) => (20, n as u32),
            Self::WFrac(v) => (21, v),
            Self::HFrac(v) => (22, v),
        };
        let hash = ((tag << 11) ^ bits.rotate_left(13)).wrapping_mul(0x9e37_79b9);
        let first = (hash >> (32 - STEP_SETS.ilog2())) as usize;
        let narrow = match self {
            Self::Bg(_) | Self::Color(_) | Self::Cursor(_) => false,
            Self::Gap(a, b) | Self::Px(a, b) | Self::Py(a, b) => a == b,
            _ => true,
        };
        let key = if narrow { ((bits as u64) << 32) | (((tag + 1) as u64) << 27) } else { 0 };
        (first, key)
    }

    fn apply(self, s: &mut Style) {
        fn color(bits: [u32; 4]) -> Color {
            let [r, g, b, a] = bits.map(f32::from_bits);
            Color { r, g, b, a }
        }
        match self {
            Self::H(v) => s.h = Len::Px(f32::from_bits(v)),
            Self::W(v) => s.w = Len::Px(f32::from_bits(v)),
            Self::Px(r, l) => (s.pad[1], s.pad[3]) = (f32::from_bits(r), f32::from_bits(l)),
            Self::P(v) => s.pad = [f32::from_bits(v); 4],
            Self::Gap(x, y) => (s.gap_x, s.gap_y) = (f32::from_bits(x), f32::from_bits(y)),
            Self::Grow => s.grow = 1.0,
            Self::Align(a) => s.align = a,
            Self::Size(v) => s.font_size = f32::from_bits(v),
            Self::Mono => s.font = Font::MONO,
            Self::Weight(v) => s.weight = f32::from_bits(v),
            Self::Round(v) => s.radius = [f32::from_bits(v); 4],
            Self::Bg(v) => s.bg = color(v),
            Self::Color(v) => s.color = color(v),
            Self::Py(t, b) => (s.pad[0], s.pad[2]) = (f32::from_bits(t), f32::from_bits(b)),
            Self::Shrink(v) => s.shrink = f32::from_bits(v),
            Self::Justify(j) => s.justify = j,
            Self::Overflow(o) => s.overflow = o,
            Self::Opacity(v) => s.opacity = f32::from_bits(v),
            Self::Cursor(c) => s.cursor = c,
            Self::TextAlign(a) => s.text_align = a,
            Self::Lines(n) => s.lines = n,
            Self::WFrac(v) => s.w = Len::Frac(f32::from_bits(v)),
            Self::HFrac(v) => s.h = Len::Frac(f32::from_bits(v)),
        }
    }
}

const STEP_WAYS: usize = 4;
const STEP_SETS: usize = 256;
const _: () = assert!(4 + STEP_SETS * STEP_WAYS + PAGE <= SHARED_CAP && SHARED_CAP == 1 << 11 && SHARED_CAP.is_multiple_of(PAGE));

const RECENT_SETS: usize = 64;

static SCALAR: [[AtomicU64; 2]; STEP_SETS] = [const { [const { AtomicU64::new(0) }; 2] }; STEP_SETS];

/// One bounded transition DAG shared across views. Edges never expire, so an ID
/// can be copied freely. Saturated sets degrade to ordinary private mutations.
struct Step {
    src: StyledId,
    dst: StyledId,
    op: Op,
}

type Steps = [[OnceLock<Step>; STEP_WAYS]; STEP_SETS];

static STEPS: AtomicPtr<Steps> = AtomicPtr::new(std::ptr::null_mut());

/// The step table, made on first use. It stays until `retire`, so for as long as any tree does.
fn steps() -> *mut Steps {
    let steps = STEPS.load(Ordering::Acquire);
    if !steps.is_null() {
        return steps;
    }
    let table: Box<[[OnceLock<Step>; STEP_WAYS]]> =
        std::iter::repeat_with(|| std::array::from_fn(|_| OnceLock::new())).take(STEP_SETS).collect();
    let Ok(table) = <Box<Steps>>::try_from(table) else { unreachable!("STEP_SETS sets were collected") };
    let table = Box::into_raw(table);
    match STEPS.compare_exchange(std::ptr::null_mut(), table, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => table,
        Err(first) => {
            // SAFETY: another thread's table was published, so this one never left this function.
            drop(unsafe { Box::from_raw(table) });
            first
        }
    }
}

impl Step {
    #[cold]
    fn install<'a>(entry: &'a OnceLock<Step>, node: &NodeData, op: Op) -> &'a Step {
        entry.get_or_init(|| {
            let mut style = node.style;
            op.apply(&mut style);
            let dst = StyledId::shared();
            // SAFETY: shared() gives this entry a unique, allocated slot.
            // The OnceLock publishes the completed slot.
            unsafe { dst.ptr().write(Styled::new(style)) };
            Step { src: node.styled(), dst, op }
        })
    }
}

/// A hover or active style. A closure that only sets the background needs no full style of its own.
#[derive(Clone, Copy)]
pub(crate) struct Overlay {
    /// Index in `Tree::overlay_styles`, or NONE while the node still holds the before style.
    before: u32,
    /// Index in `Tree::overlay_styles`, or NONE to take the before style with this background.
    full: u32,
    bg: Color,
    gradient: u32,
}

/// One view's nodes, rebuilt in place each time the view renders.
#[derive(Default)]
pub(crate) struct Tree {
    pub serial: u32,
    /// Final layout inputs of the most recent build, independent of its handle serial.
    build_stamp: u64,
    /// Optional stricter identity for a large, rebuilt arena of shared styles.
    arena_stamp: u64,
    layout_bytes: usize,
    /// Outputs are inaccessible during a build, until its content identity has been checked.
    previous_layout: Option<BuiltLayout>,
    /// No preparatory shaping or layout needed. Paint can still shape fresh fixed-box ink.
    pub(crate) layout_reused: bool,
    pub(crate) layout_epoch: u32,
    /// Allocated after the first *change*, never for static or identically rebuilt trees.
    diff: Option<Box<BuildDiff>>,
    pub nodes: NodeList,
    /// Avoid scanning the finished tree for text memo and layout scratch decisions.
    pub(crate) text_nodes: u32,
    pub(crate) measure_leaves: u32,
    pub(crate) cold_nodes: Vec<ColdNode>,
    pub(crate) kinds: Vec<Kind>,
    /// Only nodes with accessibility details or a tooltip need an entry.
    pub ax: Vec<Ax>,
    other_roles: Vec<(u32, &'static str)>,
    /// Only `describe` needs a key's spelling. Calls can arrive out of node order.
    key_strs: Vec<(u32, Str)>,
    pub strings: String,
    pub handlers: Vec<Handler>,
    /// The closures of `handlers`, private so the two only change together, as for the others.
    handler_fns: Closures,
    #[cfg(all(feature = "preheat", target_os = "macos"))]
    preload_fns: Option<Rc<Closures>>,
    #[cfg(all(feature = "preheat", target_os = "macos"))]
    pub(crate) has_preloads: bool,
    pub items: Vec<Item>,
    item_fns: Closures,
    aspects: Vec<Packed<AspectCall>>,
    aspect_fns: Closures,
    /// State styles recorded by `.hover(..)`/`.active(..)`; see `Overlay` and `Tree::overlay`.
    overlays: Vec<Overlay>,
    /// Full overlay results and styles saved when an overlay's node later changed.
    overlay_styles: Vec<Style>,
    /// Paint closures of `canvas` nodes.
    canvases: Vec<Packed<CanvasCall>>,
    canvas_fns: Closures,
    /// Pixel images shown by this tree's nodes, kept alive while the tree is.
    pub pixels: Vec<crate::image::Pixels>,
    /// The gradients nodes' `Style::gradient` name, one more than their index.
    pub gradients: Vec<crate::gradient::Gradient>,
    /// Native views shown by this tree's nodes, kept alive while the tree is, since a hosted view can
    /// be released while the tree that names it waits for its next render.
    #[cfg(not(target_arch = "wasm32"))]
    pub natives: Vec<crate::sys::objc::Strong>,
    /// Some node here is a `view(..)`.
    pub embeds: bool,
    /// A transition was set in this build, even if an overlay later restored the old style.
    pub has_transitions: bool,
    /// A node was given an effect or an offset in this build, or a transition put one on it since.
    pub has_effects: bool,
    /// Layout output: a view embedded here has an effect, or holds one that does.
    pub holds_effects: bool,
    /// Cleared on entry to the item tree pool, until the next build starts.
    recycled: bool,
    /// Every `view(..)` in node construction order, including duplicates and unattached nodes.
    pub embedded: Vec<(u32, u32, u32, RenderFn)>,
    pub root: u32,
    /// The maximum the root was built with, while `limit_root` holds it to less.
    #[cfg(not(target_arch = "wasm32"))]
    root_max: Option<(Len, Len)>,
    /// Layout output, parallel to `nodes`: each node's border box in window points, before scrolling.
    pub rects: Vec<Rect>,
    /// Layout output through the last scroll container or list/masonry node: the size of the
    /// scrollable content measured from the padding box origin, padding included, never smaller
    /// than the padding box. Zero for every other node, including the implicit tail.
    pub scroll_size: Vec<Size>,
    /// Layout output, parallel to `nodes`: what a node and everything under it can paint, so
    /// paint can skip a subtree outside the clip. Everywhere for one holding a scroll container or
    /// a native view.
    pub bounds: Vec<Rect>,
    /// Which layout wrote `rects`, `scroll_size` and `bounds` (never 0), or 0 once something
    /// changed a node since. Layout reuses its answers for a tree only while this is its own.
    pub laid: u64,
    /// Per text ordinal, where that label was last found in the text caches. It outlives
    /// builds (`clear` keeps it): the text system checks an entry against the node's text and
    /// style before trusting it, so the same text at the same ordinal skips hashing its string.
    pub text_memo: Vec<std::cell::Cell<crate::text::NodeText>>,
}

/// No extra output buffers: builds temporarily move the existing vectors here.
struct BuiltLayout {
    stamp: u64,
    nodes: usize,
    strings: usize,
    embedded: usize,
    root: u32,
    laid: u64,
    rects: Vec<Rect>,
    scroll_size: Vec<Size>,
    bounds: Vec<Rect>,
}

/// Two u32 links and a kind tag, still 24 bytes in all. Keep the *range*, not a hash:
/// dirty detection compares the actual bytes at the two ranges.
#[derive(Default, Clone, Copy)]
struct NodeDigest {
    style: u64,
    skeleton: u64,
    text: Str,
}

const _: () = assert!(size_of::<NodeDigest>() == 24);

#[derive(Default)]
struct BuildDiff {
    nodes: Vec<NodeDigest>,
    /// During a build, the previous tree's arena. Between builds the ranges in
    /// `nodes` and `placeholders` still refer to Tree::strings, not this spare.
    strings: String,
    /// Each input's placeholder and `line_style`, which its layout reads too.
    placeholders: Vec<(Str, u16)>,
    dirty: Vec<u32>,
    /// Stamps just before hashing ranges and bytes, for a shape with no fixed labels or inputs.
    prefix: Option<(u64, u64)>,
    /// Parallel to dirty. Only the natural answer is equivalent; the new
    /// string still participates in paint and can break differently if squeezed.
    #[cfg(target_os = "macos")]
    mono: Vec<bool>,
    #[cfg(target_os = "macos")]
    probe: crate::text::MonoEdits,
    restyled: bool,
    /// Nonzero only until layout consumes a delta. Tree::laid stays zero in the meantime.
    pending: u64,
}

impl BuildDiff {
    const MAX_NODES: usize = 262_144;
    const SLOT_BITS: u64 = 0xfff << 18;

    fn start(&mut self, len: usize, laid: u64) {
        self.pending = if self.nodes.len() == len { laid } else { 0 };
        self.nodes.resize(len, NodeDigest::default());
        self.dirty.clear();
        #[cfg(target_os = "macos")]
        {
            self.mono.clear();
            self.probe = crate::text::MonoEdits::default();
        }
        self.restyled = false;
    }

    /// If only string bytes changed, the last stamp's layout, links, kinds and
    /// ranges are still exact. Compare those words instead of hashing them and
    /// storing all the same digests again. No writes to history until success.
    #[inline(never)]
    fn text_edits(&mut self, tree: &Tree) -> Option<u64> {
        let (base, prefix) = self.prefix?;
        if self.pending == 0 || tree.nodes.used != 0 { return None; }
        if self.strings.len() != tree.strings.len() { return self.shifted_text(tree, base); }
        let before = self.strings.as_bytes();
        let after = tree.strings.as_bytes();
        for (i, (n, prev)) in tree.nodes.iter().zip(&self.nodes).enumerate() {
            let (kind, text) = if n.tag_flags & (TAG | HAS_COLD) < OUT_OF_LINE {
                ((n.tag_flags & TAG) as u64, Str { start: n.payload_a, len: n.payload_b })
            } else {
                match n.kind(tree) {
                    Kind::Box => (0, Str::default()),
                    Kind::Text(s) => (1, s),
                    Kind::Image(ImageSrc::Symbol(s)) => (2, s),
                    _ => (8, Str::default()),
                }
            };
            if (prev.skeleton != Self::skeleton(n, kind, n.styled().0)) | (prev.text.start != text.start) | (prev.text.len != text.len) {
                self.dirty.clear();
                return None;
            }

            if text.len == 0 { continue; }
            let start = text.start as usize;
            if text.len <= 16 && start + 16 <= after.len() && before[start..start + 16] == after[start..start + 16] { continue; }
            if Self::different(&self.strings, &tree.strings, text, text) {
                self.dirty.push(i as u32);
            }
        }
        #[cfg(target_os = "macos")]
        for &i in &self.dirty {
            let n = &tree.nodes[i as usize];
            let text = self.nodes[i as usize].text;
            let range = text.start as usize..text.start as usize + text.len as usize;
            self.mono.push(matches!(n.kind(tree), Kind::Text(_)) && self.probe.same_natural(&n.style, &before[range.clone()], &after[range]));
        }
        Some(prefix)
    }

    /// A longer key or label shifts later ranges without changing the tree.
    /// Check every link, kind and immutable style slot before changing any
    /// digest. Only inline boxes, labels and symbols can take this path.
    #[inline(never)]
    fn shifted_text(&mut self, tree: &Tree, base: u64) -> Option<u64> {
        for (n, prev) in tree.nodes.iter().zip(&self.nodes) {
            let tag = n.tag_flags & TAG;
            if (tag == OUT_OF_LINE) | (prev.skeleton != Self::skeleton(n, tag as u64, n.styled().0)) { return None; }
        }
        let mut ranges = BuildStamp(0);
        for (i, n) in tree.nodes.iter().enumerate() {
            if n.tag_flags & TAG == BOX { continue; }
            let text = Str { start: n.payload_a, len: n.payload_b };
            let prev = std::mem::replace(&mut self.nodes[i].text, text);
            ranges.word(BuildStamp::str(text));
            if Self::different(&self.strings, &tree.strings, prev, text) {
                self.mark(i as u32, n, prev, text, tree);
            }
        }
        let mut stamp = BuildStamp(base);
        stamp.word(ranges.0);
        self.prefix = Some((base, stamp.0));
        Some(stamp.0)
    }

    #[inline]
    fn skeleton(n: &NodeData, kind: u64, id: u32) -> u64 {
        const _: () = assert!(BuildDiff::MAX_NODES <= 1 << 18 && SHARED_CAP < 1 << 12);
        debug_assert!(kind < 128);
        debug_assert!(id <= SHARED_CAP as u32);
        ((n.first_child as u64) << 32 | n.next as u64) ^ (kind << 56) ^ ((id as u64) << 18)
    }

    #[inline(always)]
    fn different(previous: &str, strings: &str, a: Str, b: Str) -> bool {
        if a.len != b.len { return true; }
        let len = a.len as usize;
        let old = &previous.as_bytes()[a.start as usize..a.start as usize + len];
        let new = &strings.as_bytes()[b.start as usize..b.start as usize + len];
        match len {
            0 => false,
            1 => old[0] != new[0],
            2..=3 => (old[..2] != new[..2]) | (old[len - 2..] != new[len - 2..]),
            4..=7 => (old[..4] != new[..4]) | (old[len - 4..] != new[len - 4..]),
            8..=16 => (old[..8] != new[..8]) | (old[len - 8..] != new[len - 8..]),
            _ => old != new,
        }
    }

    #[inline]
    fn record(&mut self, i: usize, n: &NodeData, style: u64, kind: u64, tree: &Tree, input: &mut usize) {
        let strings = tree.strings.as_str();
        let mut changed = false;
        let text = match n.kind(tree) {
            Kind::Text(s) | Kind::Image(ImageSrc::Symbol(s)) => s,
            Kind::Input { value, placeholder, line_style, .. } => {
                if let Some(prev) = self.placeholders.get_mut(*input) {
                    changed = self.pending != 0 && (prev.1 != line_style || Self::different(&self.strings, strings, prev.0, placeholder));
                    *prev = (placeholder, line_style);
                } else {
                    self.placeholders.push((placeholder, line_style));
                }
                *input += 1;
                value
            }
            _ => Str::default(),
        };
        let skeleton = Self::skeleton(n, kind, n.styled().0.min(SHARED_CAP as u32));
        let prev = std::mem::replace(&mut self.nodes[i], NodeDigest { style, skeleton, text });
        if (prev.skeleton ^ skeleton) & !Self::SLOT_BITS != 0 {
            self.pending = 0;
        } else if self.pending != 0 && (changed || prev.style != style || (kind != 0 && Self::different(&self.strings, strings, prev.text, text))) {
            self.restyled |= prev.style != style;
            self.mark(i as u32, n, prev.text, text, tree);
        }
    }

    #[inline(never)]
    fn mark(&mut self, i: u32, node: &NodeData, before: Str, after: Str, tree: &Tree) {
        self.dirty.push(i);
        #[cfg(not(target_os = "macos"))]
        let _ = (node, before, after, tree);
        #[cfg(target_os = "macos")]
        self.mono.push(!self.restyled && matches!(node.kind(tree), Kind::Text(_)) && before.len == after.len && self.probe.same_natural(
            &node.style,
            &self.strings.as_bytes()[before.start as usize..(before.start + before.len) as usize],
            &tree.strings.as_bytes()[after.start as usize..(after.start + after.len) as usize],
        ));
    }
}

/// An item has no per-view layout record. Keep its short-lived BuildDiff on the
/// stack instead, comparing the entire inline representation, not a layout hash
/// (which ignores paint, interaction and even some fixed-size label changes).
/// The shared style indices are immutable. Never certify a private style, an
/// external kind or a side table: these include handlers with opaque captures.
pub(crate) struct ItemDiff {
    #[cfg(target_os = "macos")]
    mono: crate::text::MonoEdits,
    nodes: [[u32; 8]; 8],
    strings: [u8; 128],
}

impl Default for ItemDiff {
    fn default() -> Self {
        Self {
            #[cfg(target_os = "macos")]
            mono: crate::text::MonoEdits::default(),
            nodes: [[0; 8]; 8], strings: [0; 128],
        }
    }
}

impl ItemDiff {
    fn inline(t: &Tree) -> bool {
        t.nodes.used == 0 && t.kinds.is_empty() && t.cold_nodes.is_empty()
            && t.other_roles.is_empty() && t.gradients.is_empty() && !t.has_transitions
    }

    fn words(t: &Tree) -> &[[u32; 8]] {
        // SAFETY: NodeCore is repr(C), eight initialized u32 fields without
        // padding. This shares only the live nodes, not their style slots.
        unsafe { std::slice::from_raw_parts(t.nodes.as_ptr().cast(), t.nodes.len()) }
    }

    fn rigid(&mut self, t: &Tree, scale: f32) -> bool {
        let root = &t.nodes[t.root as usize];
        let s = &root.style;
        if !matches!(root.kind(t), Kind::Box) || s.dir != Dir::Row || s.align != Align::Center
            || !s.gap_x.is_finite() || s.justify != Justify::Start || s.flags & Style::WRAP != 0 || s.overflow != Overflow::Visible
            || s.align_self.is_some() || s.aspect != 0.0 || s.position != Position::Relative
            || !matches!(s.h, Len::Px(h) if h.is_finite()) || s.w != Len::Auto
        { return false; }
        let mut grower = false;
        for i in t.children(t.root) {
            let n = &t.nodes[i as usize];
            let st = &n.style;
            let r = t.rects[i as usize];
            if n.first_child != NONE || st.position != Position::Relative || st.overflow != Overflow::Visible
                || st.align_self.is_some() || st.aspect != 0.0 || st.margin != [0.0; 4]
                || st.border != [0.0; 4] || st.pad != [0.0; 4]
                || !matches!((st.w, st.h, st.min_w, st.min_h, st.max_w, st.max_h),
                    (Len::Auto, Len::Auto, Len::Auto, Len::Auto, Len::Auto, Len::Auto))
            { return false; }
            if st.grow != 0.0 {
                if grower || st.grow != 1.0 || r.w <= 0.0 || !r.w.is_finite() { return false; }
                grower = true;
            }
            let label = match n.kind(t) {
                Kind::Text(s) | Kind::Image(ImageSrc::Symbol(s)) => s,
                _ => return false,
            };
            let [.., len, start] = self.nodes[i as usize];
            let before = &self.strings[start as usize..start as usize + len as usize];
            let text = t.str(label);
            if before == text.as_bytes() { continue; }
            if !matches!(n.kind(t), Kind::Text(_)) { return false; }
            #[cfg(target_os = "macos")]
            if st.grow == 0.0 && self.mono.same_natural(st, before, text.as_bytes()) { continue; }
            if !matches!(st.font, Font::SYSTEM | Font::MONO | Font::TABULAR | Font::TABULAR_SLASHED) { return false; }
            #[cfg(target_os = "macos")]
            if st.grow == 1.0 && let Some(size) = crate::text::ItemLine::default().set(text, st, r.w, scale) {
                if size.h.to_bits() != r.h.to_bits() { return false; }
                continue;
            }
            let width = if st.grow == 0.0 { f32::INFINITY } else { r.w };
            let size = crate::text::measure_node(n.text_memo(t), text, st, Some(width), scale);
            if size.h.to_bits() != r.h.to_bits() || (st.grow == 0.0 && size.w.to_bits() != r.w.to_bits()) { return false; }
        }
        grower
    }

    /// Always invoke the item closure and replace all its captures, even at a
    /// surviving index. Only an exact passive match may keep the ink serial.
    pub(crate) fn rebuild(&mut self, t: &mut Tree, scale: f32, f: impl FnOnce() -> Node) {
        let (serial, len, nodes, root) = (t.serial, t.strings.len(), t.nodes.len(), t.root);
        if t.laid != 0 && t.rects.len() == nodes && nodes <= self.nodes.len() && len <= self.strings.len()
            && Self::inline(t) && t.diff.is_none() && !t.nodes.edited
        {
            self.nodes[..nodes].copy_from_slice(Self::words(t));
            self.strings[..len].copy_from_slice(t.strings.as_bytes());
            debug_assert!(t.embedded.is_empty() && t.handlers.is_empty() && t.items.is_empty()
                && t.pixels.is_empty() && t.canvases.is_empty() && !t.recycled && !t.nodes.edited);
            let laid = std::mem::take(&mut t.laid);
            t.nodes.data.clear();
            t.strings.clear();
            t.text_nodes = 0;
            t.measure_leaves = 0;
            t.layout_reused = false;
            t.has_effects = false;
            t.root = NONE;
            t.serial = next_serial();
            t.root = run_build::<true>(t, f).idx;
            t.nodes.seal();
            let same = t.root == root && t.nodes.len() == nodes && Self::inline(t)
                && t.layout_epoch == crate::layout::measure_epoch() && Self::words(t) == &self.nodes[..nodes];
            if same && t.strings.as_bytes() == &self.strings[..len] {
                t.serial = serial;
                t.laid = laid;
                t.layout_reused = true;
                return;
            }
            t.build_stamp = 0;
            t.layout_bytes = 0;
            if same && self.rigid(t, scale) {
                t.laid = laid;
                return;
            }
        } else {
            let root = run_build::<false>(t, f);
            assert!(!root.is_keep(), "`keep()` only applies to a view, not an item builder");
            t.root = root.idx;
            t.nodes.seal();
            let old = t.previous_layout.take().expect("began an item build");
            t.embedded.drain(..old.embedded);
            t.rects = old.rects;
            t.bounds = old.bounds;
            t.scroll_size = old.scroll_size;
        }
        t.rects.clear();
        t.bounds.clear();
        t.scroll_size.clear();
    }
}

/// A format typically appends several short pieces (e.g. a literal and some
/// digits). Keep those dynamic-length copies in the Write call itself, without
/// a trip through memcpy for each. Arbitrary Display still takes the same path.
impl Write for Tree {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let n = s.len();
        let start = self.strings.len();
        if n > 16 || n > self.strings.capacity() - start {
            #[cold]
            fn append(out: &mut String, s: &str) -> std::fmt::Result {
                if out.capacity() < 32 && s.len() > out.capacity() - out.len() {
                    out.reserve(s.len().max(512 - out.len()));
                }
                out.push_str(s);
                Ok(())
            }
            return append(&mut self.strings, s);
        }
        // SAFETY: the checked spare range is disjoint from `s`. For a length
        // in W..=2*W, two W-byte copies cover it exactly; where they overlap
        // they write identical bytes. Publish only the complete UTF-8 piece.
        unsafe {
            let v = self.strings.as_mut_vec();
            let dst = v.as_mut_ptr().add(start);
            let src = s.as_ptr();
            if n >= 8 {
                dst.copy_from_nonoverlapping(src, 8);
                dst.add(n - 8).copy_from_nonoverlapping(src.add(n - 8), 8);
            } else if n >= 4 {
                dst.copy_from_nonoverlapping(src, 4);
                dst.add(n - 4).copy_from_nonoverlapping(src.add(n - 4), 4);
            } else if n >= 2 {
                dst.copy_from_nonoverlapping(src, 2);
                dst.add(n - 2).copy_from_nonoverlapping(src.add(n - 2), 2);
            } else if n == 1 {
                *dst = *src;
            }
            v.set_len(start + n);
        }
        Ok(())
    }
}

/// FxHash's word step, also used by text's byte hash. All fields are encoded explicitly:
/// neither enum padding nor addresses of recycled private styles are content identity.
struct BuildStamp(u64);

impl BuildStamp {
    #[inline]
    fn word(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    fn str(s: Str) -> u64 {
        (s.start as u64) << 32 | s.len as u64
    }
}

impl Tree {
    pub(crate) fn recycle(&mut self) {
        self.clear();
        self.recycled = true;
    }

    pub fn clear(&mut self) {
        self.clear_content();
        self.rects.clear();
        self.scroll_size.clear();
        self.bounds.clear();
        self.laid = 0;
        self.diff = None;
    }

    /// Returns false if a resolved style was edited after its build was stamped.
    fn clear_content(&mut self) -> bool {
        let valid = self.nodes.clear();
        self.text_nodes = 0;
        self.measure_leaves = 0;
        self.cold_nodes.clear();
        self.kinds.clear();
        self.ax.clear();
        self.other_roles.clear();
        self.key_strs.clear();
        self.strings.clear();
        self.handlers.clear();
        self.handler_fns.clear();
        #[cfg(all(feature = "preheat", target_os = "macos"))]
        if self.has_preloads {
            self.has_preloads = false;
            if let Some(fns) = self.preload_fns.as_mut().and_then(Rc::get_mut) {
                fns.clear();
            } else {
                self.preload_fns = None;
            }
        }
        self.items.clear();
        self.item_fns.clear();
        self.aspects.clear();
        self.aspect_fns.clear();
        self.overlays.clear();
        self.overlay_styles.clear();
        self.pixels.clear();
        self.gradients.clear();
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.natives.clear();
            self.root_max = None;
        }
        self.canvases.clear();
        self.canvas_fns.clear();
        self.build_stamp = 0;
        self.layout_bytes = 0;
        self.layout_reused = false;
        self.embeds = false;
        self.has_transitions = false;
        self.has_effects = false;
        self.embedded.clear();
        self.root = NONE;
        valid
    }

    /// Counts and root identity accompany the 64-bit content stamp in layout's records.
    pub(crate) fn layout_content(&self) -> (u64, usize, u32, u32) {
        (self.build_stamp, self.layout_bytes, self.nodes.len() as u32, self.root)
    }

    /// Only the layout engine may consume the old geometry of a changed tree.
    pub(crate) fn pending_layout(&self) -> Option<(u64, &[u32], bool)> {
        let d = self.diff.as_ref()?;
        (d.pending != 0).then_some((d.pending, &d.dirty, d.restyled))
    }

    /// `j` indexes the pending delta, not the node arena.
    pub(crate) fn same_mono_natural(&self, j: usize) -> bool {
        #[cfg(target_os = "macos")]
        if let Some(d) = &self.diff { return !d.restyled && d.mono[j]; }
        let _ = j;
        false
    }

    pub(crate) fn laid_out(&mut self, laid: u64, epoch: u32) {
        self.laid = laid;
        self.layout_epoch = epoch;
        if let Some(diff) = &mut self.diff {
            diff.pending = 0;
        }
    }

    /// Record the delta while reading final styles, topology and kinds to stamp the build.
    /// The ordinary (no history) loop has no digest loads, stores or comparisons.
    fn stamp<const DIFF: bool>(&mut self, diff: &mut BuildDiff) -> (bool, bool) {
        let mut input = 0;
        let mut external = false;
        let mut kinds_used = 0;
        let mut style = BuildStamp(0);
        let mut links = BuildStamp(0);
        let mut kinds = BuildStamp(0);
        let mut extra = BuildStamp(0);
        let mut ranges = BuildStamp(0);
        let mut fixed_text = false;
        let prefix = if DIFF { diff.text_edits(self) } else { None };
        let nodes: &[NodeData] = if prefix.is_some() { &[] } else { &self.nodes };
        for (i, n) in nodes.iter().enumerate() {
            let styled: &Styled = n;
            let stamp = styled.layout_stamp;
            style.word(stamp);
            links.word((n.first_child as u64) << 32 | n.next as u64);
            let kind = match n.kind(self) {
                Kind::Box => 0,
                Kind::Text(s) => {
                    ranges.word(BuildStamp::str(s));
                    fixed_text |= styled.fixed;
                    1
                }
                Kind::Image(ImageSrc::Symbol(s)) => { ranges.word(BuildStamp::str(s)); 2 }
                Kind::Input { value, placeholder, multiline, line_style, .. } => {
                    ranges.word(BuildStamp::str(value));
                    ranges.word(BuildStamp::str(placeholder));
                    if line_style != 0 {
                        extra.word(line_style as u64);
                    }
                    3 + multiline as u64
                }
                Kind::Image(ImageSrc::Bytes(bytes)) => {
                    extra.word(bytes.as_ptr().addr() as u64);
                    extra.word(bytes.len() as u64);
                    8
                }
                Kind::Image(ImageSrc::Pixels(i)) => {
                    let p = &self.pixels[i as usize];
                    extra.word(p.id());
                    extra.word((p.width() as u64) << 32 | p.height() as u64);
                    extra.word(p.scale().to_bits() as u64);
                    9
                }
                Kind::Items { count, layout, item } => {
                    extra.word((count as u64) << 32 | item as u64);
                    extra.word(n.extra(self).key);
                    match layout {
                        Collection::List { item_height } => { extra.word(item_height.to_bits() as u64); 10 }
                        Collection::Masonry { column_width, item_height, aspect } => {
                            extra.word((column_width.to_bits() as u64) << 32 | item_height.to_bits() as u64);
                            extra.word(aspect as u64);
                            external |= self.has_aspect(aspect);
                            11
                        }
                    }
                }
                Kind::View { entity, generation, .. } => {
                    extra.word((entity as u64) << 32 | generation as u64);
                    12
                }
                Kind::Native(_) => { external = true; 13 }
                Kind::Image(ImageSrc::Path(s)) => { external = true; ranges.word(BuildStamp::str(s)); 14 }
                Kind::Canvas(_) => 15,
            };
            kinds.word(kind);
            kinds_used |= kind;
            if DIFF {
                diff.record(i, n, stamp, kind, self, &mut input);
            }
        }
        if DIFF {
            diff.placeholders.truncate(input);
        }
        if let Some(seed) = prefix {
            style.0 = seed;
        } else {
            style.word(links.0);
            style.word(kinds.0);
            style.word(extra.0);
            if self.has_effects {
                style.word(1);
            }
            let base = style.0;
            if !fixed_text { style.word(ranges.0); }
            if DIFF { diff.prefix = (!fixed_text && input == 0).then_some((base, style.0)); }
        }
        if fixed_text {
            (self.build_stamp, self.layout_bytes) = self.layout_strings(style);
        } else {
            self.build_stamp = crate::text::fx_hash(self.strings.as_bytes(), style.0);
            self.layout_bytes = self.strings.len();
        }
        (external, kinds_used < 8)
    }

    /// Changing the byte length of a paint-only label shifts *all* later string offsets.
    /// Hash the remaining strings in node/field order instead (including placeholders,
    /// which can be appended out of order). Ordinary trees keep one bulk byte hash.
    #[inline(never)]
    fn layout_strings(&self, mut stamp: BuildStamp) -> (u64, usize) {
        let mut bytes = 0;
        let mut add = |s: Str| {
            let text = self.str(s).as_bytes();
            bytes += text.len();
            stamp.word(crate::text::fx_hash(text, 0));
        };
        for n in &self.nodes {
            match n.kind(self) {
                Kind::Text(_) if n.fixed && n.first_child == NONE => {}
                Kind::Text(s) | Kind::Image(ImageSrc::Symbol(s) | ImageSrc::Path(s)) => add(s),
                Kind::Input { value, placeholder, .. } => { add(value); add(placeholder); }
                _ => {}
            }
        }
        (stamp.0, bytes)
    }

    /// Shared style slots never change or get recycled. If all out-of-line
    /// kinds are boxes, the hot words and the string arena then include
    /// *all* layout inputs. They also include paint-only bits, so a miss must
    /// still take the canonical stamp path (fixed labels, tints, keys, etc.).
    fn hash_arena(&self) -> u64 {
        if self.nodes.len() < 256 || self.nodes.used != 0 || !self.kinds.iter().all(|k| matches!(k, Kind::Box)) {
            return 0;
        }
        // SAFETY: NodeCore is repr(C) and consists of eight initialized u32s
        // (size asserted above: 32 bytes, no padding). Hash only live nodes.
        let bytes = unsafe { std::slice::from_raw_parts(self.nodes.as_ptr().cast(), size_of_val(&*self.nodes)) };
        crate::text::fx_hash(self.strings.as_bytes(), crate::text::fx_hash(bytes, 0))
    }

    fn finish_build(&mut self, root: u32) {
        self.nodes.seal();
        let old = self.previous_layout.take().expect("began a build");
        let (before, after) = self.embedded.split_at(old.embedded);
        let handles = |&(pos, id, generation, _): &(_, _, _, _)| (pos, id, generation);
        let same_edges = before.iter().map(handles).eq(after.iter().map(handles));
        self.embedded.drain(..old.embedded);
        let valid = old.laid != 0 && old.rects.len() == old.nodes && old.nodes == self.nodes.len() && old.root == root && !self.has_transitions
            && !self.has_effects && self.layout_epoch == crate::layout::measure_epoch() && same_edges;
        let candidate = valid && self.nodes.len() <= BuildDiff::MAX_NODES && !self.embeds;
        let mut history = self.diff.take().filter(|_| candidate);
        let prior_arena = std::mem::take(&mut self.arena_stamp);
        let (external, supported) = if let Some(d) = &mut history {
            d.start(self.nodes.len(), old.laid);
            self.stamp::<true>(d)
        } else {
            if candidate && cfg!(all(target_arch = "aarch64", target_feature = "aes")) {
                self.arena_stamp = self.hash_arena();
            }
            if self.arena_stamp != 0 && self.arena_stamp == prior_arena {
                self.build_stamp = old.stamp;
                self.layout_bytes = old.strings;
                (false, true)
            } else {
                self.stamp::<false>(&mut BuildDiff::default())
            }
        };
        let same = valid && old.stamp == self.build_stamp && old.strings == self.layout_bytes;
        self.rects = old.rects;
        self.scroll_size = old.scroll_size;
        self.bounds = old.bounds;
        if !supported {
            history = None;
        } else if candidate && !same && history.is_none() {
            let mut d = Box::<BuildDiff>::default();
            d.strings.reserve(self.strings.len());
            d.start(self.nodes.len(), 0);
            self.stamp::<true>(&mut d);
            history = Some(d);
        }
        if same {
            self.laid = old.laid;
            self.layout_reused = !external;
            if let Some(d) = &mut history { d.pending = 0; }
        } else if history.as_ref().is_none_or(|d| d.pending == 0) {
            self.rects.clear();
            self.scroll_size.clear();
            self.bounds.clear();
        }
        self.diff = history;
    }

    /// Overlay `o` of node `idx` as (style before, style after) the closure ran. Applied at paint as
    /// `final.overlay(before, after)`, so later builder calls still apply.
    pub fn overlay(&self, idx: u32, o: u32) -> (&Style, Style) {
        let ov = &self.overlays[o as usize];
        let before = if ov.before == NONE { &self.nodes[idx as usize].style } else { &self.overlay_styles[ov.before as usize] };
        let after = if ov.full == NONE {
            Style { bg: ov.bg, gradient: ov.gradient, ..*before }
        } else {
            self.overlay_styles[ov.full as usize]
        };
        (before, after)
    }

    /// Whether anything drawn from here may be drawn away from where layout placed it.
    pub fn any_effects(&self) -> bool {
        self.has_effects || self.holds_effects
    }

    /// Whether an effect or an offset is in play on node `idx`, or would be hovered or pressed.
    pub fn effect(&self, idx: u32) -> bool {
        let n = &self.nodes[idx as usize];
        n.style.moves() || [n.extra(self).hover, n.extra(self).active].iter().any(|&o| o != NONE && self.overlay(idx, o).1.moves())
    }

    /// Sets node `idx`'s style after it was built, keeping what its overlays were recorded against.
    pub fn set_style(&mut self, idx: usize, style: Style) {
        self.layout_reused = false;
        self.diff = None;
        self.keep_befores(idx);
        self.has_transitions |= style.transition != Spring::NONE;
        self.has_effects |= style.moves();
        *self.style_mut(idx) = style;
        #[cfg(not(target_arch = "wasm32"))]
        if idx == self.root as usize {
            self.root_max = None;
        }
    }

    /// Holds the root to `room` or to the maximum it was built with, whichever is less. The room may
    /// grow again later: it is never held to an earlier one.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn limit_root(&mut self, room: Size) {
        let at = self.root as usize;
        let mut style = self.nodes[at].style;
        let own = self.root_max.unwrap_or((style.max_w, style.max_h));
        (style.max_w, style.max_h) = (own.0.at_most(room.w), own.1.at_most(room.h));
        if style != self.nodes[at].style {
            self.set_style(at, style);
            self.laid = 0;
        }
        self.root_max = Some(own);
    }

    #[inline(never)]
    fn style_mut(&mut self, idx: usize) -> &mut Style {
        &mut self.nodes.edit(idx).style
    }

    #[inline(always)]
    fn apply_step(&mut self, idx: usize, op: Op) {
        if matches!(op, Op::Grow) && self.nodes.data[idx].styled_role == BLANK.0 {
            self.nodes.data[idx].styled_role = SPACER.0;
            return;
        }
        let (first, key) = op.key();
        if key == 0 || matches!(op, Op::Round(_)) {
            self.keep_befores(idx);
        }
        let node = &mut self.nodes.data[idx];
        if key == 0 {
            let set = node.styled().step_set(first);
            return self.resolve_step(idx, op, set, 0);
        }
        if matches!(op, Op::Round(_)) {
            let src = node.styled();
            let set = src.step_set(first);
            let key = key | (src.0 as u64) << 16;
            if !src.private() && let Some(edge) = Self::scalar_edge(set, key) {
                node.set_styled(StyledId(edge as u16 as u32));
                return;
            }
            return self.resolve_step(idx, op, set, key);
        }
        let edge = BUILDING.with(|b| b.recent[first % RECENT_SETS].get());
        if (node.styled_role < SHARED_CAP as u32) & ((edge ^ key) >> 16 == node.styled_role as u64) {
            node.styled_role = edge as u16 as u32;
            return;
        }
        let mut miss = |unpack: fn(u32) -> Op| self.remember_scalar(idx, first, key, unpack);
        match op {
            Op::H(_) => miss(Op::H),
            Op::W(_) => miss(Op::W),
            Op::P(_) => miss(Op::P),
            Op::Px(..) => miss(|v| Op::Px(v, v)),
            Op::Py(..) => miss(|v| Op::Py(v, v)),
            Op::Gap(..) => miss(|v| Op::Gap(v, v)),
            Op::Size(_) => miss(Op::Size),
            Op::Weight(_) => miss(Op::Weight),
            Op::Shrink(_) => miss(Op::Shrink),
            Op::Opacity(_) => miss(Op::Opacity),
            Op::WFrac(_) => miss(Op::WFrac),
            Op::HFrac(_) => miss(Op::HFrac),
            Op::Mono => miss(|_| Op::Mono),
            Op::Grow => miss(|_| Op::Grow),
            _ => self.remember_step(idx, op, first, key),
        }
    }

    #[inline(always)]
    fn scalar_edge(set: usize, key: u64) -> Option<u64> {
        SCALAR[set].iter().map(|word| word.load(Ordering::Acquire)).find(|edge| edge & !0xffff == key)
    }

    #[cold]
    #[inline(never)]
    fn remember_scalar(&mut self, idx: usize, first: usize, key: u64, unpack: fn(u32) -> Op) {
        self.remember_step(idx, unpack((key >> 32) as u32), first, key);
    }

    #[cold]
    #[inline(never)]
    fn remember_step(&mut self, idx: usize, op: Op, first: usize, key: u64) {
        self.keep_befores(idx);
        let node = &mut self.nodes.data[idx];
        let src = node.styled();
        if src.private() {
            return op.apply(&mut node.style);
        }
        let set = src.step_set(first);
        let key = key | (src.0 as u64) << 16;
        if let Some(edge) = Self::scalar_edge(set, key) {
            node.set_styled(StyledId(edge as u16 as u32));
            BUILDING.with(|b| b.recent[first % RECENT_SETS].set(edge));
            return;
        }
        self.resolve_step(idx, op, set, key);
        let dst = self.nodes.data[idx].styled();
        if !dst.private() {
            BUILDING.with(|b| b.recent[first % RECENT_SETS].set(key | dst.0 as u64));
        }
    }

    #[cold]
    #[inline(never)]
    fn resolve_step(&mut self, idx: usize, op: Op, set: usize, key: u64) {
        let node = &mut self.nodes.data[idx];
        let src = node.styled();
        if !src.private() {
            // SAFETY: this tree is counted until it drops, and `retire` frees the table only at zero.
            let steps = unsafe { &*steps() };
            for entry in &steps[set] {
                let step = match entry.get() {
                    Some(step) => step,
                    None => Step::install(entry, node, op),
                };
                if step.src == src && step.op == op {
                    if key != 0 {
                        let packed = key | step.dst.0 as u64;
                        let bucket = &SCALAR[set];
                        if let Err(first) = bucket[0].compare_exchange(0, packed, Ordering::Release, Ordering::Relaxed)
                            && first & !0xffff != key
                        {
                            let _ = bucket[1].compare_exchange(0, packed, Ordering::Release, Ordering::Relaxed);
                        }
                    }
                    node.set_styled(step.dst);
                    return;
                }
            }
        } else {
            return op.apply(&mut node.style);
        }
        op.apply(self.style_mut(idx));
    }

    #[inline]
    fn keep_befores(&mut self, idx: usize) {
        if self.nodes[idx].styled_role & UNSAVED != 0 {
            self.save_befores(idx);
        }
    }

    /// Save each outstanding overlay's before style ahead of a change.
    #[cold]
    fn save_befores(&mut self, idx: usize) {
        self.nodes.data[idx].styled_role &= !UNSAVED;
        let n = &self.nodes[idx];
        let extra = &mut self.cold_nodes[n.payload_b as usize];
        let mut saved = NONE;
        for o in [&mut extra.hover, &mut extra.active] {
            if *o != NONE && self.overlays[*o as usize].before == NONE {
                if saved == NONE {
                    saved = self.overlay_styles.len() as u32;
                    self.overlay_styles.extend_from_slice(std::slice::from_ref(&self.nodes[idx].style));
                }
                let overlay = &mut self.overlays[*o as usize];
                if overlay.full == NONE {
                    let own = Overlay { before: saved, ..*overlay };
                    *o = self.overlays.len() as u32;
                    self.overlays.push(own);
                } else {
                    overlay.before = saved;
                }
            }
        }
    }

    pub fn str(&self, s: Str) -> &str {
        &self.strings[s.start as usize..(s.start + s.len) as usize]
    }

    /// Whether node `idx` has a handler of `kind`.
    pub fn has_handler(&self, idx: u32, kind: HandlerKind) -> bool {
        let mut h = self.nodes[idx as usize].extra(self).first_handler;
        while h != NONE {
            if self.handlers[h as usize].kind == kind {
                return true;
            }
            h = self.handlers[h as usize].next;
        }
        false
    }

    #[cfg(all(feature = "preheat", target_os = "macos"))]
    pub(crate) fn preload_handler(&self, h: u32) -> PreloadHandler {
        let handler = &self.handlers[h as usize];
        assert_eq!(handler.kind, HandlerKind::Preload);
        PreloadHandler(self.preload_fns.as_ref().unwrap().clone(), handler.f)
    }

    /// Runs handler `h` of this tree.
    pub fn run_handler(&self, h: u32, v: &mut dyn Any, e: &Event, cx: &mut Cx) {
        let f = self.handlers[h as usize].f;
        #[cfg(all(feature = "preheat", target_os = "macos"))]
        if self.handlers[h as usize].kind == HandlerKind::Preload {
            // SAFETY: `handler` packs every Preload into this tree's preload buffer.
            return unsafe { (f.call)(self.preload_fns.as_ref().unwrap(), f.at, v, e, cx) };
        }
        // SAFETY: `f` and its closure are this tree's, cleared together; `&self` keeps the closure while it runs.
        unsafe { (f.call)(&self.handler_fns, f.at, v, e, cx) }
    }

    /// Runs item builder `item` of this tree for item `i`, with the view's value.
    pub fn build_item(&self, item: u32, v: &dyn Any, i: usize) -> Node {
        let f = self.items[item as usize].f;
        // SAFETY: `f` and its closure are this tree's, cleared together; `&self` keeps the closure while it runs.
        unsafe { (f.call)(&self.item_fns, f.at, v, i) }
    }

    /// Whether `a` is one of this tree's masonry aspect closures.
    pub fn has_aspect(&self, a: u32) -> bool {
        a != NONE && (a as usize) < self.aspects.len()
    }

    /// Reads masonry aspect closure `a` of this tree into `ratios`; see `AspectCall`.
    pub fn read_aspects(&self, a: u32, v: &dyn Any, ratios: &mut Vec<f32>, count: usize) -> bool {
        let f = self.aspects[a as usize];
        // SAFETY: `f` and its closure are this tree's, cleared together; `&self` keeps the closure while it runs.
        unsafe { (f.call)(&self.aspect_fns, f.at, v, ratios, count) }
    }

    /// Paints canvas `i` of this tree into `bounds`.
    pub fn paint_canvas(&self, i: u32, c: &mut crate::canvas::Canvas, bounds: Rect) {
        let f = self.canvases[i as usize];
        // SAFETY: `f` and its closure are this tree's, cleared together; `&self` keeps the closure while it runs.
        unsafe { (f.call)(&self.canvas_fns, f.at, c, bounds) }
    }

    /// A node without details reads as empty without taking an arena slot.
    #[inline]
    pub fn ax(&self, node: &NodeData) -> Ax {
        let ax = node.extra(self).ax;
        if ax == NONE { Ax::default() } else { self.ax[ax as usize] }
    }

    pub(crate) fn role(&self, idx: u32) -> Role {
        let tag = (self.nodes[idx as usize].styled_role >> ROLE_SHIFT) as u8;
        if tag == u8::MAX {
            let (_, name) = self.other_roles.iter().rev().find(|(i, _)| *i == idx).expect("custom role");
            Role::Other(name)
        } else {
            Role::FIXED[tag as usize]
        }
    }

    /// Node `idx`'s accessibility details, made on first use.
    fn ax_mut(&mut self, idx: usize) -> &mut Ax {
        if self.nodes[idx].extra(self).ax == NONE {
            self.extra_mut(idx).ax = self.ax.len() as u32;
            self.ax.push(Ax::default());
        }
        let ax = self.nodes[idx].extra(self).ax;
        &mut self.ax[ax as usize]
    }

    pub(crate) fn push_str(&mut self, s: &str) -> Str {
        let start = self.strings.len() as u32;
        self.strings.push_str(s);
        Str { start, len: s.len() as u32 }
    }

    /// Monomorphize text, keys and labels. Do not cast based on a type's *name*:
    /// two crates may have the same name and expose identically named types.
    #[inline(always)]
    fn push_display<T: Display + ?Sized>(&mut self, b: &Building, v: &T) -> Str {
        let ty = display_type::<T>();
        let p = std::ptr::from_ref(v);
        macro_rules! integers {
            ($($unsigned:ty, $signed:ty;)*) => {$(
                if ty == TypeId::of::<$unsigned>() {
                    // SAFETY: this exact primitive has no lifetime parameters.
                    let n = unsafe { *p.cast::<$unsigned>() };
                    return self.push_decimal(n as u64, false);
                }
                if ty == TypeId::of::<$signed>() {
                    // SAFETY: likewise; unsigned_abs includes the signed minimum.
                    let n = unsafe { *p.cast::<$signed>() };
                    return self.push_decimal(n.unsigned_abs() as u64, n < 0);
                }
            )*};
        }
        integers! { usize, isize; u64, i64; u32, i32; u16, i16; u8, i8; }
        if ty == TypeId::of::<String>() {
            // SAFETY: concrete String has no lifetimes. Borrow rather than move it.
            return self.push_str(unsafe { &*p.cast::<String>() });
        }
        if ty == TypeId::of::<&str>() {
            // SAFETY: v is a live &str for at least this call.
            return self.push_str(unsafe { *p.cast::<&str>() });
        }
        if ty == TypeId::of::<&String>() {
            // SAFETY: likewise, v is a live &String.
            return self.push_str(unsafe { *p.cast::<&String>() });
        }
        if ty == TypeId::of::<std::fmt::Arguments>() {
            // SAFETY: v is an Arguments borrowing values live through this call.
            let args = unsafe { *p.cast::<std::fmt::Arguments>() };
            if let Some(s) = args.as_str() {
                return self.push_str(s);
            }
            return self.push_fmt(b, args);
        }
        self.push_fmt(b, format_args!("{v}"))
    }

    fn push_fmt(&mut self, b: &Building, args: std::fmt::Arguments<'_>) -> Str {
        struct Resume<'a>(&'a Building, *mut Tree);
        impl Drop for Resume<'_> {
            fn drop(&mut self) {
                self.0.ready.set(self.1);
            }
        }
        let _resume = Resume(b, b.ready.take());
        let start = self.strings.len() as u32;
        std::fmt::write(self, args).expect("Display impl returned an error");
        Str { start, len: self.strings.len() as u32 - start }
    }

    /// Append decimal pairs directly into the arena, without formatting or an intermediate string.
    #[inline(always)]
    fn push_decimal(&mut self, n: u64, negative: bool) -> Str {
        const PAIRS: [[u8; 2]; 100] = {
            let mut pairs = [[0; 2]; 100];
            let mut i = 0;
            while i < 100 {
                pairs[i] = [b'0' + i as u8 / 10, b'0' + i as u8 % 10];
                i += 1;
            }
            pairs
        };
        if !negative && n < 1_000_000 && self.strings.capacity() - self.strings.len() >= 8 {
            let start = self.strings.len();
            let n = n as u32;
            let lo = PAIRS[(n % 100) as usize];
            let mid = PAIRS[(n / 100 % 100) as usize];
            let hi = PAIRS[(n / 10_000) as usize];
            let last = u16::from_le_bytes(lo) as u64;
            let tail = u16::from_le_bytes(mid) as u64 | (last << 16);
            let digits = (tail << 16) | u16::from_le_bytes(hi) as u64;
            let leading = (digits ^ 0x0030_3030_3030).trailing_zeros() as usize / 8;
            let len = 6 - leading;
            // SAFETY: the eight-byte store stays within the checked spare space.
            // Publish only the 1..=6 ASCII digits; the remaining bytes stay spare.
            unsafe {
                let bytes = self.strings.as_mut_vec();
                let dst = bytes.as_mut_ptr().add(start);
                dst.cast::<u64>().write_unaligned((digits >> (8 * leading)).to_le());
                bytes.set_len(start + len);
            }
            return Str { start: start as u32, len: len as u32 };
        }
        self.push_decimal_wide(n, negative, &PAIRS)
    }

    #[inline(never)]
    fn push_decimal_wide(&mut self, mut n: u64, negative: bool, pairs: &[[u8; 2]; 100]) -> Str {
        let start = self.strings.len();
        const POWERS: [u64; 20] = {
            let mut values = [1; 20];
            let mut i = 1;
            while i < 20 {
                values[i] = values[i - 1] * 10;
                i += 1;
            }
            values
        };
        let exponent = (((n | 1).ilog2() * 1233) >> 12) as usize;
        let len = 1 + exponent + usize::from(n >= POWERS[exponent + 1]) + usize::from(negative);
        self.strings.reserve(len);
        // SAFETY: initialize exactly `len` spare bytes before changing the length.
        // The pair loop consumes two digits at a time; only ASCII is appended.
        unsafe {
            let bytes = self.strings.as_mut_vec();
            let tail = &mut bytes.spare_capacity_mut()[..len];
            let mut i = len;
            while n >= 100 {
                let [a, b] = pairs[(n % 100) as usize];
                n /= 100;
                i -= 2;
                tail[i].write(a);
                tail[i + 1].write(b);
            }
            let [a, b] = pairs[n as usize];
            tail[i - 1].write(b);
            if n >= 10 {
                tail[i - 2].write(a);
            }
            if negative {
                tail[0].write(b'-');
            }
            bytes.set_len(start + len);
        }
        Str { start: start as u32, len: len as u32 }
    }

    /// Iterates a node's children in order.
    pub fn children(&self, idx: u32) -> impl Iterator<Item = u32> + '_ {
        let mut c = self.nodes[idx as usize].first_child;
        std::iter::from_fn(move || {
            if c == NONE {
                return None;
            }
            let cur = c;
            c = self.nodes[c as usize].next;
            Some(cur)
        })
    }
}

/// A TypeId with regions erased, solely for the closed list in push_display.
/// Never use this for a general downcast: a matching ID cannot establish that
/// references are 'static or that arbitrary types are covariant in their lifetimes.
#[inline(always)]
fn display_type<T: ?Sized>() -> TypeId {
    use std::marker::PhantomData;
    trait Marker {
        fn id(&self) -> TypeId where Self: 'static;
    }
    impl<T: ?Sized> Marker for PhantomData<T> {
        #[inline(always)]
        fn id(&self) -> TypeId where Self: 'static {
            TypeId::of::<T>()
        }
    }
    let marker: &dyn Marker = &PhantomData::<T>;
    // SAFETY: erase the object bound on a zero-sized marker, not the lifetime
    // of the reference. No T is stored, read, moved or dropped by the marker.
    // Its sole method observes only T's type identity, independent of regions.
    let marker: &(dyn Marker + 'static) = unsafe { std::mem::transmute(marker) };
    marker.id()
}

/// The arena nodes are being built into, and whether it still holds the last build: it's cleared
/// when the first node goes in, so a render that returns `keep()` before building any leaves it.
struct Building {
    recent: [Cell<u64>; RECENT_SETS],
    ready: Cell<*mut Tree>,
    pending: Cell<*mut Tree>,
}

thread_local! {
    static BUILDING: Building = const { Building {
        ready: Cell::new(std::ptr::null_mut()),
        pending: Cell::new(std::ptr::null_mut()),
        recent: [const { Cell::new(0) }; RECENT_SETS],
    } };
    static NEXT_SERIAL: Cell<u32> = const { Cell::new(1) };
}

/// What `keep()` returns: no node of any tree.
const KEEP_SERIAL: u32 = 0;

/// Starts a new build in `t`: cleared, with a fresh serial.
fn begin_build(t: &mut Tree) {
    StyledId::init_templates();
    let mut old = BuiltLayout {
        stamp: t.build_stamp, nodes: t.nodes.len(), strings: t.layout_bytes, root: t.root,
        embedded: t.embedded.len(), laid: t.laid, rects: std::mem::take(&mut t.rects),
        scroll_size: std::mem::take(&mut t.scroll_size), bounds: std::mem::take(&mut t.bounds),
    };
    let embedded = std::mem::take(&mut t.embedded);
    if let Some(d) = &mut t.diff {
        std::mem::swap(&mut d.strings, &mut t.strings);
    }
    if !std::mem::take(&mut t.recycled) && !t.clear_content() {
        old.laid = 0;
    }
    t.embedded = embedded;
    t.laid = 0;
    t.previous_layout = Some(old);
    t.serial = next_serial();
}

fn next_serial() -> u32 {
    NEXT_SERIAL.with(|s| {
        let v = s.get();
        s.set(v.wrapping_add(1).max(1));
        v
    })
}

/// Runs `f` with `tree` as the arena new nodes go into. Restores the previous arena after,
/// so list items can be built while a view renders. The tree is cleared when `f` builds its first
/// node; if `f` returns `keep()` having built none, the tree is left exactly as it was.
pub(crate) fn build_into(tree: &mut Tree, f: impl FnOnce() -> Node) -> Node {
    let built = run_build::<false>(tree, f);
    if !built.is_keep() { tree.finish_build(built.idx); }
    built
}

fn run_build<const READY: bool>(tree: &mut Tree, f: impl FnOnce() -> Node) -> Node {
    let prev = BUILDING.with(|b| {
        if READY { (b.pending.take(), b.ready.replace(tree)) } else { (b.pending.replace(tree), b.ready.take()) }
    });
    struct Restore((*mut Tree, *mut Tree));
    impl Drop for Restore {
        fn drop(&mut self) {
            BUILDING.with(|b| {
                b.pending.set(self.0.0);
                b.ready.set(self.0.1);
            });
        }
    }
    let restore = Restore(prev);
    let built = f();
    let stale = !READY && BUILDING.with(|b| b.ready.get().is_null());
    drop(restore);
    if built.is_keep() {
        assert!(!READY, "`keep()` only applies to a view, not an item builder");
        assert!(
            stale,
            "`keep()` came after this render built nodes, which already replaced its last tree\n  = help: decide to keep before building anything, and return `keep()` alone"
        );
        assert!(!tree.nodes.is_empty(), "`keep()` in a view's first render: there's no earlier tree to keep\n  = help: build its nodes this time");
        return built;
    }
    if stale {
        begin_build(tree);
    }
    const MEMO_TEXTS: u32 = 8;
    let labels = tree.text_nodes.min(1 << (32 - TEXT_SHIFT)) as usize;
    if tree.text_memo.len() < labels && tree.text_nodes >= MEMO_TEXTS {
        tree.text_memo.resize_with(labels, Default::default);
    }
    if crate::style::lengths_round() {
        let scale = crate::text::build_scale();
        for i in 0..tree.nodes.len() {
            tree.keep_befores(i);
            let style = tree.style_mut(i);
            style.round_lengths(scale);
            tree.has_transitions |= style.transition != Spring::NONE;
        }
    }
    built
}

#[cold]
#[inline(never)]
fn begin_first_touch() -> *mut Tree {
    BUILDING.with(|b| {
        let p = b.pending.take();
        assert!(
            !p.is_null(),
            "nodes can only be built inside `render` or a list's `.item(..)` builder; \
             build this node there and pass it in"
        );
        // SAFETY: build_into supplied this exclusive pointer. Neither cell is
        // set while clearing, even if an old closure's destructor calls a builder.
        begin_build(unsafe { &mut *p });
        b.ready.set(p);
        p
    })
}

#[inline(always)]
fn with_tree<R>(f: impl FnOnce(&mut Tree) -> R) -> R {
    with_building(|t, _| f(t))
}

#[inline(always)]
fn with_building<R>(f: impl FnOnce(&mut Tree, &Building) -> R) -> R {
    BUILDING.with(|b| b.with_tree(|t| f(t, b)))
}

impl Building {
    #[inline(always)]
    fn with_tree<R>(&self, f: impl FnOnce(&mut Tree) -> R) -> R {
        let p = self.ready.get();
        let p = if p.is_null() { begin_first_touch() } else { p };
        // SAFETY: `build_into` keeps the tree alive and exclusively ours for the duration of the build,
        // and nothing else touches it while a builder method runs.
        let result = f(unsafe { &mut *p });
        // SAFETY: the only writers while a build is active are run_build
        // and push_fmt. Both restore this pointer on return, including on
        // unwind. Chained builders can reuse it across stores through `p`.
        debug_assert_eq!(self.ready.get(), p);
        unsafe { std::hint::assert_unchecked(self.ready.get() == p) };
        result
    }
}

fn new_node(kind: Kind) -> Node {
    with_tree(|t| push_node(t, kind))
}

#[inline(always)]
fn template(t: &mut Tree, styled: StyledId, kind: Kind) -> NodeData {
    let (tag_flags, payload_a, payload_b) = match kind {
        Kind::Box => (BOX, 0, 0),
        Kind::Text(s) => (TEXT | ((t.text_nodes - 1) << TEXT_SHIFT), s.start, s.len),
        Kind::Image(ImageSrc::Symbol(s)) => (SYMBOL, s.start, s.len),
        _ => {
            let idx = t.kinds.len() as u32;
            t.kinds.push(kind);
            (OUT_OF_LINE, idx, 0)
        }
    };
    NodeCore { styled_role: styled.0, parent: NONE, first_child: NONE, last_child: NONE, next: NONE, tag_flags, payload_a, payload_b }
}

#[inline(always)]
fn push_template(t: &mut Tree, styled: StyledId) -> Node {
    append(t, styled, Kind::Box)
}

#[inline(always)]
fn append(t: &mut Tree, styled: StyledId, kind: Kind) -> Node {
    let idx = t.nodes.len() as u32;
    assert_ne!(idx, NONE, "too many nodes in one tree");
    if matches!(kind, Kind::Text(_) | Kind::Input { .. } | Kind::Image(_) | Kind::Native(_) | Kind::Items { .. }) {
        t.measure_leaves += 1;
        t.text_nodes += u32::from(matches!(kind, Kind::Text(_)));
    }
    let node = template(t, styled, kind);
    t.nodes.data.push(node);
    Node { idx, serial: t.serial }
}

#[inline(always)]
fn push_node(t: &mut Tree, kind: Kind) -> Node {
    append(t, BLANK, kind)
}

/// A number usable as a length: any integer or float literal.
#[diagnostic::on_unimplemented(
    message = "`{Self}` isn't a number of points",
    note = "pass an integer or float, e.g. `.w(220)` or `.w(220.0)`"
)]
pub trait Points: Copy {
    fn points(self) -> f32;
}

macro_rules! impl_points {
    ($($t:ty),*) => { $(impl Points for $t { fn points(self) -> f32 { self as f32 } })* };
}
impl_points!(i32, u32, i64, u64, usize, isize, u16, i16, u8, f32, f64);

/// Something that can be a child: a `Node`, or an `Option<Node>` where `None` adds nothing.
#[diagnostic::on_unimplemented(
    message = "`{Self}` can't be a child",
    note = "children are nodes: wrap strings in `text(..)`, and map collections with `.children(v.iter().map(|x| ...))`"
)]
pub trait IntoChild {
    fn into_child(self) -> Option<Node>;
}

impl IntoChild for Node {
    fn into_child(self) -> Option<Node> {
        Some(self)
    }
}

impl IntoChild for Option<Node> {
    fn into_child(self) -> Option<Node> {
        self
    }
}

/// A box laying out children left to right.
#[inline]
pub fn row() -> Node {
    with_tree(|t| push_template(t, ROW))
}

/// Returned from `render`, alone: the view's last tree stands as it was, so nothing is built or
/// laid out again. For a render that only moved things `cx.slide` moves. Decide before building.
pub fn keep() -> Node {
    Node { idx: NONE, serial: KEEP_SERIAL }
}

/// A box laying out children top to bottom.
#[inline]
pub fn col() -> Node {
    with_tree(|t| push_template(t, BLANK))
}

/// A box stacking children on top of each other, all at its top-left.
#[inline]
pub fn stack() -> Node {
    with_tree(|t| push_template(t, STACK))
}

/// An empty box that takes up the remaining space in a row or column.
#[inline]
pub fn spacer() -> Node {
    with_tree(|t| push_template(t, SPACER))
}

/// Text. Anything printable works: `text("hi")`, `text(count)`, `text(format!(..))`.
#[inline(always)]
pub fn text(value: impl Display) -> Node {
    with_building(|t, b| {
        let s = t.push_display(b, &value);
        push_node(t, Kind::Text(s))
    })
}

/// An image file, decoded in the background at the size it's drawn.
pub fn image<'a>(src: impl IntoImage<'a>) -> Node {
    with_tree(|t| {
        let src = match src.into_image().0 {
            ImageArgKind::Path(p) => ImageSrc::Path(t.push_str(&p)),
            ImageArgKind::Bytes(b) => ImageSrc::Bytes(b),
            ImageArgKind::Pixels(p) => {
                t.pixels.push(p.clone());
                ImageSrc::Pixels(t.pixels.len() as u32 - 1)
            }
        };
        push_node(t, Kind::Image(src))
    })
}

/// What `image(..)` shows: a file path (`&str`, `&String`, `&Path`), encoded bytes that live
/// forever (`include_bytes!(..)`), or `&Pixels` you made.
#[diagnostic::on_unimplemented(
    message = "`{Self}` can't be shown by `image(..)`",
    note = "pass a file path, `include_bytes!(\"file.png\")`, or `&Pixels::new(w, h, scale, bgra)`"
)]
pub trait IntoImage<'a> {
    #[doc(hidden)]
    fn into_image(self) -> ImageArg<'a>;
}

/// An image source on its way into a node. Opaque.
#[doc(hidden)]
pub struct ImageArg<'a>(ImageArgKind<'a>);

enum ImageArgKind<'a> {
    Path(std::borrow::Cow<'a, str>),
    Bytes(&'static [u8]),
    Pixels(&'a crate::image::Pixels),
}

impl<'a> IntoImage<'a> for &'a str {
    fn into_image(self) -> ImageArg<'a> {
        ImageArg(ImageArgKind::Path(self.into()))
    }
}

impl<'a> IntoImage<'a> for &'a String {
    fn into_image(self) -> ImageArg<'a> {
        ImageArg(ImageArgKind::Path(self.as_str().into()))
    }
}

impl<'a> IntoImage<'a> for &'a std::path::Path {
    fn into_image(self) -> ImageArg<'a> {
        ImageArg(ImageArgKind::Path(self.to_string_lossy()))
    }
}

impl<'a> IntoImage<'a> for &'a std::path::PathBuf {
    fn into_image(self) -> ImageArg<'a> {
        ImageArg(ImageArgKind::Path(self.to_string_lossy()))
    }
}

impl IntoImage<'static> for &'static [u8] {
    fn into_image(self) -> ImageArg<'static> {
        ImageArg(ImageArgKind::Bytes(self))
    }
}

impl<const N: usize> IntoImage<'static> for &'static [u8; N] {
    fn into_image(self) -> ImageArg<'static> {
        ImageArg(ImageArgKind::Bytes(self))
    }
}

impl<'a> IntoImage<'a> for &'a crate::image::Pixels {
    fn into_image(self) -> ImageArg<'a> {
        ImageArg(ImageArgKind::Pixels(self))
    }
}

/// An SF Symbol by name, e.g. `symbol("folder")`. Sized with `.size(..)`, tinted with `.color(..)`.
#[inline]
pub fn symbol(name: &str) -> Node {
    with_tree(|t| {
        let s = t.push_str(name);
        push_node(t, Kind::Image(ImageSrc::Symbol(s)))
    })
}

/// A single-line text field showing `value`. Give it a `.key(..)` and an `.on_change(..)`.
pub fn input(value: &str) -> Node {
    #[cfg(target_os = "ios")]
    assert!(!crate::platform::embedded(), "input() needs Coffee's own window\n  help: use native::field(..) or native::secure_field(..) inside ios::embed");
    let v = with_tree(|t| t.push_str(value));
    new_node(Kind::Input { value: v, placeholder: Str::default(), multiline: false, line_style: 0, edit: None }).cursor(Cursor::Text)
}

/// A multi-line text editor showing `value`. Give it a `.key(..)` and an `.on_change(..)`.
pub fn editor(value: &str) -> Node {
    #[cfg(target_os = "ios")]
    assert!(!crate::platform::embedded(), "editor() needs Coffee's own window\n  help: use native::field(..) or native::secure_field(..) inside ios::embed");
    let v = with_tree(|t| t.push_str(value));
    new_node(Kind::Input { value: v, placeholder: Str::default(), multiline: true, line_style: 0, edit: None }).cursor(Cursor::Text)
}

/// A clickable box around `content` with a subtle hover. Add `.on_click(..)`.
pub fn button(content: Node) -> Node {
    let b = row()
        .items_center()
        .justify_center()
        .p(4)
        .rounded(5)
        .hover(|n| n.bg(rgba(0xffffff14)))
        .active(|n| n.bg(rgba(0xffffff24)))
        .child(content);
    b.ax(Role::Button)
}

/// `count` fixed-height rows; only visible rows are built. Set `.item_height(..)` and `.item(..)`.
pub fn list(count: usize) -> Node {
    new_node(Kind::Items { count: count as u32, layout: Collection::List { item_height: 24.0 }, item: NONE })
        .style(|s| s.overflow = Overflow::ScrollY)
}

/// `count` items in columns; only visible items are built. Set `.column_width(..)`, then
/// `.item_height(..)` for a uniform grid or `.item_aspect(..)` for masonry, then `.item(..)`.
pub fn masonry(count: usize) -> Node {
    new_node(Kind::Items {
        count: count as u32,
        layout: Collection::Masonry { column_width: 160.0, item_height: 160.0, aspect: NONE },
        item: NONE,
    })
    .style(|s| s.overflow = Overflow::ScrollY)
}

/// Real AppKit controls, and UIKit ones on iOS. They look and behave exactly like the system's,
/// and follow its redesigns.
#[cfg(not(target_arch = "wasm32"))]
pub mod native {
    use super::*;
    use crate::platform::native::{ButtonKind, Native};

    /// A system switch. `.on_change(..)` gets `e.value` 1.0 for on, 0.0 for off.
    pub fn switch(on: bool) -> Node {
        new_node(Kind::Native(Native::Switch { on, small: false, enabled: true, row: false }))
    }

    /// A system switch at the small control size, for a dense row or a menu. iOS has one size, so there it is the same as `switch`.
    pub fn small_switch(on: bool) -> Node {
        new_node(Kind::Native(Native::Switch { on, small: true, enabled: true, row: false }))
    }

    /// A system slider over `range`. `.on_change(..)` gets `e.value` while dragging, and
    /// `e.phase == Phase::Ended` on release.
    pub fn slider(value: f32, range: std::ops::RangeInclusive<f32>) -> Node {
        slider_node(value, range, 0.0)
    }

    /// A system slider that stops only at every `step` of `range`, with a tick mark at each on macOS; iOS rounds the value and draws no marks. Reports as `slider` does.
    pub fn stepped_slider(value: f32, range: std::ops::RangeInclusive<f32>, step: f32) -> Node {
        slider_node(value, range, if step.is_finite() && step > 0.0 { step } else { 0.0 })
    }

    fn slider_node(value: f32, range: std::ops::RangeInclusive<f32>, step: f32) -> Node {
        let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
        let (mut min, mut max) = (finite(*range.start()), finite(*range.end()));
        if max < min {
            std::mem::swap(&mut min, &mut max);
        }
        let value = finite(value).clamp(min, max);
        new_node(Kind::Native(Native::Slider { value, min, max, step, enabled: true }))
    }

    /// A system checkbox titled `title`. `.on_change(..)` gets `e.value` 1.0 for checked, 0.0 for not; the app sets `on`.
    pub fn checkbox(title: &str, on: bool) -> Node {
        button_of(ButtonKind::Checkbox, title, on)
    }

    /// A system radio button titled `title`. `.on_change(..)` gets `e.value` 1.0 when it is chosen. AppKit groups radios
    /// by their superview and these have none in common, so a group is the app's: it sets `on` of each from one value.
    pub fn radio(title: &str, on: bool) -> Node {
        button_of(ButtonKind::Radio, title, on)
    }

    /// A system push button titled `title`. `.on_change(..)` gets `e.value` 1.0 for each press.
    pub fn button(title: &str) -> Node {
        button_of(ButtonKind::Push, title, false)
    }

    /// A system push button that is the window's default: the system draws it in the accent colour and Return presses it. `.on_change(..)` gets `e.value` 1.0 for each press.
    pub fn default_button(title: &str) -> Node {
        button_of(ButtonKind::Default, title, false)
    }

    fn button_of(kind: ButtonKind, title: &str, on: bool) -> Node {
        let title = with_tree(|t| t.push_str(title));
        new_node(Kind::Native(Native::Button { kind, title, on, enabled: true }))
    }

    /// A system pop-up button over `items`, row `selected` showing. `.on_change(..)` gets `e.value` the index of the row
    /// chosen. Rows keep their order and may repeat a title; a title has no line break.
    pub fn popup(items: &[&str], selected: usize) -> Node {
        let rows: Vec<PopupItem> = items.iter().map(|t| PopupItem::Row(t)).collect();
        popup_items(&rows, selected)
    }

    /// A row of a pop-up menu: a choice (with an optional system symbol), a disabled section header, or a separator line.
    #[derive(Clone, Copy, Debug)]
    pub enum PopupItem<'a> {
        Row(&'a str),
        /// A choice with a system symbol before its title.
        SymbolRow(&'a str, &'a str),
        Header(&'a str),
        Separator,
    }

    /// A pop-up button over `items`, headers and separators included. `selected` and `e.value` count only the rows (`Row` and `SymbolRow`), from 0.
    pub fn popup_items(items: &[PopupItem], selected: usize) -> Node {
        let lines: Vec<String> = items
            .iter()
            .map(|item| match item {
                PopupItem::Row(title) => title.to_string(),
                PopupItem::SymbolRow(symbol, title) => {
                    let mark = crate::platform::native::SYMBOL;
                    format!("{mark}{symbol}{mark}{title}")
                }
                PopupItem::Header(title) => format!("{}{title}", crate::platform::native::HEADER),
                PopupItem::Separator => crate::platform::native::SEPARATOR.to_string(),
            })
            .collect();
        let items = with_tree(|t| t.push_str(&lines.join("\n")));
        new_node(Kind::Native(Native::Popup { items, selected, enabled: true, row: false }))
    }

    /// A system text field showing `text`. `.on_change(..)` gets `e.text` when the user commits it (Return, or leaving the field); the app decides what the text means and sets it back.
    pub fn field(text: &str) -> Node {
        field_of(text, false)
    }

    /// A text field that also asks for a step: ↑ and ↓ in it call `.on_change(..)` with `e.value` +1 or −1 (±10 with ⇧) and `e.text` the text as it stands, for the app to step its own number.
    pub fn stepping_field(text: &str) -> Node {
        field_of(text, true)
    }

    fn field_of(text: &str, stepping: bool) -> Node {
        let text = with_tree(|t| t.push_str(text));
        new_node(Kind::Native(Native::Field { text, stepping, enabled: true, row: false }))
    }

    /// A row of `items`, `selected` chosen. `.on_change(..)` gets `e.value` the index chosen.
    pub fn segmented(items: &[&str], selected: usize) -> Node {
        let items = with_tree(|t| t.push_str(&items.join("\n")));
        new_node(Kind::Native(Native::Segmented { items, selected }))
    }

    /// A spinning progress indicator, turning while it's painted.
    pub fn spinner() -> Node {
        new_node(Kind::Native(Native::Spinner))
    }

    /// A determinate progress bar filled to `value`, 0 to 1.
    pub fn progress(value: f32) -> Node {
        let value = if value.is_nan() { 0.0 } else { value.clamp(0.0, 1.0) };
        let bar = new_node(Kind::Native(Native::Progress { value }));
        if cfg!(target_os = "macos") { bar } else { bar.ax(Role::ProgressIndicator).ax_value(value) }
    }

    /// A system stepper holding `value` between the ends of `range`, stepping by `step`. `.on_change(..)`
    /// gets `e.value` the number it holds.
    pub fn stepper(value: f32, range: std::ops::RangeInclusive<f32>, step: f32) -> Node {
        let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
        let (mut min, mut max) = (finite(*range.start()), finite(*range.end()));
        if max < min {
            std::mem::swap(&mut min, &mut max);
        }
        let value = finite(value).clamp(min, max);
        let step = finite(step).abs().max(f32::EPSILON);
        new_node(Kind::Native(Native::Stepper { value, min, max, step }))
    }

    /// A password field showing `text` as dots. `.on_change(..)` gets `e.text` with every keystroke,
    /// paste included, and again when the user commits it; VoiceOver never reads the text out.
    pub fn secure_field(text: &str) -> Node {
        let text = with_tree(|t| t.push_str(text));
        new_node(Kind::Native(Native::SecureField { text }))
    }

    /// A calendar date picker showing `date`, a `"YYYY-MM-DD"` day. `.on_change(..)` gets `e.text` the
    /// day chosen, in the same words.
    pub fn date_picker(date: &str) -> Node {
        let date = with_tree(|t| t.push_str(date));
        new_node(Kind::Native(Native::DatePicker { date }))
    }

    /// A system colour well showing `color`, opening the system's colours. `.on_change(..)` gets
    /// `e.text` the colour chosen, as `color.to_hex()`.
    pub fn color_well(color: Color) -> Node {
        new_node(Kind::Native(Native::ColorWell { color }))
    }

    /// A system search field showing `text`. `.on_change(..)` gets `e.text` as it is typed, and again on Return.
    pub fn search_field(text: &str) -> Node {
        let text = with_tree(|t| t.push_str(text));
        new_node(Kind::Native(Native::Search { text, large: false }))
    }

    /// A system search field at the large control size, drawn as on a sidebar's glass. On macOS, ↓ in it also calls `.on_change` with `e.value` -1 and `e.text` as it stands, so an app can move into its results. iOS has one size and no ↓, so there it is the same as `search_field`.
    pub fn large_search_field(text: &str) -> Node {
        let text = with_tree(|t| t.push_str(text));
        new_node(Kind::Native(Native::Search { text, large: true }))
    }

    /// A translucent system material (Liquid Glass where the system has it) behind Coffee's drawing, its corners rounded by `corner_radius`. It takes no touches, so draw what answers them with `.above_native()`, and give it a size.
    pub fn glass(corner_radius: impl Points) -> Node {
        new_node(Kind::Native(Native::Glass { radius: corner_radius.points(), sidebar: false }))
    }

    /// The system's sidebar material behind Coffee's drawing, edge to edge with square corners, as System Settings and Finder have it. It takes no touches; draw over it with `.above_native()`, and give it a size.
    pub fn sidebar_glass() -> Node {
        new_node(Kind::Native(Native::Glass { radius: 0.0, sidebar: true }))
    }

    /// A system tab bar, `selected` tab showing: each `(title, symbol)` pair is a tab, the symbol the
    /// SF Symbol drawn beside it (empty for a title alone). Give it the full width and the bottom, where
    /// the system insets and floats its own Liquid Glass capsule. `.on_change(..)` gets `e.value` the
    /// tab chosen and `e.text` its title. A title has no tab and no line break.
    pub fn tab_bar(items: &[(&str, &str)], selected: usize) -> Node {
        let symbol = crate::platform::native::TAB_SYMBOL;
        let lines: Vec<String> = items
            .iter()
            .map(|(title, icon)| {
                assert!(
                    !title.contains(['\n', symbol]) && !icon.contains(['\n', symbol]),
                    "native::tab_bar's tab {title:?} has a tab or a line break in it\n  help: a tab's title and symbol are one line each, with no tab in them"
                );
                format!("{title}{symbol}{icon}")
            })
            .collect();
        let items = with_tree(|t| t.push_str(&lines.join("\n")));
        new_node(Kind::Native(Native::TabBar { items, selected }))
    }

    /// Any system view (an `NSView *` or `UIView *`), placed where layout puts this node, clipped where Coffee's
    /// own drawing clips, above Coffee's drawing or with `.below()` under it. Without a size it takes
    /// the view's `fittingSize`. `.on_change(..)` hears `native::send`.
    ///
    /// # Safety
    /// `nsview` must be a live NSView or UIView.
    pub unsafe fn view(nsview: *mut std::ffi::c_void) -> Node {
        with_tree(|t| t.natives.push(crate::sys::objc::Strong::retain(nsview)));
        crate::platform::native::clear_change(nsview as usize);
        new_node(Kind::Native(Native::View(nsview as usize)))
    }

    /// The view hosted under `key` in the window being built, for `native::view`: `make` runs the
    /// first time and returns a view you own (+1), which Coffee takes and releases on removal. The
    /// same key next frame is the same view; a view its node wasn't painted for is removed.
    /// Works in `render` and `.item(..)`. Make row keys from what the row shows, not its index.
    pub fn keyed(key: impl Display, make: impl FnOnce() -> *mut std::ffi::c_void) -> *mut std::ffi::c_void {
        let key = with_building(|t, b| {
            let s = t.push_display(b, &key);
            key_hash(t.str(s))
        });
        crate::platform::native::keyed(key, make)
    }

    pub use crate::platform::native::{on_placed, on_removed, send_change as send};
}

/// A box you paint yourself: `canvas(|c, bounds| c.line(..))`. Give it a size or `.grow()`.
/// The closure runs every frame the node is painted, even where a clip hides it (with the bounds
/// layout gave it), so capture the data it draws by value.
pub fn canvas(paint: impl Fn(&mut crate::canvas::Canvas, Rect) + 'static) -> Node {
    fn pack<F: Fn(&mut crate::canvas::Canvas, Rect) + 'static>(fns: &mut Closures, f: F) -> Packed<CanvasCall> {
        unsafe fn call<F: Fn(&mut crate::canvas::Canvas, Rect)>(fns: &Closures, at: u32, c: &mut crate::canvas::Canvas, r: Rect) {
            // SAFETY: `at` is where `pack` pushed this `F` (`Tree::paint_canvas`).
            (unsafe { fns.get::<F>(at) })(c, r)
        }
        Packed { at: fns.push(f), call: call::<F> }
    }
    let i = with_tree(|t| {
        t.canvases.push(pack(&mut t.canvas_fns, paint));
        t.canvases.len() as u32 - 1
    });
    new_node(Kind::Canvas(i))
}

/// Embeds another view. It renders itself and re-renders on its own.
pub fn view<T: View>(entity: &Entity<T>) -> Node {
    let kind = Kind::View { entity: entity.id, generation: entity.generation, render: render_fn::<T>() };
    with_tree(|t| {
        if let Kind::View { entity, generation, render } = kind {
            t.embeds = true;
            t.embedded.push((t.nodes.len() as u32, entity, generation, render));
        }
        push_node(t, kind)
    })
}

impl Node {
    /// Runs `f` on the arena and this node's index in it.
    fn with<R>(self, f: impl FnOnce(&mut Tree, usize) -> R) -> R {
        with_tree(|t| {
            self.check_serial(t);
            f(t, self.idx as usize)
        })
    }

    fn with_display(self, value: &impl Display, f: impl FnOnce(&mut Tree, usize, Str)) {
        with_building(|t, b| {
            self.check_serial(t);
            let s = t.push_display(b, value);
            f(t, self.idx as usize, s);
        })
    }

    /// Whether this is `keep()`.
    pub(crate) fn is_keep(self) -> bool {
        self.idx == NONE && self.serial == KEEP_SERIAL
    }

    fn check_serial(self, t: &Tree) {
        assert!(!self.is_keep(), "`keep()` isn't a node to style or nest; return it from `render`, alone");
        assert!(
            t.serial == self.serial,
            "this node was built in a different render; nodes can't be kept between renders or \
             moved between views. Build it again where it's used"
        );
    }

    fn style(self, f: impl FnOnce(&mut Style)) -> Node {
        with_tree(|t| {
            let i = self.idx as usize;
            self.check_serial(t);
            t.keep_befores(i);
            f(t.style_mut(i))
        });
        self
    }

    #[inline(always)]
    fn step(self, op: impl FnOnce() -> Op) -> Node {
        with_tree(|t| {
            if self.serial != t.serial {
                self.check_serial(t);
            }
            let op = op();
            t.apply_step(self.idx as usize, op);
        });
        self
    }

    /// Adds a child at the end.
    #[inline(always)]
    pub fn child(self, child: impl IntoChild) -> Node {
        if let Some(c) = child.into_child() {
            BUILDING.with(|b| self.link_child(b, c));
        }
        self
    }

    #[inline(always)]
    fn link_child(self, b: &Building, c: Node) {
        assert!(!c.is_keep(), "`keep()` isn't a node to style or nest; return it from `render`, alone");
        b.with_tree(|t| {
            assert!(t.serial == c.serial, "this child was built in a different render; build it again here");
            let nodes = &mut t.nodes.data;
            let child = &mut nodes[c.idx as usize];
            assert!(child.parent == NONE, "this node already has a parent; a node can only be added once");
            assert!(c.idx != self.idx, "a node can't be its own child");
            child.parent = self.idx;
            let parent = &mut nodes[self.idx as usize];
            let last = std::mem::replace(&mut parent.last_child, c.idx);
            if let Some(prev) = nodes.get_mut(last as usize) {
                prev.next = c.idx;
            } else {
                nodes[self.idx as usize].first_child = c.idx;
            }
        });
    }

    /// Adds every node from an iterator, in order.
    pub fn children(self, children: impl IntoIterator<Item = Node>) -> Node {
        let children = children.into_iter();
        let (count, upper) = children.size_hint();
        BUILDING.with(|b| {
            let mut sample = None;
            if count >= 4 && upper == Some(count) && !b.ready.get().is_null() {
                b.with_tree(|t| {
                    let cap = t.nodes.data.capacity();
                    if cap < Batch::LIMIT && count > cap - t.nodes.len() {
                        sample = Some(Sample(b, Batch::begin(&mut t.nodes, count)));
                    }
                });
            }
            children.for_each(|c| {
                self.link_child(b, c);
                if let Some(first) = sample.take() {
                    first.reserve();
                }
            });
        });
        self
    }

    /// Applies `f` only when `cond` is true: `.when(selected, |n| n.bg(SELECTED))`.
    pub fn when(self, cond: bool, f: impl FnOnce(Node) -> Node) -> Node {
        if cond { f(self) } else { self }
    }

    /// A stable identity across renders. Inputs, lists, and animated nodes need one.
    pub fn key(self, key: impl Display) -> Node {
        self.with_display(&key, |t, i, s| {
            let h = key_hash(t.str(s));
            t.key_strs.push((i as u32, s));
            t.extra_mut(i).key = h;
            #[cfg(not(target_arch = "wasm32"))]
            if matches!(
                t.nodes[i].kind(t),
                Kind::Native(
                    crate::platform::native::Native::Field { .. }
                        | crate::platform::native::Native::SecureField { .. }
                        | crate::platform::native::Native::Search { .. }
                )
            ) {
                crate::platform::native::clear_keyed_change(h);
            }
        });
        self
    }

    /// What VoiceOver says for this node. Needed on icon-only buttons.
    pub fn label(self, label: impl Display) -> Node {
        self.with_display(&label, |t, i, s| {
            if s.len > 0 || t.nodes[i].extra(t).ax != NONE {
                t.ax_mut(i).label = s;
            }
        });
        self
    }

    /// What assistive tech calls this node: `.ax(Role::Checkbox)`. A button, checkbox or other control
    /// is one element, with the text inside it as its label; a group, list, outline and the rest
    /// hold the elements under them. See `Role` for the vocabulary.
    pub fn ax(self, role: Role) -> Node {
        self.with(|t, i| {
            let tag = match role {
                Role::Other(name) => {
                    t.other_roles.push((i as u32, name));
                    u8::MAX
                }
                _ => Role::FIXED.iter().position(|&r| r == role).expect("fixed role") as u8,
            };
            let n = &mut t.nodes.data[i];
            n.styled_role = (n.styled_role & (SLOT_MASK | UNSAVED)) | ((tag as u32) << ROLE_SHIFT);
        });
        self
    }

    /// The AX subrole, by its NSAccessibility name: `.ax_subrole("AXOutlineRow")`,
    /// `.ax_subrole("AXSearchField")`.
    pub fn ax_subrole(self, subrole: &'static str) -> Node {
        self.with(|t, i| t.ax_mut(i).subrole = subrole);
        self
    }

    /// The AX identifier tests find this element by: `.ax_id("inspector.opacity")`.
    pub fn ax_id(self, id: impl Display) -> Node {
        self.with_display(&id, |t, i, s| {
            t.ax_mut(i).id = s;
        });
        self
    }

    /// The AX value: a checkbox's `1` or `0`, a slider's number, a pop-up button's chosen title. Static
    /// text and inputs report their own text unless you set this. A native control on a Mac keeps its own
    /// value, with this as the text spoken for it.
    pub fn ax_value(self, value: impl Display) -> Node {
        self.with_display(&value, |t, i, s| {
            t.ax_mut(i).value = Some(s);
        });
        self
    }

    /// How deep an outline row sits, from 0 for the top.
    pub fn ax_level(self, level: usize) -> Node {
        self.with(|t, i| t.ax_mut(i).level = Some(level as i32));
        self
    }

    /// On Mac, lets VoiceOver select (`e.value` 1, also on press) or deselect (0) a node with `ax_selected`.
    pub fn on_ax_select<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::AxSelect, "", f)
    }

    /// Adds a named VoiceOver action to this painted element on Mac without adding a mouse handler.
    pub fn on_ax_action<V: 'static>(self, name: &str, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        assert!(!name.is_empty(), "on_ax_action needs a name, e.g. on_ax_action(\"Open\", ...)");
        self.handler(HandlerKind::AxAction, name, f)
    }

    /// Whether the element is selected, as an outline row or a tab is.
    pub fn ax_selected(self, selected: bool) -> Node {
        self.with(|t, i| t.ax_mut(i).selected = Some(selected));
        self
    }

    /// Tells assistive tech on the Mac whether a control the app draws itself can be used. It changes neither the look nor the handlers; `.enabled()` is for native controls.
    pub fn ax_enabled(self, on: bool) -> Node {
        self.with(|t, i| t.ax_mut(i).disabled = !on);
        self
    }

    /// Leaves this node and everything in it out of what assistive tech sees.
    pub fn ax_hidden(self) -> Node {
        self.with(|t, i| t.ax_mut(i).hidden = true);
        self
    }

    /// The pointer looks through this node, and through anything inside it that has no handler,
    /// hover, cursor or `.opaque()`. For overlays and drag ghosts.
    pub fn passthrough(self) -> Node {
        self.with(|t, i| t.nodes.data[i].set_hit(Hit::Pass));
        self
    }

    /// Blocks the pointer from what's beneath this node, its ancestors included, with or without
    /// handlers of its own. Scrolling goes through.
    pub fn opaque(self) -> Node {
        self.with(|t, i| t.nodes.data[i].set_hit(Hit::Opaque));
        self
    }

    /// Greys out a native push, default, checkbox or radio button, switch, slider, pop-up or text
    /// field as the system does while `on` is false, and stops it taking input; does nothing on any
    /// other node.
    pub fn enabled(self, on: bool) -> Node {
        #[cfg(not(target_arch = "wasm32"))]
        self.with(|t, i| {
            use crate::platform::native::Native;
            if let Kind::Native(spec) = t.nodes[i].kind(t) {
                *t.kind_mut(i) = Kind::Native(match spec {
                    Native::Button { kind, title, on: state, .. } => Native::Button { kind, title, on: state, enabled: on },
                    Native::Switch { on: state, small, row, .. } => Native::Switch { on: state, small, enabled: on, row },
                    Native::Slider { value, min, max, step, .. } => Native::Slider { value, min, max, step, enabled: on },
                    Native::Popup { items, selected, row, .. } => Native::Popup { items, selected, enabled: on, row },
                    Native::Field { text, stepping, row, .. } => Native::Field { text, stepping, enabled: on, row },
                    other => other,
                });
            }
        });
        #[cfg(target_arch = "wasm32")]
        let _ = on;
        self
    }

    /// Gives a native switch, pop-up or text field the look it has in a System Settings row: a mini switch, a pop-up as wide as its chosen row that shows its border under the pointer, a plain right-aligned field. A text field in a row also sends its text as it is typed, and again on Return or leaving it. Does nothing on any other node, or on iOS.
    pub fn in_row(self) -> Node {
        #[cfg(not(target_arch = "wasm32"))]
        self.with(|t, i| {
            use crate::platform::native::Native;
            if let Kind::Native(spec) = t.nodes[i].kind(t) {
                *t.kind_mut(i) = Kind::Native(match spec {
                    Native::Switch { on, small, enabled, .. } => Native::Switch { on, small, enabled, row: true },
                    Native::Popup { items, selected, enabled, .. } => Native::Popup { items, selected, enabled, row: true },
                    Native::Field { text, stepping, enabled, .. } => Native::Field { text, stepping, enabled, row: true },
                    other => other,
                });
            }
        });
        self
    }

    /// Puts this native view in a container under the Metal view, showing where Coffee draws nothing.
    /// It never gets input, and its window has to be see-through, like `.transparent()`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn below(self) -> Node {
        self.with(|t, i| {
            assert!(matches!(t.nodes[i].kind(t), Kind::Native(_)), "`.below()` only applies to native views, such as `native::view(..)`");
            let d = &mut t.nodes.data[i];
            d.tag_flags |= BELOW;
            d.set_hit(Hit::Pass);
        });
        self
    }

    /// Draws this node and everything in it in a second, transparent layer above the window's hosted native views, which Coffee's own drawing otherwise sits under:
    /// glyphs and labels over an AppKit glass view. The layer exists once such a node paints, and a window that has none draws, hits and reads out without one.
    /// What's inside is drawn after (over) everything outside it, wherever it comes in the tree; a backdrop blur in it sees only the layer's own drawing.
    pub fn above_native(self) -> Node {
        self.with(|t, i| t.nodes.data[i].tag_flags |= ABOVE);
        self
    }

    /// Dragging this node moves the window. Use on toolbars under a transparent titlebar.
    pub fn titlebar_drag(self) -> Node {
        self.with(|t, i| t.nodes.data[i].tag_flags |= TITLEBAR);
        self
    }

    /// The system tooltip shown when the pointer rests on this node; on a Mac VoiceOver reads it as help.
    pub fn tooltip(self, text: impl Display) -> Node {
        self.with_display(&text, |t, i, s| {
            if s.len > 0 || t.nodes[i].extra(t).ax != NONE {
                t.ax_mut(i).tooltip = s;
            }
        });
        self
    }

    /// Styles applied while the pointer is over the node: `.hover(|n| n.bg(HOVER))`.
    pub fn hover(self, f: impl FnOnce(Node) -> Node) -> Node {
        let i = self.capture(f);
        self.with(|t, n| t.extra_mut(n).hover = i);
        self
    }

    /// Styles applied while the node is pressed.
    pub fn active(self, f: impl FnOnce(Node) -> Node) -> Node {
        let i = self.capture(f);
        self.with(|t, n| t.extra_mut(n).active = i);
        self
    }

    /// Runs `f` on the node, records the style after as an overlay, puts the style back, and
    /// returns the overlay's index. The node's other overlays are set aside while `f` runs, so what
    /// it changes doesn't count as a change after them.
    fn capture(self, f: impl FnOnce(Node) -> Node) -> u32 {
        let (before, saved, hover, active) = self.with(|t, i| {
            let n = &mut t.nodes.data[i];
            n.styled_role &= !UNSAVED;
            let before = n.styled();
            let saved = before.private().then(|| n.style);
            let n = t.extra_mut(i);
            (before, saved, std::mem::replace(&mut n.hover, NONE), std::mem::replace(&mut n.active, NONE))
        });
        let r = f(self);
        let other = (r != self).then(|| r.with(|t, i| t.nodes[i].style));
        self.with(|t, i| {
            t.keep_befores(i);
            let n = &mut t.nodes.data[i];
            let after = other.unwrap_or(n.style);
            if n.styled().private() {
                let base = saved.unwrap_or_else(|| {
                    // SAFETY: absent a saved copy, `before` is a shared immutable style.
                    unsafe { (*before.ptr()).style }
                });
                let s = n.private_mut();
                s.style = base;
                s.paint = None;
                s.plain_grow = false;
            } else {
                n.set_styled(before);
            }
            let style = n.style;
            let n = t.extra_mut(i);
            if n.hover == NONE {
                n.hover = hover;
            }
            if n.active == NONE {
                n.active = active;
            }
            let (bg, gradient) = (after.bg, after.gradient);
            let full = if r == self && after == (Style { bg, gradient, ..style }) {
                NONE
            } else {
                let at = t.overlay_styles.len() as u32;
                t.overlay_styles.push(after);
                at
            };
            t.nodes.data[i].styled_role |= UNSAVED;
            if full == NONE {
                let bits = |c: Color| [c.r, c.g, c.b, c.a].map(f32::to_bits);
                for (j, ov) in t.overlays.iter().enumerate().rev().take(2) {
                    if ov.before == NONE && ov.full == NONE && ov.gradient == gradient && bits(ov.bg) == bits(bg) {
                        return j as u32;
                    }
                }
            }
            t.overlays.push(Overlay { before: NONE, full, bg, gradient });
            t.overlays.len() as u32 - 1
        })
    }

    #[inline]
    pub fn w(self, v: impl Points) -> Node {
        self.step(|| Op::W(v.points().to_bits()))
    }
    #[inline]
    pub fn h(self, v: impl Points) -> Node {
        self.step(|| Op::H(v.points().to_bits()))
    }
    pub fn w_full(self) -> Node {
        self.w_frac(1.0)
    }
    pub fn h_full(self) -> Node {
        self.h_frac(1.0)
    }
    /// Full width and height of the parent.
    pub fn size_full(self) -> Node {
        self.w_full().h_full()
    }
    /// Width as a fraction of the parent, 0..1.
    pub fn w_frac(self, f: f32) -> Node {
        self.step(|| Op::WFrac(f.to_bits()))
    }
    pub fn h_frac(self, f: f32) -> Node {
        self.step(|| Op::HFrac(f.to_bits()))
    }
    pub fn min_w(self, v: impl Points) -> Node {
        self.style(|s| s.min_w = Len::Px(v.points()))
    }
    pub fn min_h(self, v: impl Points) -> Node {
        self.style(|s| s.min_h = Len::Px(v.points()))
    }
    pub fn max_w(self, v: impl Points) -> Node {
        self.style(|s| s.max_w = Len::Px(v.points()))
    }
    pub fn max_h(self, v: impl Points) -> Node {
        self.style(|s| s.max_h = Len::Px(v.points()))
    }
    /// Width / height ratio.
    pub fn aspect(self, ratio: f32) -> Node {
        self.style(|s| s.aspect = ratio)
    }
    /// Take the remaining space along the parent's main axis.
    #[inline(always)]
    pub fn grow(self) -> Node {
        self.step(|| Op::Grow)
    }
    /// How much this node gives up when space is short. 0 = never shrink.
    pub fn shrink(self, f: f32) -> Node {
        self.step(|| Op::Shrink(f.to_bits()))
    }
    pub fn row_dir(self) -> Node {
        self.style(|s| s.dir = Dir::Row)
    }
    pub fn col_dir(self) -> Node {
        self.style(|s| s.dir = Dir::Col)
    }
    /// Wrap children onto new lines when they don't fit.
    pub fn wrap(self) -> Node {
        self.style(|s| s.flags |= Style::WRAP)
    }

    #[inline]
    pub fn p(self, v: impl Points) -> Node {
        self.step(|| Op::P(v.points().to_bits()))
    }
    #[inline]
    pub fn px(self, v: impl Points) -> Node {
        self.step(|| Op::Px(v.points().to_bits(), v.points().to_bits()))
    }
    pub fn py(self, v: impl Points) -> Node {
        self.step(|| Op::Py(v.points().to_bits(), v.points().to_bits()))
    }
    pub fn pt(self, v: impl Points) -> Node {
        self.style(|s| s.pad[0] = v.points())
    }
    pub fn pr(self, v: impl Points) -> Node {
        self.style(|s| s.pad[1] = v.points())
    }
    pub fn pb(self, v: impl Points) -> Node {
        self.style(|s| s.pad[2] = v.points())
    }
    pub fn pl(self, v: impl Points) -> Node {
        self.style(|s| s.pad[3] = v.points())
    }
    pub fn m(self, v: impl Points) -> Node {
        self.style(|s| s.margin = [v.points(); 4])
    }
    pub fn mx(self, v: impl Points) -> Node {
        self.style(|s| (s.margin[1], s.margin[3]) = (v.points(), v.points()))
    }
    pub fn my(self, v: impl Points) -> Node {
        self.style(|s| (s.margin[0], s.margin[2]) = (v.points(), v.points()))
    }
    pub fn mt(self, v: impl Points) -> Node {
        self.style(|s| s.margin[0] = v.points())
    }
    pub fn mr(self, v: impl Points) -> Node {
        self.style(|s| s.margin[1] = v.points())
    }
    pub fn mb(self, v: impl Points) -> Node {
        self.style(|s| s.margin[2] = v.points())
    }
    pub fn ml(self, v: impl Points) -> Node {
        self.style(|s| s.margin[3] = v.points())
    }
    /// Space between children (and between wrapped lines).
    #[inline]
    pub fn gap(self, v: impl Points) -> Node {
        self.step(|| Op::Gap(v.points().to_bits(), v.points().to_bits()))
    }
    pub fn gap_x(self, v: impl Points) -> Node {
        self.style(|s| s.gap_x = v.points())
    }
    pub fn gap_y(self, v: impl Points) -> Node {
        self.style(|s| s.gap_y = v.points())
    }

    pub fn items_start(self) -> Node {
        self.step(|| Op::Align(Align::Start))
    }
    #[inline]
    pub fn items_center(self) -> Node {
        self.step(|| Op::Align(Align::Center))
    }
    pub fn items_end(self) -> Node {
        self.step(|| Op::Align(Align::End))
    }
    pub fn items_stretch(self) -> Node {
        self.step(|| Op::Align(Align::Stretch))
    }
    pub fn justify_start(self) -> Node {
        self.step(|| Op::Justify(Justify::Start))
    }
    pub fn justify_center(self) -> Node {
        self.step(|| Op::Justify(Justify::Center))
    }
    pub fn justify_end(self) -> Node {
        self.step(|| Op::Justify(Justify::End))
    }
    pub fn justify_between(self) -> Node {
        self.step(|| Op::Justify(Justify::Between))
    }
    pub fn justify_around(self) -> Node {
        self.step(|| Op::Justify(Justify::Around))
    }
    pub fn justify_evenly(self) -> Node {
        self.step(|| Op::Justify(Justify::Evenly))
    }
    pub fn self_start(self) -> Node {
        self.style(|s| s.align_self = Some(Align::Start))
    }
    pub fn self_center(self) -> Node {
        self.style(|s| s.align_self = Some(Align::Center))
    }
    pub fn self_end(self) -> Node {
        self.style(|s| s.align_self = Some(Align::End))
    }

    /// Take the node out of the flow and place it against its parent with `top/right/bottom/left`.
    pub fn absolute(self) -> Node {
        self.style(|s| s.position = Position::Absolute)
    }
    pub fn top(self, v: impl Points) -> Node {
        self.style(|s| s.inset.set(0, v.points()))
    }
    pub fn right(self, v: impl Points) -> Node {
        self.style(|s| s.inset.set(1, v.points()))
    }
    pub fn bottom(self, v: impl Points) -> Node {
        self.style(|s| s.inset.set(2, v.points()))
    }
    pub fn left(self, v: impl Points) -> Node {
        self.style(|s| s.inset.set(3, v.points()))
    }
    /// All four insets.
    pub fn inset(self, v: impl Points) -> Node {
        self.style(|s| s.inset = [Some(v.points()); 4].into())
    }
    /// Center an absolute node horizontally in its parent.
    pub fn center_x(self) -> Node {
        self.style(|s| s.flags |= Style::CENTER_X)
    }
    /// Center an absolute node vertically in its parent.
    pub fn center_y(self) -> Node {
        self.style(|s| s.flags |= Style::CENTER_Y)
    }

    /// Clip children to this node's (rounded) bounds.
    pub fn clip(self) -> Node {
        self.step(|| Op::Overflow(Overflow::Clip))
    }
    /// Clip children (or keep scrolling them) and fade them to clear over these distances in from
    /// the top, right, bottom and left edges, on a smoothstep; 0 keeps an edge hard. Inside two
    /// faded nodes both fades apply; a third, further out, doesn't.
    /// How clear each edge `fade_edges` softens goes at its very edge, top, right, bottom, left:
    /// 1 (the default) fades to nothing, 0.5 to half, 0 not at all, over the same fixed width.
    pub fn fade_strength(self, top: f32, right: f32, bottom: f32, left: f32) -> Node {
        let strength = [top, right, bottom, left].map(|k| k.clamp(0.0, 1.0));
        self.style(|s| s.fade_strength = strength)
    }
    pub fn fade_edges(self, top: impl Points, right: impl Points, bottom: impl Points, left: impl Points) -> Node {
        let fade = [top.points(), right.points(), bottom.points(), left.points()];
        self.style(|s| {
            s.fade = fade;
            if s.overflow == Overflow::Visible {
                s.overflow = Overflow::Clip;
            }
        })
    }
    /// Scroll children vertically when they overflow. Needs a `.key(..)` to keep its position.
    pub fn scroll_y(self) -> Node {
        self.step(|| Op::Overflow(Overflow::ScrollY))
    }
    /// Scroll children horizontally when they overflow.
    pub fn scroll_x(self) -> Node {
        self.step(|| Op::Overflow(Overflow::ScrollX))
    }
    /// Scroll children both ways when they overflow.
    pub fn scroll(self) -> Node {
        self.step(|| Op::Overflow(Overflow::Scroll))
    }

    pub fn bg(self, c: Color) -> Node {
        self.step(|| Op::Bg([c.r, c.g, c.b, c.a].map(f32::to_bits)))
    }
    /// A gradient over the background, spanning the node's box: `bg_gradient(Gradient::linear(90.0, &[(0.0, a), (1.0, b)]))`.
    pub fn bg_gradient(self, gradient: crate::gradient::Gradient) -> Node {
        self.with(|t, i| {
            t.gradients.push(gradient);
            t.style_mut(i).gradient = t.gradients.len() as u32;
        });
        self
    }
    /// Border on all sides.
    pub fn border(self, width: impl Points, c: Color) -> Node {
        self.style(|s| (s.border, s.border_color) = ([width.points(); 4], c))
    }
    pub fn border_t(self, width: impl Points, c: Color) -> Node {
        self.style(|s| (s.border[0], s.border_color) = (width.points(), c))
    }
    pub fn border_r(self, width: impl Points, c: Color) -> Node {
        self.style(|s| (s.border[1], s.border_color) = (width.points(), c))
    }
    pub fn border_b(self, width: impl Points, c: Color) -> Node {
        self.style(|s| (s.border[2], s.border_color) = (width.points(), c))
    }
    pub fn border_l(self, width: impl Points, c: Color) -> Node {
        self.style(|s| (s.border[3], s.border_color) = (width.points(), c))
    }
    /// Corner radius on all corners.
    #[inline]
    pub fn rounded(self, r: impl Points) -> Node {
        self.step(|| Op::Round(r.points().to_bits()))
    }
    /// Fully rounded ends (a pill or a circle).
    pub fn rounded_full(self) -> Node {
        self.rounded(f32::INFINITY)
    }
    /// Corner radii: top-left, top-right, bottom-right, bottom-left.
    pub fn corners(self, tl: impl Points, tr: impl Points, br: impl Points, bl: impl Points) -> Node {
        self.style(|s| s.radius = [tl.points(), tr.points(), br.points(), bl.points()])
    }
    /// Quarter-circle corners instead of the continuous curve: the border, clip, image, backdrop blur and shadow follow.
    pub fn circular(self) -> Node {
        self.style(|s| s.curve = Curve::Circular)
    }
    /// Continuous corners with the edge of a Core Animation layer's corner (`Curve::Layer`).
    pub fn layer_corners(self) -> Node {
        self.style(|s| s.curve = Curve::Layer)
    }
    pub fn opacity(self, o: f32) -> Node {
        self.step(|| Op::Opacity(o.to_bits()))
    }
    pub fn shadow(self, sh: Shadow) -> Node {
        self.style(|s| s.shadow = sh)
    }
    /// Blur whatever is behind this node by `radius` points.
    pub fn backdrop_blur(self, radius: impl Points) -> Node {
        self.style(|s| s.backdrop_blur = radius.points())
    }
    /// Sets part of an effect, which layout has to know of before paint may skip the node.
    fn effect(self, f: impl FnOnce(&mut Style)) -> Node {
        self.style(f).with(|t, i| t.has_effects |= t.nodes[i].style.moves());
        self
    }
    /// Blur this node and everything in it, as one picture, by `radius` points .
    pub fn content_blur(self, radius: impl Points) -> Node {
        self.effect(|s| s.content_blur = radius.points())
    }
    /// Scale the picture of this node and everything in it about its centre. Layout doesn't change.
    pub fn scale(self, factor: f32) -> Node {
        self.scale_from(factor, Anchor::Center)
    }
    /// `.scale` about another point: `.scale_from(0.5, Anchor::Bottom)` keeps the bottom edge in place.
    pub fn scale_from(self, factor: f32, anchor: Anchor) -> Node {
        self.effect(|s| (s.scale, s.scale_anchor) = (factor, anchor))
    }
    /// Turn the picture of this node and everything in it about its horizontal centre line, in perspective: at 90 it is edge-on and gone, and on the way there its bottom comes nearer.
    pub fn tilt_x(self, degrees: f32) -> Node {
        self.effect(|s| s.tilt_x = degrees)
    }
    /// Turn the picture of this node and everything in it about its centre, clockwise for positive `degrees`. Layout doesn't change.
    pub fn rotate(self, degrees: f32) -> Node {
        self.effect(|s| s.rotate = degrees)
    }
    /// Turn the picture of this node and everything in it about its centre without end, clockwise, once every `seconds`. The system turns it where it can, so a spinner costs no frames. Layout doesn't change.
    ///
    /// A node spins or breathes: the later of `spin` and `breathe` replaces the earlier.
    pub fn spin(self, seconds: f32) -> Node {
        assert!(seconds.is_finite() && seconds > 0.0, "spin({seconds}): seconds a turn, such as 1.0; leave `.spin` out to stand still");
        self.effect(|s| s.motion = Motion::spin(seconds))
    }
    /// Fade the picture of this node and everything in it to `low` of its opacity and back without end, in 12 held steps, once every `seconds`. The system fades it where it can, so a breathing mark costs no frames. Layout doesn't change.
    ///
    /// A node spins or breathes: the later of `spin` and `breathe` replaces the earlier. `seconds` is kept to the millisecond, from 0.001 to 8388, and `low` to 1/255.
    pub fn breathe(self, seconds: f32, low: f32) -> Node {
        assert!(seconds.is_finite() && seconds > 0.0, "breathe({seconds}, {low}): seconds a breath, such as 2.0; leave `.breathe` out to hold still");
        assert!((0.0..=1.0).contains(&low), "breathe({seconds}, {low}): low is the share of its opacity it fades to, 0.0 to 1.0, such as 0.4");
        self.effect(|s| s.motion = Motion::breathe(seconds, low))
    }
    /// Move the picture of this node and everything in it `dx` points right and `dy` down. Layout doesn't change, so siblings stay where they are.
    pub fn offset(self, dx: impl Points, dy: impl Points) -> Node {
        self.effect(|s| s.offset = [dx.points(), dy.points()])
    }
    /// Hide the node but keep its space.
    pub fn invisible(self) -> Node {
        self.style(|s| s.flags |= Style::HIDDEN)
    }
    /// Image scaling: cover the box (default).
    pub fn fill(self) -> Node {
        self.style(|s| s.fit = Fit::Fill)
    }
    /// Image scaling: stretch to the box exactly, ignoring the image's aspect ratio.
    pub fn stretch(self) -> Node {
        self.style(|s| s.fit = Fit::Stretch)
    }
    /// Image scaling: fit inside the box.
    pub fn contain(self) -> Node {
        self.style(|s| s.fit = Fit::Contain)
    }
    /// Draws AppKit-style overlay scroll bars on this scroll container: they appear while it scrolls and
    /// fade out, show a track and thicken under the pointer, and their knobs drag. Where the system asks
    /// for "Show scroll bars: Always" they stay on screen. Off unless asked for, so a container doesn't change under an app.
    pub fn indicators(self) -> Node {
        self.style(|s| s.flags |= Style::INDICATORS)
    }
    /// Draw this image in shades of gray, by its luminance.
    pub fn grayscale(self) -> Node {
        self.style(|s| s.flags |= Style::GRAYSCALE)
    }
    /// Draw this image's alpha in `color`, ignoring its own colours: a template icon, tinted for light or dark.
    pub fn tint(self, color: Color) -> Node {
        self.style(|s| s.tint = color)
    }
    pub fn cursor(self, c: Cursor) -> Node {
        self.step(|| Op::Cursor(c))
    }
    /// Animate style changes on this node with `spring`. Needs a `.key(..)` if siblings move.
    pub fn transition(self, spring: Spring) -> Node {
        self.with(|t, i| {
            t.keep_befores(i);
            t.has_transitions = true;
            t.style_mut(i).transition = spring;
        });
        self
    }

    /// Text color, or tint for symbols.
    pub fn color(self, c: Color) -> Node {
        self.step(|| Op::Color([c.r, c.g, c.b, c.a].map(f32::to_bits)))
    }
    /// Font size in points (also the size of symbols).
    #[inline]
    pub fn size(self, pt: impl Points) -> Node {
        self.step(|| Op::Size(pt.points().to_bits()))
    }
    pub fn font(self, f: Font) -> Node {
        self.style(|s| s.font = f)
    }
    /// Font weight 100..900. Continuous on variable fonts.
    #[inline]
    pub fn weight(self, w: impl Points) -> Node {
        self.step(|| Op::Weight(w.points().to_bits()))
    }
    #[inline]
    pub fn bold(self) -> Node {
        self.weight(700)
    }
    pub fn medium(self) -> Node {
        self.weight(500)
    }
    pub fn italic(self) -> Node {
        self.style(|s| s.italic = true)
    }
    /// The system monospaced font.
    #[inline(always)]
    pub fn mono(self) -> Node {
        self.step(|| Op::Mono)
    }
    /// Extra space between characters in points.
    pub fn tracking(self, pt: impl Points) -> Node {
        self.style(|s| s.tracking = pt.points())
    }
    /// Line height as a multiple of the font size.
    pub fn line_height(self, mult: f32) -> Node {
        self.style(|s| s.line_height = mult)
    }
    pub fn text_center(self) -> Node {
        self.step(|| Op::TextAlign(TextAlign::Center))
    }
    pub fn text_end(self) -> Node {
        self.step(|| Op::TextAlign(TextAlign::End))
    }
    /// One line, ending in "…" when it doesn't fit.
    pub fn truncate(self) -> Node {
        self.step(|| Op::Lines(1))
    }
    /// At most `n` lines, the last ending in "…".
    pub fn lines(self, n: u16) -> Node {
        self.step(|| Op::Lines(n))
    }
    /// Synthetic bold: outline glyphs with a stroke `pt` wide (for static fonts on a weight slider).
    pub fn stroke(self, pt: f32) -> Node {
        self.style(|s| s.stroke = pt)
    }
    /// `false` draws glyphs without font smoothing (thinner stems, no colour-dependent dilation), as
    /// AppKit does with `shouldSmoothFonts` off. On by default.
    pub fn font_smoothing(self, on: bool) -> Node {
        self.style(|s| s.font_smoothing = on)
    }
    /// Placeholder text for an empty `input`.
    pub fn placeholder(self, p: &str) -> Node {
        self.with(|t, i| {
            let s = t.push_str(p);
            match t.kind_mut(i) {
                Kind::Input { placeholder, .. } => *placeholder = s,
                _ => panic!("`.placeholder(..)` only applies to `input(..)` and `editor(..)` nodes"),
            }
        });
        self
    }

    /// The background of an `input` or `editor`'s selected text while it has focus; the system
    /// blue without it. A field without focus keeps the system's grey.
    #[track_caller]
    pub fn selection_color(self, c: Color) -> Node {
        self.expect_input("selection_color");
        self.style(|s| s.selection_color = Some(c))
    }
    /// The caret of an `input` or `editor`; the system's accent colour without it.
    #[track_caller]
    pub fn caret_color(self, c: Color) -> Node {
        self.expect_input("caret_color");
        self.style(|s| s.caret_color = Some(c))
    }
    /// How tall the caret of an `input` or `editor` is, in points, centred on the line it sits on;
    /// the line's own height without it (15.5 pt for 13 pt text), where some designs draw a shorter
    /// one. It changes only what is drawn: the text and its line are where they were.
    #[track_caller]
    pub fn caret_height(self, h: f32) -> Node {
        self.expect_input("caret_height");
        self.style(|s| s.caret_height = CaretHeight::new(h))
    }
    /// A Backspace that finds nothing to delete (the caret at the start, nothing selected) goes to
    /// the app's `on_key("backspace")` handlers instead of being taken by the field: a search field
    /// whose mode or token leaves on Backspace. Without it the field takes every Backspace.
    #[track_caller]
    pub fn pass_backspace_at_start(self) -> Node {
        self.expect_input("pass_backspace_at_start");
        self.style(|s| s.flags |= Style::PASS_BACKSPACE_AT_START)
    }
    /// Up and Down pressed with Shift or Option (and nothing else) go to the app's `on_key("shift-up")`, `"alt-up"`, `"shift-alt-up"` and the Down chords instead of being taken by a single-line
    /// input, which extends the selection to the start or end with Shift and moves the caret there with Option: a number field that steps by them. Plain Up and Down already go to the app from a
    /// single-line input. An `editor(..)` keeps the keys for its own line motion.
    #[track_caller]
    pub fn pass_vertical_arrows(self) -> Node {
        self.expect_input("pass_vertical_arrows");
        self.style(|s| s.flags |= Style::PASS_VERTICAL_ARROWS)
    }
    /// Asks `f` before taking an editing command (AppKit's selector name: "insertNewline:", "insertTab:",
    /// "insertBacktab:"). `f` gets the current text and selection; `Some(TextEdit)` replaces `range` with
    /// `replacement` as one undo step and selects `selection`, `None` leaves the command to the field.
    /// Not called during an IME composition. A single-line input turns line breaks in `replacement` into spaces.
    #[track_caller]
    pub fn edit_command(self, f: fn(text: &str, selection: Range<usize>, command: &str) -> Option<TextEdit>) -> Node {
        self.expect_input("edit_command");
        self.with(|t, i| match t.kind_mut(i) {
            Kind::Input { edit, .. } => *edit = Some(f),
            _ => unreachable!("expect_input checked this is an input"),
        });
        self
    }
    /// Draws each line of an `editor(..)` the way `f` says: a hanging indent, wider leading spaces, another character
    /// for a marker (`LineStyle`). Only the drawing changes: the caret, selection, copying and `on_change` keep the
    /// text's own characters. `f` gets a line without its line break and must depend on nothing else: it runs again
    /// only when the text changes. Right-to-left lines, and every line in the browser, draw plain.
    #[track_caller]
    pub fn line_style(self, f: fn(line: &str) -> LineStyle) -> Node {
        let id = line_style_id(f);
        let set = self.with(|t, i| match t.kind_mut(i) {
            Kind::Input { multiline: true, line_style, .. } => {
                *line_style = id;
                true
            }
            _ => false,
        });
        assert!(set, "`.line_style(..)` only applies to `editor(..)` nodes");
        self
    }
    /// Panics unless this is an `input(..)` or `editor(..)`; `what` names the method misused.
    #[track_caller]
    fn expect_input(self, what: &str) {
        let is_input = self.with(|t, i| matches!(t.nodes[i].kind(t), Kind::Input { .. }));
        assert!(is_input, "`.{what}(..)` only applies to `input(..)` and `editor(..)` nodes");
    }

    /// Row height for a `list`, or uniform item height for a `masonry` grid.
    pub fn item_height(self, h: impl Points) -> Node {
        self.with(|t, i| match t.kind_mut(i) {
            Kind::Items { layout: Collection::List { item_height }, .. }
            | Kind::Items { layout: Collection::Masonry { item_height, .. }, .. } => *item_height = h.points(),
            _ => panic!("`.item_height(..)` only applies to `list(..)` and `masonry(..)` nodes"),
        });
        self
    }

    /// Minimum column width for a `masonry`; columns stretch to fill the width.
    pub fn column_width(self, w: impl Points) -> Node {
        self.with(|t, i| match t.kind_mut(i) {
            Kind::Items { layout: Collection::Masonry { column_width, .. }, .. } => *column_width = w.points(),
            _ => panic!("`.column_width(..)` only applies to `masonry(..)` nodes"),
        });
        self
    }

    /// Width / height of item `i` in a `masonry`, for variable-height items.
    pub fn item_aspect<V: 'static>(self, f: impl Fn(&V, usize) -> f32 + 'static) -> Node {
        fn pack<V: 'static, F: Fn(&V, usize) -> f32 + 'static>(fns: &mut Closures, f: F) -> Packed<AspectCall> {
            unsafe fn call<V: 'static, F: Fn(&V, usize) -> f32>(fns: &Closures, at: u32, v: &dyn Any, ratios: &mut Vec<f32>, count: usize) -> bool {
                // SAFETY: `at` is where `pack` pushed this `F` (`Tree::read_aspects`).
                let f = unsafe { fns.get::<F>(at) };
                let v = downcast_ref::<V>(v);
                if ratios.len() != count {
                    ratios.clear();
                    ratios.reserve(count);
                    let dst = &mut ratios.spare_capacity_mut()[..count];
                    for (i, slot) in dst.iter_mut().enumerate() {
                        slot.write(f(v, i));
                    }
                    // SAFETY: all `count` slots in `0..count` were initialized above after `clear()`.
                    unsafe { ratios.set_len(count); }
                    return false;
                }
                let mut same = true;
                for (i, r) in ratios.iter_mut().enumerate() {
                    let new = f(v, i);
                    same &= new.to_bits() == r.to_bits();
                    *r = new;
                }
                same
            }
            Packed { at: fns.push(f), call: call::<V, F> }
        }
        self.with(|t, i| {
            let n = t.aspects.len() as u32;
            let Kind::Items { layout: Collection::Masonry { aspect, .. }, .. } = t.kind_mut(i) else {
                panic!("`.item_aspect(..)` only applies to `masonry(..)` nodes")
            };
            *aspect = n;
            t.aspects.push(pack(&mut t.aspect_fns, f));
        });
        self
    }

    /// Builds item `i` of a `list` or `masonry`. Called only for visible items.
    pub fn item<V: 'static>(self, f: impl Fn(&V, usize) -> Node + 'static) -> Node {
        fn pack<V: 'static, F: Fn(&V, usize) -> Node + 'static>(fns: &mut Closures, f: F) -> Packed<ItemCall> {
            unsafe fn call<V: 'static, F: Fn(&V, usize) -> Node>(fns: &Closures, at: u32, v: &dyn Any, i: usize) -> Node {
                // SAFETY: `at` is where `pack` pushed this `F` (`Tree::build_item`).
                (unsafe { fns.get::<F>(at) })(downcast_ref::<V>(v), i)
            }
            Packed { at: fns.push(f), call: call::<V, F> }
        }
        self.with(|t, i| {
            let n = t.items.len() as u32;
            let Kind::Items { item, .. } = t.kind_mut(i) else {
                panic!("`.item(..)` only applies to `list(..)` and `masonry(..)` nodes")
            };
            *item = n;
            t.items.push(Item { expects: type_of::<V>(), f: pack(&mut t.item_fns, f) });
        });
        self
    }

    fn handler<V: 'static>(
        self,
        kind: HandlerKind,
        chord: &str,
        f: impl Fn(&mut V, &Event, &mut Cx) + 'static,
    ) -> Node {
        fn pack<F: Fn(&mut dyn Any, &Event, &mut Cx) + 'static>(fns: &mut Closures, f: F) -> Packed<HandlerCall> {
            unsafe fn call<F: Fn(&mut dyn Any, &Event, &mut Cx)>(fns: &Closures, at: u32, v: &mut dyn Any, e: &Event, cx: &mut Cx) {
                // SAFETY: `at` is where `pack` pushed this `F` (`Tree::run_handler`).
                (unsafe { fns.get::<F>(at) })(v, e, cx)
            }
            Packed { at: fns.push(f), call: call::<F> }
        }
        self.with(|t, i| {
            let chord = t.push_str(chord);
            let idx = t.handlers.len() as u32;
            let f = move |v: &mut dyn Any, e: &Event, cx: &mut Cx| {
                if TypeId::of::<V>() == TypeId::of::<AnyView>() {
                    return f(downcast_mut::<V>(&mut AnyView), e, cx);
                }
                f(downcast_mut::<V>(v), e, cx)
            };
            #[cfg(not(target_arch = "wasm32"))]
            let f = match (kind, t.nodes[i].kind(t)) {
                #[cfg(all(feature = "preheat", target_os = "macos"))]
                (HandlerKind::Preload, _) => {
                    assert_ne!(t.nodes[i].extra(t).key, 0, "on_preload needs a key: write .key(id).on_preload(..)");
                    t.has_preloads = true;
                    let fns = t.preload_fns.get_or_insert_with(Rc::default);
                    pack(Rc::get_mut(fns).unwrap(), f)
                }
                (HandlerKind::Change, Kind::Native(crate::platform::native::NativeControl::View(view))) => {
                    let f: HandlerFn = Rc::new(f);
                    crate::platform::native::keep_change(view, f.clone());
                    pack(&mut t.handler_fns, move |v: &mut dyn Any, e: &Event, cx: &mut Cx| f(v, e, cx))
                }
                (
                    HandlerKind::Change,
                    Kind::Native(
                        crate::platform::native::Native::Field { .. }
                            | crate::platform::native::Native::SecureField { .. }
                            | crate::platform::native::Native::Search { .. },
                    ),
                ) if t.nodes[i].extra(t).key != 0 => {
                    let f: HandlerFn = Rc::new(f);
                    crate::platform::native::keep_keyed_change(t.nodes[i].extra(t).key, f.clone());
                    pack(&mut t.handler_fns, move |v: &mut dyn Any, e: &Event, cx: &mut Cx| f(v, e, cx))
                }
                _ => pack(&mut t.handler_fns, f),
            };
            #[cfg(target_arch = "wasm32")]
            let f = pack(&mut t.handler_fns, f);
            t.handlers.push(Handler { next: t.nodes[i].extra(t).first_handler, kind, chord, expects: type_of::<V>(), f });
            t.extra_mut(i).first_handler = idx;
        });
        self
    }

    /// Runs as the left button goes down over this node, with `e.pos`, `e.mods` and `e.clicks`. It
    /// stops nothing: every `on_press` under the pointer runs, innermost first, and clicks and
    /// drags still happen. Focus has already moved, so `cx.focus` here sticks.
    pub fn on_press<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::Press, "", f)
    }

    /// Runs on click. `e.clicks` is 2 for a double-click.
    pub fn on_click<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::Click, "", f)
    }

    /// After `.key(id)`, preload reads only (Began with confidence in `e.value`, or Cancelled); never play, buy, delete, mark as read or sign out.
    #[cfg(feature = "preheat")]
    pub fn on_preload<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        #[cfg(target_os = "macos")]
        { self.handler(HandlerKind::Preload, "", f) }
        #[cfg(not(target_os = "macos"))]
        { let _ = f; self }
    }

    /// Runs during a trackpad pinch over this node: `e.value` is this step's magnification
    /// (scale by `1.0 + e.value`), `e.phase` is Began, Changed, Ended. A two-finger double tap
    /// arrives as one event with `e.clicks == 2`.
    pub fn on_pinch<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::Pinch, "", f)
    }

    /// Runs on right-click or control-click, and on a Mac on VoiceOver's "show menu" for anything drawn in
    /// this node. Open a menu with `cx.context_menu(Menu::new("").action(..))`.
    pub fn on_right_click<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::RightClick, "", f)
    }

    /// Runs when an input's text (`e.text`) or a control's value (`e.value`) changes.
    pub fn on_change<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::Change, "", f)
    }

    /// Runs when VoiceOver raises (`e.value` 1.0) or lowers (`e.value` -1.0) a control you draw
    /// yourself, such as a node with `.ax(Role::Slider)`: change the value by one step. macOS only.
    pub fn on_adjust<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::Adjust, "", f)
    }

    /// Runs when an `input` or `editor` is committed, with its text in `e.text`: Enter in an `input`
    /// (`e.key` is "enter", and the key goes no further), or focus leaving either one after its text
    /// was edited (`e.key` is empty). An `editor` takes Enter as a newline, so only focus leaving
    /// commits it. Not run for an `input` that wasn't edited when focus leaves.
    pub fn on_commit<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::Commit, "", f)
    }

    /// Runs when this keyed node gets keyboard focus: a click on an `input` or `editor`,
    /// `cx.focus(key)`, or `cx.default_focus(key)`. It follows the window's focus, not whether the
    /// window is key, and runs after the frame that shows the node if it wasn't there yet.
    pub fn on_focus<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::Focus, "", f)
    }

    /// Runs when this keyed node loses keyboard focus, to another node or none. A focused node
    /// that has left the tree hears nothing.
    pub fn on_blur<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::Blur, "", f)
    }

    /// Runs when `chord` (e.g. "cmd-f", "shift-cmd-o", "escape", "down") is pressed while focus is
    /// inside this node, innermost first; `e.repeat` is true for the auto-repeats of a held key.
    /// Call `cx.propagate()` to let outer handlers see it too.
    #[track_caller]
    pub fn on_key<V: 'static>(self, chord: &str, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        if cfg!(debug_assertions)
            && let Err(e) = crate::input::check_chord(chord)
        {
            panic!("on_key {e}");
        }
        self.handler(HandlerKind::Key, chord, f)
    }

    /// Runs when the key of `chord` comes up while focus is inside this node, innermost first, for a
    /// key that went down in this window: hold a key for a temporary tool and let go to end it.
    /// `chord` is what the key went down with, so letting go of shift first still fires
    /// `on_key_up("shift-a", ..)`. A window that stops being key while a key is down gets that
    /// key-up then, so a tool can't stay on. Call `cx.propagate()` to let outer handlers see it too.
    #[track_caller]
    pub fn on_key_up<V: 'static>(self, chord: &str, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        if cfg!(debug_assertions)
            && let Err(e) = crate::input::check_chord(chord)
        {
            panic!("on_key_up {e}");
        }
        self.handler(HandlerKind::KeyUp, chord, f)
    }

    /// Runs on every key press no `on_key` took, while focus is inside this node, innermost first:
    /// `e.key` is the bare key ("a", "down"), `e.mods` what's held, `e.text` what it types. For
    /// type-to-select. Call `cx.propagate()` to let outer handlers see it too.
    pub fn on_any_key<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::AnyKey, "", f)
    }

    /// Runs when a drag lands on this node, the innermost one with an `on_drop`: `e.mods` is what's
    /// held and `e.paths` the files from outside, empty for an `on_drag` in this window.
    pub fn on_drop<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::Drop, "", f)
    }

    /// Runs while a drag is over this node, from outside or an `on_drag` in this window: `e.phase`
    /// is Began on entering, Changed while over, Ended on leaving, with `e.pos`, `e.mods`, and for
    /// a drag from outside, `e.paths`.
    pub fn on_drag_over<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::DragOver, "", f)
    }

    /// Runs when the pointer enters (`e.value` = 1) or leaves (`e.value` = 0).
    pub fn on_hover<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::Hover, "", f)
    }

    /// Runs each time the pointer moves over this node with no button held, with `e.pos` and
    /// `e.mods`, outermost and innermost alike; for what follows the pointer, like a scrub bar's
    /// preview. A held press reports through `on_drag` instead.
    pub fn on_move<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::Move, "", f)
    }

    /// Runs while the node is dragged: `e.phase` is Began, Changed, Ended; `e.pos` is node-local
    /// even when the pointer leaves the node.
    pub fn on_drag<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::Drag, "", f)
    }

    /// Runs while the middle button drags this node: `e.phase` is Began, Changed, Ended; `e.pos` is node-local even when the pointer leaves the node.
    /// The innermost node under the pointer with one takes the press; a middle press where none is does nothing, and no other handler hears of the button.
    pub fn on_middle_drag<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::MiddleDrag, "", f)
    }

    /// Runs for each scroll wheel or trackpad scroll event over this node, which takes the gesture
    /// (momentum included) from any scroll container beneath it: `e.delta` is AppKit's scrolling
    /// delta, in lines unless `e.precise`, with `e.phase`, `e.momentum` and `e.mods`. A scroll
    /// container inside the node keeps the gestures that begin over it.
    pub fn on_wheel<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::Wheel, "", f)
    }

    /// Runs on a keyed scroll container or list once per frame its offset changed, by a gesture,
    /// momentum, a bounce or `scroll_to`, before that frame renders, so what it changes shows in
    /// the same frame. Read `cx.scroll(key)`. Nothing runs while it's still.
    pub fn on_scroll<V: 'static>(self, f: impl Fn(&mut V, &Event, &mut Cx) + 'static) -> Node {
        self.handler(HandlerKind::Scroll, "", f)
    }
}

/// The identity of a keyed node. Never 0, so 0 can mean "unkeyed".
pub(crate) fn key_hash(key: &str) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    key.hash(&mut h);
    h.finish() | 1
}

/// One line describing a node for `coffee tree`: kind, content, key, notable style, handlers.
pub(crate) fn describe(tree: &Tree, idx: u32) -> String {
    let n = &tree.nodes[idx as usize];
    let mut s = match n.kind(tree) {
        Kind::Box => match (tree.role(idx), n.style.dir) {
            (Role::Button, _) => "button".to_string(),
            (_, Dir::Row) => "row".to_string(),
            (_, Dir::Col) => "col".to_string(),
            (_, Dir::Stack) => "stack".to_string(),
        },
        Kind::Text(t) => format!("text {:?}", tree.str(t)),
        Kind::Image(ImageSrc::Path(p)) => format!("image {}", tree.str(p)),
        Kind::Image(ImageSrc::Symbol(p)) => format!("symbol {}", tree.str(p)),
        Kind::Image(ImageSrc::Bytes(b)) => format!("image ({} bytes)", b.len()),
        Kind::Image(ImageSrc::Pixels(i)) => format!("image {:?}", tree.pixels[i as usize]),
        Kind::Input { value, multiline, .. } => {
            format!("{} {:?}", if multiline { "editor" } else { "input" }, tree.str(value))
        }
        Kind::Items { count, layout: Collection::List { .. }, .. } => format!("list {count} items"),
        Kind::Items { count, layout: Collection::Masonry { .. }, .. } => format!("masonry {count} items"),
        Kind::View { .. } => "view".to_string(),
        Kind::Canvas(_) => "canvas".to_string(),
        #[cfg(not(target_arch = "wasm32"))]
        Kind::Native(crate::platform::native::Native::SecureField { .. }) => "native SecureField".to_string(),
        #[cfg(not(target_arch = "wasm32"))]
        Kind::Native(c) => format!("native {:?}", c.read(tree)),
        #[cfg(target_arch = "wasm32")]
        Kind::Native(c) => match c {},
    };
    if n.extra(tree).key != 0 && let Some(&(_, key)) = tree.key_strs.iter().rev().find(|(i, _)| *i == idx) {
        s += &format!("#{}", tree.str(key));
    }
    let color = |c: Color| {
        let hex = |v: f32| (v * 255.0).round() as u8;
        let alpha = if c.a.abs() < 1.0 { format!("{:02x}", hex(c.a.abs())) } else { String::new() };
        let adds = if c.a < 0.0 { " plus_lighter" } else { "" };
        format!("#{:02x}{:02x}{:02x}{alpha}{adds}", hex(c.r), hex(c.g), hex(c.b))
    };
    if n.style.bg.paints() {
        s += &format!(" bg {}", color(n.style.bg));
    }
    for (name, c) in [("selection", n.style.selection_color), ("caret", n.style.caret_color)] {
        if let Some(c) = c {
            s += &format!(" {name} {}", color(c));
        }
    }
    if let Some(h) = n.style.caret_height.get() {
        s += &format!(" caret_height {h}");
    }
    if n.style.flags & Style::PASS_BACKSPACE_AT_START != 0 {
        s += " pass_backspace_at_start";
    }
    if n.style.flags & Style::PASS_VERTICAL_ARROWS != 0 {
        s += " pass_vertical_arrows";
    }
    if matches!(n.kind(tree), Kind::Input { edit: Some(_), .. }) {
        s += " edit_command";
    }
    if matches!(n.kind(tree), Kind::Input { line_style: 1.., .. }) {
        s += " line_style";
    }
    if !n.style.font_smoothing {
        s += " no_font_smoothing";
    }
    if n.style.position == Position::Absolute {
        s += " absolute";
    }
    if n.style.backdrop_blur > 0.0 {
        s += &format!(" backdrop_blur {}", n.style.backdrop_blur);
    }
    if n.style.content_blur > 0.0 {
        s += &format!(" content_blur {}", n.style.content_blur);
    }
    if n.style.scale != 1.0 {
        s += &format!(" scale {}", n.style.scale);
        if n.style.scale_anchor != Anchor::Center {
            s += &format!(" from {:?}", n.style.scale_anchor);
        }
    }
    if n.style.tilt_x != 0.0 {
        s += &format!(" tilt_x {}", n.style.tilt_x);
    }
    if n.style.rotate != 0.0 {
        s += &format!(" rotate {}", n.style.rotate);
    }
    if n.style.motion.turn() > 0.0 {
        s += &format!(" spin {}", n.style.motion.turn());
    }
    if let Some((seconds, low)) = n.style.motion.breath() {
        s += &format!(" breathe {seconds} {low}");
    }
    if n.style.offset != [0.0; 2] {
        s += &format!(" offset {} {}", n.style.offset[0], n.style.offset[1]);
    }
    if n.style.fade.iter().any(|&f| f > 0.0) {
        let [t, r, b, l] = n.style.fade;
        s += &format!(" fade {t} {r} {b} {l}");
        if n.style.fade_strength != [1.0; 4] {
            let [t, r, b, l] = n.style.fade_strength;
            s += &format!(" strength {t} {r} {b} {l}");
        }
    }
    if n.titlebar_drag() {
        s += " titlebar_drag";
    }
    match n.hit() {
        Hit::Target => {}
        Hit::Pass => s += " passthrough",
        Hit::Opaque => s += " opaque",
    }
    #[cfg(not(target_arch = "wasm32"))]
    if n.below() {
        s += " below";
    }
    if n.above() {
        s += " above";
    }
    let ax = tree.ax(n);
    if ax.label.len > 0 {
        s += &format!(" label {:?}", tree.str(ax.label));
    }
    if ax.tooltip.len > 0 {
        s += &format!(" tooltip {:?}", tree.str(ax.tooltip));
    }
    let mut h = n.extra(tree).first_handler;
    let mut names = Vec::new();
    while h != NONE {
        let handler = &tree.handlers[h as usize];
        names.push(match handler.kind {
            HandlerKind::Key => format!("key {}", tree.str(handler.chord)),
            HandlerKind::KeyUp => format!("keyup {}", tree.str(handler.chord)),
            k => format!("{k:?}").to_lowercase(),
        });
        h = handler.next;
    }
    if !names.is_empty() {
        names.reverse();
        s += &format!("  [{}]", names.join(", "));
    }
    s
}

fn downcast_mut<V: 'static>(v: &mut dyn Any) -> &mut V {
    v.downcast_mut::<V>().expect("handler called with the wrong view type")
}

fn downcast_ref<V: 'static>(v: &dyn Any) -> &V {
    v.downcast_ref::<V>().expect("item builder called with the wrong view type")
}

/// `check_view_type` for a handler, which `AnyView` lets run under any view.
pub(crate) fn check_handler_type(expects: (TypeId, &'static str), actual: (TypeId, &'static str)) {
    if expects.0 != TypeId::of::<AnyView>() {
        check_view_type(expects, actual, "a handler");
    }
}

/// Panics with the fix when a closure written for one view type is run with another.
pub(crate) fn check_view_type(expects: (TypeId, &'static str), actual: (TypeId, &'static str), what: &str) {
    if expects.0 != actual.0 {
        let (want, got) = (short_type(expects.1), short_type(actual.1));
        panic!(
            "{what} on this node expects `{want}`, but `{got}` rendered it\n  \
             help: change the closure's first parameter to `this: &mut {got}` (or `&{got}` for item builders), \
             or move the node into {want}'s render"
        );
    }
}

/// `app::ui::Sidebar<my::Thing>` → `Sidebar<Thing>`: type names as the user wrote them.
pub(crate) fn short_type(name: &str) -> String {
    let mut out = String::new();
    let mut segment = String::new();
    for c in name.chars() {
        if c.is_alphanumeric() || c == '_' || c == ':' {
            segment.push(c);
        } else {
            out += segment.rsplit("::").next().unwrap_or("");
            segment.clear();
            out.push(c);
        }
    }
    out += segment.rsplit("::").next().unwrap_or("");
    out
}
