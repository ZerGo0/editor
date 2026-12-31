//! Native AppKit and UIKit views hosted in a Coffee window, placed where layout put their nodes.
//!
//! Each view sits in its own clip container, sized to the part of the node its clips let show plus
//! `BLEED` around it, so a control half scrolled out is cut exactly where Coffee cuts its own drawing
//! and can't be hit outside that part, while a focus ring or shadow the system draws past the view's
//! bounds still shows wherever Coffee's clips would let it. While no clip cuts the view at all, the
//! container doesn't clip, so a shadow wider than `BLEED` shows whole. Containers live in one view
//! over the Metal view, or for `.below()` nodes one beneath it. Everything written to the system's
//! controls is compared with the last write, never read back (`NSSlider` rounds its frame origin),
//! so an unchanged frame touches nothing.
//!
//! `macos` below is the AppKit side and `native_ios.rs` the UIKit one. They share `Native<S>`, the
//! values in it, the `Placement` paint hands them, and the change registry here, so a node means the
//! same thing on both.

use crate::geom::Rect;
use crate::node::HandlerFn;
use crate::sys::objc::{Id, Strong, NIL, send};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;

/// What a button is: a checkbox, a radio button, a push button or the window's default push button (Return presses it, and the system draws it in the accent colour).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Checkbox,
    Radio,
    Push,
    Default,
}

/// Which control, and its current value, with its text as `S`: `Str`s of the tree's buffer in a node, `String`s where the host holds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Native<S> {
    Switch { on: bool, small: bool, enabled: bool, row: bool },
    Slider { value: f32, min: f32, max: f32, step: f32, enabled: bool },
    Button { kind: ButtonKind, title: S, on: bool, enabled: bool },
    /// The rows, one to a line: a title, `SYMBOL` around the symbol name before a symbol row's title, `HEADER` before the title of a disabled section header, or `SEPARATOR`. `selected` counts the titled rows only.
    Popup { items: S, selected: usize, enabled: bool, row: bool },
    /// An editable text field; `stepping` lets ↑ and ↓ ask the app for a step.
    Field { text: S, stepping: bool, enabled: bool, row: bool },
    /// The segments, one to a line, `selected` chosen.
    Segmented { items: S, selected: usize },
    /// A spinning progress indicator, spinning while it is painted.
    Spinner,
    /// A search field showing `text`; `large` is the large control size, as at the top of a sidebar; every keystroke in it is a change, not only the commit.
    Search { text: S, large: bool },
    /// A translucent system material behind Coffee's drawing, its corners rounded by `radius`, or the sidebar material edge to edge when `sidebar`.
    Glass { radius: f32, sidebar: bool },
    /// A view the app made; Coffee only places it.
    View(usize),
    /// A determinate progress bar, `value` from 0 to 1.
    Progress { value: f32 },
    /// A numeric stepper holding `value` between `min` and `max`, stepping by `step`.
    Stepper { value: f32, min: f32, max: f32, step: f32 },
    /// A password field: what's typed shows as dots, and assistive tech never reads it out.
    SecureField { text: S },
    /// A calendar date picker showing `date`, a `"YYYY-MM-DD"` day.
    DatePicker { date: S },
    /// A system colour well showing `color`.
    ColorWell { color: crate::style::Color },
    /// A tab bar: one tab a line, its title and SF Symbol apart by `TAB_SYMBOL`, `selected` on.
    TabBar { items: S, selected: usize },
}

/// What holds a tab's title and its SF Symbol apart in a `Native::TabBar`'s items: one tab a line,
/// `"Feed\thouse.fill"`, or the title alone for a tab with no symbol.
pub(crate) const TAB_SYMBOL: char = '\t';

/// The title and symbol of one line of a tab bar's items; the symbol empty when the tab has none.
pub(crate) fn tab_row(line: &str) -> (&str, &str) {
    line.split_once(TAB_SYMBOL).unwrap_or((line, ""))
}

/// Before the title of a pop-up row that is a disabled section header, and the whole line of a separator.
pub(crate) const HEADER: char = '\u{1}';
pub(crate) const SEPARATOR: char = '\u{2}';
/// Around a pop-up row's system symbol name before its title: `{SYMBOL}{symbol}{SYMBOL}{title}`.
pub(crate) const SYMBOL: char = '\u{3}';

/// The title and symbol of one line of a pop-up's items: the symbol is empty for a row with none,
/// and the title carries neither the header marker nor the symbol marker and name.
pub(crate) fn popup_row(line: &str) -> (&str, &str) {
    if let Some(rest) = line.strip_prefix(SYMBOL) {
        return match rest.split_once(SYMBOL) {
            Some((symbol, title)) => (title, symbol),
            None => (rest, ""),
        };
    }
    (line.strip_prefix(HEADER).unwrap_or(line), "")
}

pub(crate) type NativeControl = Native<crate::node::Str>;
pub(crate) type Control = Native<String>;

/// A control's text as a range into the frame's text arena: what paint hands the host, which copies
/// it into a `String` only for a control it makes or one whose text really changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Span {
    start: u32,
    len: u32,
}

impl Span {
    /// `text` appended to the frame's arena, which is kept from frame to frame: no allocation once
    /// it has room.
    fn intern(text: &str, texts: &mut String) -> Span {
        let start = texts.len() as u32;
        texts.push_str(text);
        Span { start, len: text.len() as u32 }
    }

    fn get(self, texts: &str) -> &str {
        &texts[self.start as usize..(self.start + self.len) as usize]
    }
}

impl NativeControl {
    /// The same control with its text owned: for a description, not for a frame.
    pub(crate) fn read(self, tree: &crate::node::Tree) -> Control {
        self.borrow(tree).into()
    }

    /// The same control with its text borrowed from the tree it's in: what the host compares and
    /// writes against, with no `String` made.
    pub(crate) fn borrow(self, tree: &crate::node::Tree) -> Native<&str> {
        match self {
            Native::Switch { on, small, enabled, row } => Native::Switch { on, small, enabled, row },
            Native::Slider { value, min, max, step, enabled } => Native::Slider { value, min, max, step, enabled },
            Native::Button { kind, title, on, enabled } => Native::Button { kind, title: tree.str(title), on, enabled },
            Native::Popup { items, selected, enabled, row } => Native::Popup { items: tree.str(items), selected, enabled, row },
            Native::Field { text, stepping, enabled, row } => Native::Field { text: tree.str(text), stepping, enabled, row },
            Native::Segmented { items, selected } => Native::Segmented { items: tree.str(items), selected },
            Native::Spinner => Native::Spinner,
            Native::Search { text, large } => Native::Search { text: tree.str(text), large },
            Native::Glass { radius, sidebar } => Native::Glass { radius, sidebar },
            Native::View(v) => Native::View(v),
            Native::Progress { value } => Native::Progress { value },
            Native::Stepper { value, min, max, step } => Native::Stepper { value, min, max, step },
            Native::SecureField { text } => Native::SecureField { text: tree.str(text) },
            Native::DatePicker { date } => Native::DatePicker { date: tree.str(date) },
            Native::ColorWell { color } => Native::ColorWell { color },
            Native::TabBar { items, selected } => Native::TabBar { items: tree.str(items), selected },
        }
    }

    /// The same control with its text copied into this frame's arena, so a `Placement` carries it
    /// without a `String`.
    pub(crate) fn intern(self, tree: &crate::node::Tree, texts: &mut String) -> Native<Span> {
        match self {
            Native::Switch { on, small, enabled, row } => Native::Switch { on, small, enabled, row },
            Native::Slider { value, min, max, step, enabled } => Native::Slider { value, min, max, step, enabled },
            Native::Button { kind, title, on, enabled } => Native::Button { kind, title: Span::intern(tree.str(title), texts), on, enabled },
            Native::Popup { items, selected, enabled, row } => Native::Popup { items: Span::intern(tree.str(items), texts), selected, enabled, row },
            Native::Field { text, stepping, enabled, row } => Native::Field { text: Span::intern(tree.str(text), texts), stepping, enabled, row },
            Native::Segmented { items, selected } => Native::Segmented { items: Span::intern(tree.str(items), texts), selected },
            Native::Spinner => Native::Spinner,
            Native::Search { text, large } => Native::Search { text: Span::intern(tree.str(text), texts), large },
            Native::Glass { radius, sidebar } => Native::Glass { radius, sidebar },
            Native::View(v) => Native::View(v),
            Native::Progress { value } => Native::Progress { value },
            Native::Stepper { value, min, max, step } => Native::Stepper { value, min, max, step },
            Native::SecureField { text } => Native::SecureField { text: Span::intern(tree.str(text), texts) },
            Native::DatePicker { date } => Native::DatePicker { date: Span::intern(tree.str(date), texts) },
            Native::ColorWell { color } => Native::ColorWell { color },
            Native::TabBar { items, selected } => Native::TabBar { items: Span::intern(tree.str(items), texts), selected },
        }
    }
}

impl Native<Span> {
    /// The control a `Placement` carries, its text read out of the arena it was interned in.
    pub(crate) fn resolve<'a>(&self, texts: &'a str) -> Native<&'a str> {
        match *self {
            Native::Switch { on, small, enabled, row } => Native::Switch { on, small, enabled, row },
            Native::Slider { value, min, max, step, enabled } => Native::Slider { value, min, max, step, enabled },
            Native::Button { kind, title, on, enabled } => Native::Button { kind, title: title.get(texts), on, enabled },
            Native::Popup { items, selected, enabled, row } => Native::Popup { items: items.get(texts), selected, enabled, row },
            Native::Field { text, stepping, enabled, row } => Native::Field { text: text.get(texts), stepping, enabled, row },
            Native::Segmented { items, selected } => Native::Segmented { items: items.get(texts), selected },
            Native::Spinner => Native::Spinner,
            Native::Search { text, large } => Native::Search { text: text.get(texts), large },
            Native::Glass { radius, sidebar } => Native::Glass { radius, sidebar },
            Native::View(v) => Native::View(v),
            Native::Progress { value } => Native::Progress { value },
            Native::Stepper { value, min, max, step } => Native::Stepper { value, min, max, step },
            Native::SecureField { text } => Native::SecureField { text: text.get(texts) },
            Native::DatePicker { date } => Native::DatePicker { date: date.get(texts) },
            Native::ColorWell { color } => Native::ColorWell { color },
            Native::TabBar { items, selected } => Native::TabBar { items: items.get(texts), selected },
        }
    }
}

impl From<Native<&str>> for Control {
    fn from(spec: Native<&str>) -> Control {
        match spec {
            Native::Switch { on, small, enabled, row } => Native::Switch { on, small, enabled, row },
            Native::Slider { value, min, max, step, enabled } => Native::Slider { value, min, max, step, enabled },
            Native::Button { kind, title, on, enabled } => Native::Button { kind, title: title.to_string(), on, enabled },
            Native::Popup { items, selected, enabled, row } => Native::Popup { items: items.to_string(), selected, enabled, row },
            Native::Field { text, stepping, enabled, row } => Native::Field { text: text.to_string(), stepping, enabled, row },
            Native::Segmented { items, selected } => Native::Segmented { items: items.to_string(), selected },
            Native::Spinner => Native::Spinner,
            Native::Search { text, large } => Native::Search { text: text.to_string(), large },
            Native::Glass { radius, sidebar } => Native::Glass { radius, sidebar },
            Native::View(v) => Native::View(v),
            Native::Progress { value } => Native::Progress { value },
            Native::Stepper { value, min, max, step } => Native::Stepper { value, min, max, step },
            Native::SecureField { text } => Native::SecureField { text: text.to_string() },
            Native::DatePicker { date } => Native::DatePicker { date: date.to_string() },
            Native::ColorWell { color } => Native::ColorWell { color },
            Native::TabBar { items, selected } => Native::TabBar { items: items.to_string(), selected },
        }
    }
}

/// Whether two controls say the same thing: the same control, the same text, the same value. The
/// host keeps the last one it wrote as `String`s and compares this frame's borrowed one with it, so
/// a frame that changes nothing reads no allocation.
impl PartialEq<Native<&str>> for Control {
    fn eq(&self, spec: &Native<&str>) -> bool {
        match (self, spec) {
            (Native::Switch { on: a, small: a2, enabled: e, row: r }, Native::Switch { on: b, small: b2, enabled: e2, row: r2 }) => a == b && a2 == b2 && e == e2 && r == r2,
            (Native::Slider { value: v, min: n, max: x, step: s, enabled: e }, Native::Slider { value: v2, min: n2, max: x2, step: s2, enabled: e2 }) => v == v2 && n == n2 && x == x2 && s == s2 && e == e2,
            (Native::Button { kind: a, title: t, on: o, enabled: e }, Native::Button { kind: b, title: t2, on: o2, enabled: e2 }) => a == b && t == t2 && o == o2 && e == e2,
            (Native::Popup { items: a, selected: s, enabled: e, row: r }, Native::Popup { items: b, selected: s2, enabled: e2, row: r2 }) => a == b && s == s2 && e == e2 && r == r2,
            (Native::Field { text: a, stepping: s, enabled: e, row: r }, Native::Field { text: b, stepping: s2, enabled: e2, row: r2 }) => a == b && s == s2 && e == e2 && r == r2,
            (Native::Segmented { items: a, selected: s }, Native::Segmented { items: b, selected: s2 }) => a == b && s == s2,
            (Native::Spinner, Native::Spinner) => true,
            (Native::Search { text: a, large: a2 }, Native::Search { text: b, large: b2 }) => a == b && a2 == b2,
            (Native::Glass { radius: a, sidebar: a2 }, Native::Glass { radius: b, sidebar: b2 }) => a == b && a2 == b2,
            (Native::View(a), Native::View(b)) => a == b,
            (Native::Progress { value: a }, Native::Progress { value: b }) => a == b,
            (Native::Stepper { value: v, min: n, max: x, step: s }, Native::Stepper { value: v2, min: n2, max: x2, step: s2 }) => v == v2 && n == n2 && x == x2 && s == s2,
            (Native::SecureField { text: a }, Native::SecureField { text: b }) => a == b,
            (Native::DatePicker { date: a }, Native::DatePicker { date: b }) => a == b,
            (Native::ColorWell { color: a }, Native::ColorWell { color: b }) => a == b,
            (Native::TabBar { items: a, selected: s }, Native::TabBar { items: b, selected: s2 }) => a == b && s == s2,
            _ => false,
        }
    }
}

/// Which control this is, as a number: two spellings of the same control (the tree's, a borrowed
/// one, the host's own) answer the same, so a host can tell whether a view still serves a node.
pub(crate) fn kind_of<S>(n: &Native<S>) -> u8 {
    match n {
        Native::Switch { .. } => 0,
        Native::Slider { .. } => 1,
        Native::Button { .. } => 2,
        Native::Popup { .. } => 3,
        Native::Field { .. } => 4,
        Native::Segmented { .. } => 5,
        Native::Spinner => 6,
        Native::Search { large: false, .. } => 7,
        Native::Glass { sidebar: false, .. } => 8,
        Native::Search { large: true, .. } => 17,
        Native::Glass { sidebar: true, .. } => 16,
        Native::View(_) => 9,
        Native::Progress { .. } => 10,
        Native::Stepper { .. } => 11,
        Native::SecureField { .. } => 12,
        Native::DatePicker { .. } => 13,
        Native::ColorWell { .. } => 14,
        Native::TabBar { .. } => 15,
    }
}

/// A key for a control's wanted size: its kind, a button's kind, whether it is in a row, and a hash
/// of the text and choice it's measured with. Building it never makes a `String`, so layout asks
/// the system for a size once per look and reads no allocation after that. A collision costs a
/// measurement, never a wrong size: the cache keeps the control it measured and compares.
pub(crate) fn size_key(spec: &Native<&str>) -> (u8, u8, u64) {
    fn text(h: &mut u64, s: &str) {
        for b in s.as_bytes() {
            *h ^= *b as u64;
            *h = h.wrapping_mul(0x100_0000_01b3);
        }
        *h ^= 0xff;
        *h = h.wrapping_mul(0x100_0000_01b3);
    }
    let (sub, selected, stepping) = match *spec {
        Native::Switch { small, .. } => (small as u8, 0, false),
        Native::Button { kind, .. } => (kind as u8, 0, false),
        Native::Popup { selected, .. } | Native::Segmented { selected, .. } => (0, selected, false),
        Native::Field { stepping, .. } => (0, 0, stepping),
        Native::TabBar { .. } => (0, 0, false),
        _ => (0, 0, false),
    };
    let disc = kind_of(spec);
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    if let Native::Button { title, .. }
    | Native::Popup { items: title, .. }
    | Native::Field { text: title, .. }
    | Native::Segmented { items: title, .. }
    | Native::Search { text: title, .. }
    | Native::SecureField { text: title }
    | Native::DatePicker { date: title }
    | Native::TabBar { items: title, .. } = *spec
    {
        text(&mut h, title);
    }
    if let Native::Stepper { min, max, step, .. } = *spec {
        for n in [min, max, step] {
            h ^= n.to_bits() as u64;
            h = h.wrapping_mul(0x100_0000_01b3);
        }
    }
    let row = matches!(spec, Native::Switch { row: true, .. } | Native::Popup { row: true, .. } | Native::Field { row: true, .. });
    h ^= (selected as u64) << 1 | stepping as u64 | (row as u64) << 2;
    (disc, sub, h)
}

/// Where paint found a native node.
#[derive(Clone)]
pub(crate) struct Placement {
    /// The node's id, which `send` finds its handlers by.
    pub id: u64,
    /// The control, its text a span in the frame's arena: no `String` per node per frame.
    pub control: Native<Span>,
    pub rect: Rect,
    pub clip: Rect,
    pub opacity: f32,
    pub below: bool,
}

/// A rect of Coffee's own drawing painted over the hosted view of node `node`: a bar an app floats
/// over its content, say, which the system's views are stacked over but which is the app's to answer
/// for. A touch there is Coffee's, not the view's. UIKit hands a touch to the deepest view under it,
/// so the refusal is iOS's to make; AppKit's window server asks each view's own `hitTest:`.
#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) struct Overlay {
    pub node: u64,
    pub rect: Rect,
}

/// An `on_change` a hosted view's node last had, with the view that rendered it.
#[derive(Clone)]
pub(crate) struct KeptChange {
    /// That view's slot and generation.
    pub owner: (u32, u32),
    pub f: HandlerFn,
}

/// What's being built: the window's host, and the view whose nodes these are.
struct Building {
    host: NativeHost,
    owner: (u32, u32),
}

/// Direct views live under `(0, view)`; keyed fields under `(host, key)` until
/// retirement. Both hosts use the non-null address of their window's `Rc` for
/// `host`, so these namespaces cannot overlap. Keep one table and one TLS key.
#[derive(Default)]
struct Changes(HashMap<(usize, u64), Vec<KeptChange>>);

impl Changes {
    fn get(&self, view: &usize) -> Option<&Vec<KeptChange>> {
        self.0.get(&(0, *view as u64))
    }
}

thread_local! {
    static BUILDING: RefCell<Option<Building>> = const { RefCell::new(None) };
    static ON_REMOVED: Cell<Option<fn(*mut c_void)>> = const { Cell::new(None) };
    /// Each hosted view's `on_change`s as of its node's last build. The system can fire a control's
    /// action while Coffee holds the Cx, and a field leaving the window does so after the render that
    /// dropped its node, so a send takes these along: the handler still runs if the node is gone by
    /// the time the Cx is free.
    static CHANGES: RefCell<Changes> = RefCell::default();
}

/// Runs `f` with `host` as the one `keyed` and `on_placed` mean, building nodes `owner` (a view's
/// slot and generation) rendered.
pub(crate) fn building<R>(host: NativeHost, owner: (u32, u32), f: impl FnOnce() -> R) -> R {
    let prev = BUILDING.with(|b| b.replace(Some(Building { host, owner })));
    let r = f();
    BUILDING.with(|b| *b.borrow_mut() = prev);
    r
}

/// A new node shows `view`: what its last one had for `on_change` no longer counts.
pub(crate) fn clear_change(view: usize) {
    take_changes(0, view as u64);
}

/// The node being built for `view` has this `on_change`.
pub(crate) fn keep_change(view: usize, f: HandlerFn) {
    let Some(owner) = BUILDING.with(|b| b.borrow().as_ref().map(|b| b.owner)) else { return };
    keep(0, view as u64, KeptChange { owner, f });
}

/// A new keyed built-in field node is being built: what its last render kept for `on_change` no longer counts.
pub(crate) fn clear_keyed_change(key: u64) {
    let Some(host_id) = BUILDING.with(|b| b.borrow().as_ref().map(|b| b.host.id())) else { return };
    take_changes(host_id, key);
}

/// The keyed built-in field node being built has this `on_change`.
pub(crate) fn keep_keyed_change(key: u64, f: HandlerFn) {
    let Some((host_id, owner)) = BUILDING.with(|b| b.borrow().as_ref().map(|b| (b.host.id(), b.owner))) else { return };
    keep(host_id, key, KeptChange { owner, f });
}

fn keep(host_id: usize, key: u64, change: KeptChange) {
    CHANGES.with_borrow_mut(|changes| changes.0.entry((host_id, key)).or_default().push(change));
}

fn take_changes(host_id: usize, key: u64) -> Option<Vec<KeptChange>> {
    CHANGES.with_borrow_mut(|changes| changes.0.remove(&(host_id, key)))
}

/// Moves any kept `on_change` for a retiring keyed field into `CHANGES` under `view` so a flush
/// triggered as `view` leaves the window still delivers to the app.
pub(crate) fn promote_keyed_change(host_id: usize, key: u64, view: usize) {
    if key == 0 {
        return;
    }
    let Some(kept) = take_changes(host_id, key) else { return };
    CHANGES.with_borrow_mut(|changes| {
        changes.0.entry((0, view as u64)).or_insert(kept);
    });
}

fn building_host(what: &str) -> NativeHost {
    BUILDING
        .with(|b| b.borrow().as_ref().map(|b| b.host.clone()))
        .unwrap_or_else(|| panic!("native::{what} only works while a view renders or a list builds an item\n  help: call it from `render` or `.item(..)`"))
}

/// Runs `f` for each view of yours Coffee removes, just after it leaves the window and before Coffee
/// lets go of it, to drop what you keep per view. There's one slot, so a later call replaces it.
pub fn on_removed(f: fn(*mut c_void)) {
    ON_REMOVED.with(|r| r.set(Some(f)));
}

/// How far past its view a container reaches: room for what AppKit draws outside a view's bounds,
/// a focus ring (about 4 points) or a glass view's shadow.
const BLEED: f32 = 16.0;

/// The container for a view at `rect` under `clip`, in Metal view points: the view and `BLEED`
/// around it, cut by the clip; none when the clip leaves nothing of the view itself to show.
fn container(rect: Rect, clip: Rect) -> Option<Rect> {
    if rect.intersect(&clip).is_empty() {
        return None;
    }
    let bled = Rect::new(rect.x - BLEED, rect.y - BLEED, rect.w + 2.0 * BLEED, rect.h + 2.0 * BLEED);
    Some(bled.intersect(&clip))
}

/// Whether `clip` cuts any of a view at `rect`. A view nothing cuts sits in a container that
/// doesn't clip, so whatever AppKit draws around it shows in full, as it would in a plain window.
fn cut(rect: Rect, clip: Rect) -> bool {
    rect.intersect(&clip) != rect
}

/// The line of `items` (one row a line, `HEADER` and `SEPARATOR` lines included) that titled row
/// `selected` is on: a pop-up's title is the row it shows, which counts only the titled ones (`Row`
/// and `SymbolRow`).
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn titled_row(items: &str, selected: usize) -> usize {
    let mut row = 0;
    for (i, line) in items.lines().enumerate() {
        if line.starts_with(SEPARATOR) || line.starts_with(HEADER) {
            continue;
        }
        if row == selected {
            return i;
        }
        row += 1;
    }
    usize::MAX
}

/// The edges of `r` on device pixels, x0, y0, x1, y1 in points: a fractional origin blurs a hosted
/// control's strokes. A scale that is zero, negative or not a number snaps nothing, rather than
/// dividing every edge by it.
fn edges(r: Rect, scale: f64) -> [f64; 4] {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let snap = |v: f32| ((v as f64 * scale).abs() - 0.5).ceil().copysign(v as f64) / scale;
    [snap(r.x), snap(r.y), snap(r.x + r.w), snap(r.y + r.h)]
}

/// Whether the clip and view frames a placement makes are ones Core Animation can take. A `NaN` or an
/// infinity in a `setFrame:` is a `CALayerInvalidGeometry` exception, and an exception nothing catches
/// ends the process: a layout that went non-finite hides the control instead, exactly as one scrolled
/// out of view is hidden.
fn frames_are_finite(clip: [f64; 4], view: [f64; 4]) -> bool {
    clip.iter().chain(view.iter()).all(|edge| edge.is_finite())
}

/// A slider's value and ends as the system takes them: finite, the smaller end first, and the value
/// between them. UIKit lays a slider's thumb out from these, so a `NaN` end is a `CALayerInvalidGeometry`
/// abort rather than a wrong-looking control.
pub(crate) fn slider_range(value: f32, min: f32, max: f32) -> (f32, f32, f32) {
    let low = if min.is_finite() { min } else { 0.0 };
    let high = if max.is_finite() { max } else { low };
    let (low, high) = if high < low { (high, low) } else { (low, high) };
    let value = if value.is_finite() { value.clamp(low, high) } else { low };
    (value, low, high)
}

/// A day a date picker shows: the year, month and day of `"YYYY-MM-DD"`, in UTC on the Gregorian
/// calendar, so a picker reads the same day wherever the app runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Date {
    pub(crate) year: i64,
    pub(crate) month: i64,
    pub(crate) day: i64,
}

impl Date {
    /// 1 January 2026, which a picker shows for text that names no day.
    pub(crate) const FALLBACK: Date = Date { year: 2026, month: 1, day: 1 };

    /// The day `"YYYY-MM-DD"` names, or `None` for text that names none.
    pub(crate) fn parse(text: &str) -> Option<Date> {
        let mut parts = text.trim().split('-');
        let mut number = || -> Option<i64> {
            let part = parts.next()?;
            if part.is_empty() || part.len() > 4 || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            part.parse::<i64>().ok()
        };
        let date = Date { year: number()?, month: number()?, day: number()? };
        (parts.next().is_none() && date.real()).then_some(date)
    }

    /// The day as `"YYYY-MM-DD"`.
    pub(crate) fn text(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// Whether the day is on the calendar: 29 February 2027 is not.
    fn real(self) -> bool {
        let leap = self.year % 4 == 0 && (self.year % 100 != 0 || self.year % 400 == 0);
        let days = match self.month {
            2 if leap => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            _ => return false,
        };
        self.year >= 1 && self.year <= 9999 && self.day >= 1 && self.day <= days
    }
}

/// The `"YYYY-MM-DD"` day `date` (an NSDate) names, in UTC on the Gregorian calendar.
pub(crate) fn date_of(date: Id) -> Date {
    // SAFETY: Foundation class methods and messages with the documented types, on the main thread.
    unsafe {
        if date == NIL {
            return Date::FALLBACK;
        }
        let calendar = utc_calendar();
        let parts: Id = send(calendar.id(), sel!("components:fromDate:"), (YEAR_MONTH_DAY, date));
        if parts == NIL {
            return Date::FALLBACK;
        }
        Date {
            year: send::<_, isize>(parts, sel!("year"), ()) as i64,
            month: send::<_, isize>(parts, sel!("month"), ()) as i64,
            day: send::<_, isize>(parts, sel!("day"), ()) as i64,
        }
    }
}

/// The NSDate `date` names, at noon UTC: noon keeps it on the same day in every zone's reading of it.
pub(crate) fn date_from(date: Date) -> Id {
    // SAFETY: Foundation class methods and messages with the documented types, on the main thread;
    // the date and components come back autoreleased or held until the end of this call.
    unsafe {
        let calendar = utc_calendar();
        let parts = Strong::own(class!("NSDateComponents").alloc_init());
        let _: () = send(parts.id(), sel!("setYear:"), (date.year as isize,));
        let _: () = send(parts.id(), sel!("setMonth:"), (date.month as isize,));
        let _: () = send(parts.id(), sel!("setDay:"), (date.day as isize,));
        let _: () = send(parts.id(), sel!("setHour:"), (12isize,));
        send(calendar.id(), sel!("dateFromComponents:"), (parts.id(),))
    }
}

/// `NSCalendarUnitYear | NSCalendarUnitMonth | NSCalendarUnitDay`.
const YEAR_MONTH_DAY: usize = 4 | 8 | 16;

/// The UTC Gregorian calendar both pickers keep their dates in, so a day never shifts by the app's
/// own time zone. Made for the call and released with it.
pub(crate) fn utc_calendar() -> Strong {
    // SAFETY: Foundation class methods and messages with the documented types, on the main thread.
    unsafe {
        let calendar: Id = class!("NSCalendar").send(sel!("calendarWithIdentifier:"), (crate::sys::nsstring("gregorian"),));
        let zone: Id = send(class!("NSTimeZone").0, sel!("timeZoneWithAbbreviation:"), (crate::sys::nsstring("UTC"),));
        let _: () = send(calendar, sel!("setTimeZone:"), (zone,));
        Strong::retain(calendar)
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use crate::app::Cx;
    use crate::event::Phase;
    use crate::sys::objc::{send, send_super, Class, ClassBuilder, Id, Sel, Strong, NIL};
    use crate::sys::{nsstring, string_from, CGPoint, CGRect, CGSize};
    use std::cell::Ref;
    use std::ffi::CStr;
    use std::fmt::Write;
    use std::rc::Rc;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicPtr, Ordering};

#[inline(never)]
fn cached_selector(slot: &AtomicPtr<c_void>, name: &'static str) -> Sel {
    let mut selector = slot.load(Ordering::Relaxed);
    if selector.is_null() {
        selector = crate::sys::objc::intern_sel(name);
        slot.store(selector, Ordering::Relaxed);
    }
    Sel(selector)
}

macro_rules! sel {
    ($name:literal) => {{
        static SLOT: AtomicPtr<c_void> = AtomicPtr::new(NIL);
        cached_selector(&SLOT, concat!($name, "\0"))
    }};
}

struct Hosted {
    /// The clip container the view sits in.
    clip: Strong,
    view: Strong,
    control: Control,
    /// Its entry in `Host::keyed`, or 0.
    key: u64,
    /// The node that last placed it.
    node: u64,
    below: bool,
    clip_frame: CGRect,
    view_frame: CGRect,
    hidden: bool,
    /// Whether its container clips, as last written: only while a Coffee clip cuts the view.
    clips: bool,
    alpha: f32,
    /// Raw inputs to the last visible placement, before snapping to edges.
    placement: Option<(Rect, Rect, f32)>,
    /// The next key view as last written.
    next_key: usize,
    /// The pass that last placed it.
    pass: u64,
    /// Not yet positioned among its siblings.
    fresh: bool,
    /// The user changed what it shows since the last frame: the app's value is written again, even when it kept the old one.
    stale: bool,
    /// What the app has said about it to assistive tech, and the object that was told.
    said: Option<(Strong, Words)>,
}

/// What the app says about a hosted view to assistive tech, beside what AppKit says itself.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Words {
    /// Its label, spoken value, identifier and help, each empty for none.
    pub texts: [String; 4],
    /// The Coffee element it nests in, or 0 for none.
    pub parent: usize,
}

/// A hosted view as the accessibility tree finds it.
pub(crate) struct HostedView {
    /// The node showing it, or 0 if this frame's paint didn't get to it.
    pub node: u64,
    pub view: Strong,
    pub showing: bool,
}

/// Whether `obj` answers `sel`, checked before a private setter is sent.
fn responds(obj: Id, sel: Sel) -> bool {
    // SAFETY: `respondsToSelector:` on a live object or nil.
    obj != NIL && unsafe { send(obj, sel!("respondsToSelector:"), (sel,)) }
}

/// Gives a Liquid Glass view the sidebar variant and the appearance that follows the window's, where the system answers the setters.
fn style_sidebar_glass(glass: Id) {
    for (set, value) in [("set_variant:", GLASS_SIDEBAR), ("set_adaptiveAppearance:", GLASS_NOT_ADAPTIVE)] {
        if responds(glass, Sel::named(set)) {
            // SAFETY: the setter was just checked on a live view, on the main thread.
            let _: () = unsafe { send(glass, Sel::named(set), (value,)) };
        }
    }
}

/// Whether the system has `NSGlassEffectView`, the Liquid Glass material view of macOS 26 and later.
fn has_glass_effect() -> bool {
    // SAFETY: a runtime class lookup, on the main thread.
    unsafe { !crate::sys::objc::objc_getClass(c"NSGlassEffectView".as_ptr()).is_null() }
}

/// Takes what `el` says from `old` to `new`, writing only what differs. nil brings AppKit's own back.
fn write_words(el: Id, old: &Words, new: &Words) {
    let setters = [sel!("setAccessibilityLabel:"), sel!("setAccessibilityValueDescription:"), sel!("setAccessibilityIdentifier:"), sel!("setAccessibilityHelp:")];
    // SAFETY: accessibility setters on a live object that answers them, on the main thread.
    unsafe {
        let set = |setter: Sel, value: Id| {
            if send::<_, bool>(el, sel!("respondsToSelector:"), (setter,)) {
                let _: () = send(el, setter, (value,));
            }
        };
        for ((setter, old), new) in setters.into_iter().zip(&old.texts).zip(&new.texts) {
            if old != new {
                set(setter, if new.is_empty() { NIL } else { nsstring(new) });
            }
        }
        if old.parent != new.parent {
            set(sel!("setAccessibilityParent:"), new.parent as Id);
        }
    }
}

impl Hosted {
    fn new(view: Strong, control: Control, key: u64) -> Hosted {
        // SAFETY: a new view gets a new superview, on the main thread.
        let clip = unsafe {
            let clip = new_view(clip_class(), CGRect::default());
            let _: () = send(clip, sel!("setClipsToBounds:"), (true,));
            if matches!(control, Native::Search { large: true, .. }) && has_glass_effect() {
                let glass: Id = send(field_glass_class().0, sel!("alloc"), ());
                let glass: Id = send(glass, sel!("initWithFrame:"), (CGRect::default(),));
                let _: () = send(glass, sel!("setClipsToBounds:"), (false,));
                let _: () = send(glass, sel!("setCornerRadius:"), (0.0f64,));
                style_sidebar_glass(glass);
                let content: Id = send(clip_class().0, sel!("alloc"), ());
                let content: Id = send(content, sel!("initWithFrame:"), (CGRect::default(),));
                let _: () = send(content, sel!("setClipsToBounds:"), (false,));
                let _: () = send(glass, sel!("setContentView:"), (content,));
                let _: () = send(content, sel!("addSubview:"), (view.id(),));
                let _: () = send(clip, sel!("addSubview:"), (glass,));
                drop(Strong::own(glass));
                drop(Strong::own(content));
            } else {
                let _: () = send(clip, sel!("addSubview:"), (view.id(),));
            }
            Strong::own(clip)
        };
        Hosted {
            clip,
            view,
            control,
            key,
            node: 0,
            below: false,
            clip_frame: CGRect::default(),
            view_frame: CGRect::default(),
            hidden: false,
            clips: true,
            alpha: 1.0,
            placement: None,
            next_key: 0,
            pass: 0,
            fresh: true,
            stale: false,
            said: None,
        }
    }
}

/// The view above the Metal view that holds containers, and both ends of the Tab loop.
struct Above {
    view: Strong,
    terminus: Strong,
    /// The terminus's next key view as last written.
    next_key: usize,
}

#[derive(Default)]
struct Host {
    above: Option<Above>,
    below: Option<Strong>,
    below_frame: CGRect,
    /// Every hosted view, by its pointer.
    hosted: HashMap<usize, Hosted>,
    /// The views made under a key, by that key's hash: `keyed`'s, and switches and sliders by their
    /// node id.
    keyed: crate::app::KeyMap<usize>,
    /// Views that asked to run something as they're placed.
    hooks: Vec<(usize, PlacedFn)>,
    /// This pass's views in paint order.
    order: Vec<usize>,
    /// The last finished pass's.
    last_order: Vec<usize>,
    pass: u64,
    any_fresh: bool,
    /// AppKit writes so far, for `coffee natives`.
    writes: u64,
}

/// What runs as a view is placed.
type PlacedFn = fn(*mut c_void, &Cx);

/// Shared by all clones. Hooks and keyed views can be registered during a
/// build, before any placement, and incomplete passes keep unplaced views.
#[derive(Default)]
struct SharedHost {
    mounted: Cell<bool>,
    state: RefCell<Host>,
}

/// The native views living in one window.
#[derive(Clone, Default)]
pub struct NativeHost(Rc<RefCell<Option<Box<SharedHost>>>>);

impl NativeHost {
    /// Every window needs an identity, even before a build places its first view. Only
    /// a window that hosts one needs the maps, hooks, frames and paint-order vectors.
    fn shared(&self) -> Option<Ref<'_, SharedHost>> {
        Ref::filter_map(self.0.borrow(), Option::as_deref).ok()
    }

    fn mount(&self) -> Ref<'_, SharedHost> {
        if self.0.borrow().is_none() {
            *self.0.borrow_mut() = Some(Box::default());
        }
        Ref::map(self.0.borrow(), |s| s.as_deref().unwrap())
    }
}

/// The view hosted under this key's hash in the window being built, made on first sight. Coffee
/// takes the +1 reference `make` returns.
pub(crate) fn keyed(key: u64, make: impl FnOnce() -> *mut c_void) -> *mut c_void {
    let host = building_host("keyed");
    let shared = host.mount();
    if let Some(&view) = shared.state.borrow().keyed.get(&key) {
        return view as *mut c_void;
    }
    let view = make();
    assert!(!view.is_null(), "native::keyed's closure returned null\n  help: return a view you own, as `[[NSButton alloc] init]` or `Retained::into_raw(view)` do");
    let mut h = shared.state.borrow_mut();
    shared.mounted.set(true);
    h.keyed.insert(key, view as usize);
    h.hosted.insert(view as usize, Hosted::new(Strong::own(view), Native::View(view as usize), key));
    view
}

/// A hosted view's frame in its superview, for telling whether an `on_placed` hook moved it.
#[inline(never)]
pub(crate) fn frame_of(view: Id) -> CGRect {
    // SAFETY: a live view the host holds, on the main thread.
    unsafe { send(view, sel!("frame"), ()) }
}

/// Runs `f(view, cx)` each frame `view` is placed, in that frame's Core Animation transaction, with
/// `cx.this_window()` its window, for a view that follows a scroller with nothing rendering. The
/// drawable joins that transaction on frames where Coffee changed a hosted view or a hook moved
/// its view. Call it
/// while building; removing the view drops it.
pub fn on_placed(view: *mut c_void, f: fn(*mut c_void, &Cx)) {
    let host = building_host("on_placed");
    let shared = host.mount();
    let mut h = shared.state.borrow_mut();
    h.hosted.entry(view as usize).or_insert_with(|| Hosted::new(Strong::retain(view), Native::View(view as usize), 0));
    shared.mounted.set(true);
    h.hooks.retain(|(v, _)| *v != view as usize);
    h.hooks.push((view as usize, f));
}

/// Fires the `on_change` of the node hosting `view`, with `e.value`, `e.text`, and `e.phase` Ended
/// if the mouse just came up, else Changed. If the app is busy it runs on the next turn, so read
/// the control's value in its action, before calling this.
#[track_caller]
pub fn send_change(view: *mut c_void, value: f32, text: &str) {
    assert!(crate::sys::is_main_thread(), "native::send ran off the main thread\n  help: AppKit actions run on the main thread; from another thread, use coffee::post(|cx| ..)");
    // SAFETY: class and instance messages with no arguments, on the main thread; nil gives 0.
    let kind: usize = unsafe {
        let app: Id = class!("NSApplication").send(sel!("sharedApplication"), ());
        let current: Id = send(app, sel!("currentEvent"), ());
        if current == NIL { 0 } else { send(current, sel!("type"), ()) }
    };
    let phase = if kind == 2 { Phase::Ended } else { Phase::Changed };
    let kept = CHANGES.with(|c| c.borrow().get(&(view as usize)).cloned()).unwrap_or_default();
    let view = Strong::retain(view);
    let text = text.to_string();
    crate::task::with_cx(move |cx| cx.native_sent(view.id() as usize, value, text, phase, kept));
}

impl NativeHost {
    /// Stable identity of this window's host, for scoping keyed change handlers per window.
    pub(crate) fn id(&self) -> usize {
        Rc::as_ptr(&self.0) as usize
    }

    /// Gives the text field of node `id` the keyboard, its text selected. False if no such field is hosted.
    pub(crate) fn focus_field(&self, id: u64) -> bool {
        let field = {
            let Some(shared) = self.shared() else { return false };
            let h = shared.state.borrow();
            let Some(hosted) = h.keyed.get(&id).and_then(|v| h.hosted.get(v)) else { return false };
            if !matches!(hosted.control, Native::Field { .. } | Native::Search { .. } | Native::SecureField { .. }) {
                return false;
            }
            hosted.view.clone()
        };
        // SAFETY: `window`, `selectText:` and `currentEditor` on the live field this host holds, on the main thread.
        unsafe {
            let field = field.id();
            let window: Id = send(field, sel!("window"), ());
            if window == NIL {
                return false;
            }
            if send::<_, Id>(field, sel!("currentEditor"), ()) != NIL {
                return true;
            }
            let _: () = send(field, sel!("selectText:"), (NIL,));
            send::<_, Id>(field, sel!("currentEditor"), ()) != NIL
        }
    }

    /// Whether it hosts no views at all.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.0.borrow().as_ref().is_none_or(|shared| !shared.mounted.get())
    }

    /// After a complete placement, visible built-ins keep that placement until a
    /// user edit or host mutation. Hooks and offscreen controls always need sync.
    pub(crate) fn stationary(&self, count: usize) -> bool {
        let Some(shared) = self.shared() else { return count == 0 };
        let h = shared.state.borrow();
        h.below.is_none() && !h.any_fresh && h.hooks.is_empty() && h.hosted.len() == count
            && h.hosted.values().all(|v| v.pass == h.pass && !v.stale && !v.fresh && !v.below
                && v.placement.is_some() && !matches!(v.control, Native::View(_)))
    }

    /// How many views it hosts: what assistive tech is handed along with Coffee's own elements, so a
    /// query knows whether the array it keeps needs the hosted views' containers again.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn hosted_views(&self) -> usize {
        self.shared().map_or(0, |s| s.state.borrow().hosted.len())
    }

    /// Presses the window's default button, as Return does: false if it has none showing, or it is disabled.
    pub(crate) fn press_default(&self) -> bool {
        let Some(shared) = self.shared() else { return false };
        let button = shared.state.borrow().hosted.values().find(|h| !h.hidden && matches!(h.control, Native::Button { kind: ButtonKind::Default, .. })).map(|h| h.view.id());
        let Some(button) = button else { return false };
        // SAFETY: `isEnabled` and `performClick:` on a live button, on the main thread, with the host's borrow let go: the action runs the app.
        unsafe {
            if !send::<_, bool>(button, sel!("isEnabled"), ()) {
                return false;
            }
            let _: () = send(button, sel!("performClick:"), (NIL,));
        }
        true
    }

    /// The user changed what node `id`'s control shows: the next frame writes the app's value to it again. A slider waits for its release.
    pub(crate) fn user_changed(&self, id: u64, finished: bool) {
        let Some(shared) = self.shared() else { return };
        let mut h = shared.state.borrow_mut();
        let Some(&view) = h.keyed.get(&id) else { return };
        if let Some(hosted) = h.hosted.get_mut(&view) {
            hosted.stale = finished || !matches!(hosted.control, Native::Slider { .. });
        }
    }

    /// The id of the node hosting `view`, if it's been placed here.
    pub(crate) fn node_of(&self, view: usize) -> Option<u64> {
        self.shared()?.state.borrow().hosted.get(&view).filter(|h| h.pass != 0).map(|h| h.node)
    }

    /// Places this frame's native nodes over `metal` and reconciles what's hosted with them.
    /// `texts` is the arena paint interned the placements' text in, so placing a control whose text
    /// didn't change copies nothing. The overlays are drawing of Coffee's own over a hosted view:
    /// they decide touches on iOS, where the system's views take a touch before Coffee sees it; an
    /// AppKit view is hit by the window server itself and its own `hitTest:` is asked here, so on
    /// macOS they change nothing. `complete` is false when paint had to skip a view, so absence
    /// means nothing this time. True if it changed anything in AppKit (a view added, moved, shown,
    /// hidden, faded, set, restacked, relinked or removed), so the frame has to land in the same
    /// transaction.
    #[inline]
    pub(crate) fn sync(&self, metal: Id, scale: f32, natives: &[Placement], texts: &str, _overlays: &[Overlay], complete: bool) -> bool {
        if natives.is_empty() && self.is_empty() {
            return false;
        }
        self.sync_views(metal, scale, natives, texts, complete)
    }

    fn sync_views(&self, metal: Id, scale: f32, natives: &[Placement], texts: &str, complete: bool) -> bool {
        let shared = self.mount();
        let mut h = shared.state.borrow_mut();
        if complete && h.below.is_none() && !h.any_fresh && h.hooks.is_empty()
            && h.last_order.len() == natives.len() && h.hosted.len() == natives.len()
            && h.last_order.iter().zip(natives).all(|(id, p)| {
                h.hosted.get(id).is_some_and(|v| v.pass == h.pass && !v.stale && !v.fresh
                    && v.key == p.id && v.node == p.id && !p.below && !v.below && v.alpha == p.opacity
                    && v.placement == Some((p.rect, p.clip, scale)) && !matches!(p.control, Native::View(_))
                    && v.control == p.control.resolve(texts))
            })
        { return false; }
        let before = h.writes;
        h.pass += 1;
        h.order.clear();
        for p in natives {
            h.place(metal, scale as f64, p, texts);
        }
        let added = h.any_fresh;
        if !complete {
            shared.mounted.set(!h.hosted.is_empty());
            return added || h.writes != before;
        }
        let retired = h.retire();
        shared.mounted.set(!h.hosted.is_empty());
        drop(h);
        let removed = !retired.is_empty();
        let host_id = self.id();
        for gone in retired {
            forget(host_id, gone);
        }
        if removed {
            hand_back_first_responder(metal);
        }
        let mut h = shared.state.borrow_mut();
        h.home_below(metal);
        if h.any_fresh || h.order != h.last_order {
            h.restack();
            h.write_key_loop();
        }
        let Host { order, last_order, .. } = &mut *h;
        std::mem::swap(order, last_order);
        added || removed || h.writes != before
    }

    /// The `i`th view placed this pass that asked to hear about it, for `Cx` to call.
    #[inline]
    pub(crate) fn hook(&self, mut i: usize) -> Option<(Id, PlacedFn)> {
        if self.is_empty() {
            return None;
        }
        let shared = self.shared()?;
        let h = shared.state.borrow();
        for &(view, f) in &h.hooks {
            if h.hosted.get(&view).is_some_and(|v| v.pass == h.pass) {
                if i == 0 {
                    return Some((view as Id, f));
                }
                i -= 1;
            }
        }
        None
    }

    /// Each visible container drawn by AppKit in paint order, for `coffee shot` to composite over
    /// or under the Metal content.
    pub fn snapshots(&self) -> Vec<Snapshot> {
        let Some(shared) = self.shared() else { return Vec::new() };
        let h = shared.state.borrow();
        let mut out = Vec::new();
        for v in &h.last_order {
            let Some(hosted) = h.hosted.get(v).filter(|p| !p.hidden && p.clip_frame.size.width > 0.0 && p.clip_frame.size.height > 0.0) else { continue };
            let clip = hosted.clip.id();
            // SAFETY: the host keeps the container alive, on the main thread; the image comes back
            // autoreleased, inside the caller's pool.
            unsafe {
                let bounds: CGRect = send(clip, sel!("bounds"), ());
                let rep: Id = send(clip, sel!("bitmapImageRepForCachingDisplayInRect:"), (bounds,));
                if rep == NIL {
                    continue;
                }
                let _: () = send(clip, sel!("cacheDisplayInRect:toBitmapImageRep:"), (bounds, rep));
                let image: Id = send(rep, sel!("CGImage"), ());
                if image != NIL {
                    out.push(Snapshot { image, frame: hosted.clip_frame, below: hosted.below, alpha: hosted.alpha });
                }
            }
        }
        out
    }

    /// Removes every view: the window is closing. An app-made view can be hosted again elsewhere.
    pub fn clear(&self) {
        let Some(shared) = self.shared() else { return };
        let (hosted, above, below) = {
            let mut h = shared.state.borrow_mut();
            h.keyed.clear();
            h.hooks.clear();
            h.order.clear();
            h.last_order.clear();
            shared.mounted.set(false);
            (std::mem::take(&mut h.hosted), h.above.take(), h.below.take())
        };
        let host_id = self.id();
        for gone in hosted.into_values() {
            forget(host_id, gone);
        }
        if let Some(a) = above {
            remove(&a.view);
        }
        if let Some(b) = below {
            remove(&b);
        }
    }

    /// Every placed view, in paint order, any that this frame's paint didn't get to last.
    pub(crate) fn views(&self) -> Vec<HostedView> {
        let Some(shared) = self.shared() else { return Vec::new() };
        let h = shared.state.borrow();
        let ordered = h.last_order.iter().filter_map(|v| h.hosted.get(v));
        let rest = h.hosted.iter().filter(|(v, _)| !h.last_order.contains(v)).map(|(_, p)| p);
        ordered
            .chain(rest)
            .filter(|p| p.pass != 0)
            .map(|p| HostedView { node: if p.pass == h.pass { p.node } else { 0 }, view: p.view.clone(), showing: !p.hidden })
            .collect()
    }

    /// Has `el`, the object AppKit reports for `view` (nil for none), say `words`, and what was said
    /// about the view before no longer.
    pub(crate) fn say(&self, view: Id, el: Id, words: Words) {
        let Some(shared) = self.shared() else { return };
        let before = match shared.state.borrow_mut().hosted.get_mut(&(view as usize)) {
            Some(p) => {
                let now = (el != NIL && words != Words::default()).then(|| (Strong::retain(el), words.clone()));
                std::mem::replace(&mut p.said, now)
            }
            None => return,
        };
        let mut old = Words::default();
        if let Some((told, said)) = before {
            if told.id() == el {
                old = said;
            } else {
                write_words(told.id(), &said, &old);
            }
        }
        if el != NIL {
            write_words(el, &old, &words);
        }
    }

    /// `coffee natives`: what AppKit has now, in its own stacking order, read back to be believed.
    pub(crate) fn inspect(&self, metal: Id) -> String {
        // SAFETY: instance messages on live views, on the main thread.
        unsafe {
            let window: Id = send(metal, sel!("window"), ());
            let first: Id = if window == NIL { NIL } else { send(window, sel!("firstResponder"), ()) };
            let shared = self.shared();
            let host = shared.as_ref().map(|s| s.state.borrow());
            let (count, writes) = host.as_ref().map_or((0, 0), |h| (h.hosted.len(), h.writes));
            let mut out = format!("{count} hosted, {writes} AppKit writes, first responder {}\n", responder_name(first, metal));
            let Some(h) = host else { return out };
            let stacks = [("above", h.above.as_ref().map(|a| a.view.id())), ("below", h.below.as_ref().map(|b| b.id()))];
            for (name, container) in stacks {
                let Some(container) = container else { continue };
                let subviews: Id = send(container, sel!("subviews"), ());
                let count: usize = send(subviews, sel!("count"), ());
                for i in 0..count {
                    let sub: Id = send(subviews, sel!("objectAtIndex:"), (i,));
                    let Some(p) = h.hosted.values().find(|p| p.clip.id() == sub) else { continue };
                    let view = p.view.id();
                    let clip = frame_of(sub);
                    let frame = frame_of(view);
                    let hidden: bool = send(sub, sel!("isHidden"), ());
                    let alpha: f64 = send(sub, sel!("alphaValue"), ());
                    let retains: usize = send(view, sel!("retainCount"), ());
                    let _ = writeln!(out, "{name} {i} {} clip {} frame {} hidden={hidden} alpha={alpha} retains={retains}", class_name(view), rect_text(clip), rect_text(frame));
                }
            }
            if let Some(above) = &h.above {
                let start = above.terminus.id();
                out += "key loop terminus > ";
                let mut at: Id = send(start, sel!("nextKeyView"), ());
                for _ in 0..=h.hosted.len() {
                    if at == NIL || at == start {
                        break;
                    }
                    out += &class_name(at);
                    out += " > ";
                    at = send(at, sel!("nextKeyView"), ());
                }
                out += if at == start { "terminus\n" } else { "open\n" };
            }
            out
        }
    }

    /// `coffee tabbar`: the window's tab bar as AppKit has it — its frame and the segment it shows
    /// chosen. A Mac's tab bar is a segmented control with no Liquid Glass lens to move, so this is
    /// the same read-back the iOS host answers with, said in the terms AppKit has.
    pub(crate) fn inspect_tab_bar(&self, metal: Id) -> String {
        let shared = self.shared();
        let host = shared.as_ref().map(|s| s.state.borrow());
        let Some(p) = host.as_ref().and_then(|h| h.hosted.values().find(|p| matches!(p.control, Native::TabBar { .. }))) else {
            return "no tab bar\n".into();
        };
        let bar = p.view.id();
        // SAFETY: instance messages on live views, on the main thread.
        unsafe {
            let bounds: CGRect = send(bar, sel!("bounds"), ());
            let at: CGPoint = send(bar, sel!("convertPoint:toView:"), (CGPoint::default(), metal));
            let (count, selected) = (send::<_, isize>(bar, sel!("segmentCount"), ()), send::<_, isize>(bar, sel!("selectedSegment"), ()));
            format!(
                "NSSegmentedControl at {}x{}+{:.0}+{:.0} selected={selected} items={count} covered=no bar_hidden={}\n",
                bounds.size.width, bounds.size.height, at.x, at.y, p.hidden
            )
        }
    }
}

/// One container as `coffee shot` composites it.
pub struct Snapshot {
    /// An autoreleased CGImage.
    pub image: Id,
    /// In view points.
    pub frame: CGRect,
    pub below: bool,
    pub alpha: f32,
}

impl Host {
    fn place(&mut self, metal: Id, scale: f64, p: &Placement, texts: &str) {
        let spec = p.control.resolve(texts);
        let h = match spec {
            Native::View(v) => self.hosted.entry(v).or_insert_with(|| Hosted::new(Strong::retain(v as Id), Native::View(v), 0)),
            _ => match self.keyed.get(&p.id).and_then(|v| self.hosted.get_mut(v)) {
                Some(h) if same_kind(&h.control, &spec) => h,
                old => {
                    if let Some(old) = old {
                        old.key = 0;
                    }
                    let hosted = crate::sys::objc::autoreleasepool(|| {
                        let view = create(&spec);
                        self.keyed.insert(p.id, view.id() as usize);
                        Hosted::new(view, spec.into(), p.id)
                    });
                    self.hosted.entry(hosted.view.id() as usize).insert_entry(hosted).into_mut()
                }
            },
        };
        let pass = self.pass;
        if h.pass == pass {
            #[cfg(debug_assertions)]
            panic!("two nodes in this window show one native view\n  help: give each its own `native::keyed` key");
            #[cfg(not(debug_assertions))]
            return;
        }
        h.pass = pass;
        h.node = p.id;
        self.order.push(h.view.id() as usize);
        if h.fresh || h.below != p.below {
            h.below = p.below;
            h.fresh = true;
            self.any_fresh = true;
            let home = if p.below { below_view(&mut self.below, metal) } else { above_view(&mut self.above, metal) };
            // SAFETY: instance messages on live views, on the main thread.
            unsafe {
                let _: () = send(home, sel!("addSubview:"), (h.clip.id(),));
            }
        }
        let writes = &mut self.writes;
        let visible = container(p.rect, p.clip);
        let v = edges(visible.unwrap_or_default(), scale);
        let r = edges(p.rect, scale);
        // SAFETY: instance messages with the documented types on live views, on the main thread.
        unsafe {
            if visible.is_none() || !frames_are_finite(v, r) || v[2] <= v[0] || v[3] <= v[1] {
                h.placement = None;
                write_frame(h.clip.id(), &mut h.clip_frame, CGRect::default(), writes);
                if !h.hidden && !holds_first_responder(metal, h.clip.id()) {
                    h.hidden = true;
                    let _: () = send(h.clip.id(), sel!("setHidden:"), (true,));
                    *writes += 1;
                }
            } else {
                h.placement = Some((p.rect, p.clip, scale as f32));
                let clip_frame = CGRect::new(v[0], v[1], v[2] - v[0], v[3] - v[1]);
                let view_frame = CGRect::new(r[0] - v[0], r[1] - v[1], r[2] - r[0], r[3] - r[1]);
                write_frame(h.clip.id(), &mut h.clip_frame, clip_frame, writes);
                write_frame(h.view.id(), &mut h.view_frame, view_frame, writes);
                if h.hidden {
                    h.hidden = false;
                    let _: () = send(h.clip.id(), sel!("setHidden:"), (false,));
                    *writes += 1;
                }
                let clips = cut(p.rect, p.clip);
                if h.clips != clips {
                    h.clips = clips;
                    let _: () = send(h.clip.id(), sel!("setClipsToBounds:"), (clips,));
                    *writes += 1;
                }
            }
            if h.alpha != p.opacity {
                h.alpha = p.opacity;
                let _: () = send(h.clip.id(), sel!("setAlphaValue:"), (p.opacity as f64,));
                *writes += 1;
            }
            let changed = h.control != spec;
            if changed || h.stale {
                set_value(h.view.id(), &spec);
                if matches!(spec, Native::Field { enabled: false, .. }) {
                    hand_back_first_responder(metal);
                }
                if changed {
                    h.control = spec.into();
                }
                h.stale = false;
                *writes += 1;
            }
        }
    }

    /// Takes out what this pass didn't place.
    fn retire(&mut self) -> Vec<Hosted> {
        if self.hosted.len() == self.order.len() {
            return Vec::new();
        }
        let pass = self.pass;
        let mut out = Vec::with_capacity(self.hosted.len() - self.order.len());
        for (v, h) in self.hosted.extract_if(|_, h| h.pass != pass) {
            if h.key != 0 {
                self.keyed.remove(&h.key);
            }
            self.hooks.retain(|(hooked, _)| *hooked != v);
            out.push(h);
        }
        out
    }

    /// Keeps the below container right under the Metal view, wherever the app has put that view.
    fn home_below(&mut self, metal: Id) {
        let Some(below) = &self.below else { return };
        let below = below.id();
        // SAFETY: instance messages on live views, on the main thread.
        unsafe {
            let window: Id = send(metal, sel!("window"), ());
            if window == NIL {
                return;
            }
            let content: Id = send(window, sel!("contentView"), ());
            let parent = if content == metal { wrap_content(window, metal) } else { send(metal, sel!("superview"), ()) };
            let have: Id = send(below, sel!("superview"), ());
            if have != parent {
                let _: () = send(parent, sel!("addSubview:positioned:relativeTo:"), (below, NS_WINDOW_BELOW, metal));
                self.writes += 1;
            }
            write_frame(below, &mut self.below_frame, frame_of(metal), &mut self.writes);
        }
    }

    /// Makes subviews stack in paint order. When the views already here kept their order only the
    /// new ones move: a list adds and drops rows every few frames of a scroll.
    fn restack(&mut self) {
        #[inline(never)]
        fn placed(views: &HashMap<usize, Hosted>, view: usize) -> &Hosted {
            &views[&view]
        }
        let Host { hosted, order, last_order, above, below, writes, .. } = self;
        let fresh = |v: &usize| placed(hosted, *v).fresh;
        let survivors = last_order.iter().filter(|v| hosted.get(*v).is_some_and(|h| !h.fresh));
        let kept_order = survivors.eq(order.iter().filter(|v| !fresh(v)));
        for (at, &v) in order.iter().enumerate() {
            let h = placed(hosted, v);
            let (edge, relative) = if kept_order {
                if !h.fresh {
                    continue;
                }
                let sibling = |o: &&usize| placed(hosted, **o).below == h.below;
                let Some((edge, neighbor)) = anchor(order, at, sibling, fresh) else { continue };
                (edge, placed(hosted, neighbor).clip.id())
            } else {
                (NS_WINDOW_ABOVE, NIL)
            };
            let home = if h.below { below.as_ref().map_or(NIL, Strong::id) } else { above.as_ref().map_or(NIL, |a| a.view.id()) };
            // SAFETY: instance messages on live views, on the main thread.
            unsafe {
                let _: () = send(home, sel!("addSubview:positioned:relativeTo:"), (h.clip.id(), edge, relative));
            }
            *writes += 1;
        }
        for v in order.iter() {
            if let Some(h) = hosted.get_mut(v) {
                h.fresh = false;
            }
        }
        self.any_fresh = false;
    }

    /// Writes the Tab loop: the terminus, the views above in paint order, and back. AppKit's own
    /// walks into hosted views' private subviews and relinks nothing when a view leaves, so every
    /// link that differs is set.
    fn write_key_loop(&mut self) {
        let Host { hosted, order, above, writes, .. } = self;
        let Some(above) = above else { return };
        let terminus = above.terminus.id();
        let mut from: Option<usize> = None;
        for &v in order.iter() {
            let Some(to) = hosted.get(&v).filter(|h| !h.below).map(|h| h.view.id()) else { continue };
            match from.and_then(|f| hosted.get_mut(&f)) {
                Some(h) => link(h.view.id(), &mut h.next_key, to, writes),
                None => link(terminus, &mut above.next_key, to, writes),
            }
            from = Some(v);
        }
        match from.and_then(|f| hosted.get_mut(&f)) {
            Some(h) => link(h.view.id(), &mut h.next_key, terminus, writes),
            None => link(terminus, &mut above.next_key, NIL, writes),
        }
    }
}

/// Clips and views share one frame comparison and selector cache. A hidden
/// control keeps its view frame; only the clip gets an empty frame.
#[inline(never)]
fn write_frame(view: Id, last: &mut CGRect, frame: CGRect, writes: &mut u64) {
    if *last != frame {
        *last = frame;
        // SAFETY: a live NSView on the main thread, with its frame in superview coordinates.
        unsafe {
            let _: () = send(view, sel!("setFrame:"), (frame,));
        }
        *writes += 1;
    }
}

/// Sets `view`'s next key view unless that's what was last written.
#[inline(never)]
fn link(view: Id, last: &mut usize, to: Id, writes: &mut u64) {
    if *last != to as usize {
        *last = to as usize;
        // SAFETY: both are live views, on the main thread; nil ends the loop.
        unsafe {
            let _: () = send(view, sel!("setNextKeyView:"), (to,));
        }
        *writes += 1;
    }
}

const NS_WINDOW_ABOVE: isize = 1;
const NS_WINDOW_BELOW: isize = -1;

/// Where a view created this pass goes: right above the one painted before it among its siblings,
/// or if none was, right below the first older one painted after it.
fn anchor(order: &[usize], at: usize, sibling: impl Fn(&&usize) -> bool, fresh: impl Fn(&usize) -> bool) -> Option<(isize, usize)> {
    if let Some(prev) = order[..at].iter().rev().find(&sibling) {
        return Some((NS_WINDOW_ABOVE, *prev));
    }
    order[at + 1..].iter().find(|v| sibling(v) && !fresh(v)).map(|v| (NS_WINDOW_BELOW, *v))
}

/// Allocate a +1 NSView. All of the host's containers use these same two selectors.
#[inline(never)]
fn new_view(class: Class, frame: CGRect) -> Id {
    // SAFETY: NSView subclasses on the main thread; the caller takes ownership.
    unsafe {
        let view: Id = send(class.0, sel!("alloc"), ());
        send(view, sel!("initWithFrame:"), (frame,))
    }
}

fn above_view(above: &mut Option<Above>, metal: Id) -> Id {
    above
        .get_or_insert_with(|| {
            // SAFETY: instance messages with the documented types on live views, on the main thread.
            unsafe {
                let bounds: CGRect = send(metal, sel!("bounds"), ());
                let view = new_view(clip_class(), bounds);
                let _: () = send(view, sel!("setAutoresizingMask:"), (18usize,));
                let _: () = send(metal, sel!("addSubview:"), (view,));
                raise_upper(metal);
                let terminus = new_view(terminus_class(), CGRect::default());
                let _: () = send(view, sel!("addSubview:"), (terminus,));
                let window: Id = send(metal, sel!("window"), ());
                let _: () = send(window, sel!("setAutorecalculatesKeyViewLoop:"), (false,));
                Above { view: Strong::own(view), terminus: Strong::own(terminus), next_key: 0 }
            }
        })
        .view
        .id()
}

#[inline(never)]
fn cached(slot: &OnceLock<usize>, make: fn() -> usize) -> Id {
    *slot.get_or_init(make) as Id
}

#[inline(never)]
fn register(name: &CStr, parent: Class, methods: &[(&CStr, *const c_void, &CStr)]) -> Class {
    let mut builder = ClassBuilder::new(name, parent);
    for &(selector, imp, types) in methods {
        // SAFETY: the static selector names are NUL-terminated and interned by libobjc.
        let sel = Sel(unsafe { crate::sys::objc::sel_registerName(selector.as_ptr()) });
        builder = builder.method(sel, imp, types);
    }
    builder.register()
}

static UPPER: OnceLock<usize> = OnceLock::new();

/// The transparent second Metal view above the hosted views: what `.above_native()` nodes draw in.
/// A hit goes through it to the hosted views and the Metal view under it, it isn't read out, and it
/// takes no key.
fn upper_class() -> Class {
    Class(cached(&UPPER, || {
        extern "C" fn yes(_: Id, _: Sel) -> bool {
            true
        }
        extern "C" fn no(_: Id, _: Sel) -> bool {
            false
        }
        extern "C" fn hit_test(_: Id, _: Sel, _: CGPoint) -> Id {
            NIL
        }
        extern "C" fn make_backing_layer(_: Id, _: Sel) -> Id {
            // SAFETY: a class method with no arguments.
            unsafe { class!("CAMetalLayer").send(sel!("layer"), ()) }
        }
        register(c"CoffeeUpper", class!("NSView"), &[
            (c"hitTest:", hit_test as *const c_void, c"@@:{CGPoint=dd}"),
            (c"isAccessibilityElement", no as *const c_void, c"B@:"),
            (c"acceptsFirstResponder", no as *const c_void, c"B@:"),
            (c"wantsUpdateLayer", yes as *const c_void, c"B@:"),
            (c"isFlipped", yes as *const c_void, c"B@:"),
            (c"makeBackingLayer", make_backing_layer as *const c_void, c"@@:"),
        ]).0 as usize
    }))
}

/// The upper view of `metal`, or NIL before the first frame that needed it.
pub(crate) fn upper_of(metal: Id) -> Id {
    let Some(&upper) = UPPER.get() else { return NIL };
    // SAFETY: instance messages on live views, on the main thread.
    unsafe {
        let subviews: Id = send(metal, sel!("subviews"), ());
        let count: usize = send(subviews, sel!("count"), ());
        for i in (0..count).rev() {
            let v: Id = send(subviews, sel!("objectAtIndex:"), (i,));
            let is_upper: bool = send(v, sel!("isKindOfClass:"), (upper as Id,));
            if is_upper {
                return v;
            }
        }
        NIL
    }
}

const TOP_LEFT: isize = 11;
fn upper_mask(placement: isize) -> usize {
    if placement == TOP_LEFT { 16 } else { 16 | 2 | 4 }
}

/// How `metal`'s layer and the upper one show a frame drawn for another size until the next one is
/// presented: `pinned`, as in a drag, at its own size from the top left corner, else stretched to
/// fill the view, as in the zoom animation, in which hardly a new frame gets through.
pub(crate) fn pin_contents(metal: Id, pinned: bool) {
    const SCALE_AXES_INDEPENDENTLY: isize = 0;
    let placement = if pinned { TOP_LEFT } else { SCALE_AXES_INDEPENDENTLY };
    let upper = upper_of(metal);
    // SAFETY: the upper NSView or NIL, on the main thread.
    let _: () = unsafe { send(upper, sel!("setAutoresizingMask:"), (upper_mask(placement),)) };
    for view in [metal, upper] {
        // SAFETY: a setter with the documented type on a live view or NIL, on the main thread.
        let _: () = unsafe { send(view, sel!("setLayerContentsPlacement:"), (placement,)) };
    }
}

/// Puts the upper view, if there is one, over every other subview of `metal`.
pub(crate) fn raise_upper(metal: Id) {
    let upper = upper_of(metal);
    if upper == NIL {
        return;
    }
    // SAFETY: instance messages on live views, on the main thread.
    unsafe {
        let subviews: Id = send(metal, sel!("subviews"), ());
        let count: usize = send(subviews, sel!("count"), ());
        let top: Id = send(subviews, sel!("objectAtIndex:"), (count - 1,));
        if top != upper {
            const NS_WINDOW_ABOVE: isize = 1;
            let _: () = send(metal, sel!("addSubview:positioned:relativeTo:"), (upper, NS_WINDOW_ABOVE, NIL));
        }
    }
}

/// Both views are flipped. Keep the top left and full height, trimming only whole device
/// columns on the right. Resize the drawable here, not in `sync_drawable`: until paint,
/// AppKit is still showing the previous frame and we don't know the new ink's width.
pub(crate) fn show_upper(metal: Id, device: Id, width: usize) -> (Id, bool) {
    // SAFETY: instance messages with the documented types on live views and layers, on the main thread.
    unsafe {
        let own: Id = send(metal, sel!("layer"), ());
        let scale: f64 = send(own, sel!("contentsScale"), ());
        let mut frame: CGRect = send(metal, sel!("bounds"), ());
        if width < (frame.size.width * scale) as usize {
            frame.size.width = width as f64 / scale;
        }
        let mut upper = upper_of(metal);
        let mut changed = upper == NIL;
        if upper == NIL {
            upper = new_view(upper_class(), frame);
            let placement: isize = send(metal, sel!("layerContentsPlacement"), ());
            let _: () = send(upper, sel!("setAutoresizingMask:"), (upper_mask(placement),));
            let _: () = send(upper, sel!("setWantsLayer:"), (true,));
            let _: () = send(upper, sel!("setLayerContentsPlacement:"), (placement,));
            let layer: Id = send(upper, sel!("layer"), ());
            let _: () = send(layer, sel!("setDevice:"), (device,));
            let _: () = send(layer, sel!("setPixelFormat:"), (80usize,));
            let _: () = send(layer, sel!("setFramebufferOnly:"), (true,));
            let _: () = send(layer, sel!("setOpaque:"), (false,));
            let count: usize = send(own, sel!("maximumDrawableCount"), ());
            let _: () = send(layer, sel!("setMaximumDrawableCount:"), (count,));
            let _: () = send(metal, sel!("addSubview:"), (upper,));
            let _: () = send(upper, sel!("release"), ());
        } else {
            if frame_of(upper) != frame {
                let _: () = send(upper, sel!("setFrame:"), (frame,));
                changed = true;
            }
            if send::<_, bool>(upper, sel!("isHidden"), ()) {
                let _: () = send(upper, sel!("setHidden:"), (false,));
                changed = true;
            }
            raise_upper(metal);
        }
        let layer: Id = send(upper, sel!("layer"), ());
        let _: () = send(layer, sel!("setContentsScale:"), (scale,));
        let size = CGSize { width: frame.size.width * scale, height: frame.size.height * scale };
        if send::<_, CGSize>(layer, sel!("drawableSize"), ()) != size {
            let _: () = send(layer, sel!("setDrawableSize:"), (size,));
            changed = true;
        }
        (layer, changed)
    }
}

/// Hides the upper view and gives its drawables back: nothing marked `.above_native()` paints now.
pub(crate) fn hide_upper(metal: Id) {
    let upper = upper_of(metal);
    // SAFETY: instance messages on live views and layers, on the main thread.
    unsafe {
        if upper == NIL || send::<_, bool>(upper, sel!("isHidden"), ()) {
            return;
        }
        let _: () = send(upper, sel!("setHidden:"), (true,));
        let layer = renew_layer(upper);
        let _: () = send(layer, sel!("setDrawableSize:"), (CGSize::default(),));
    }
}

/// Replaces `view`'s CAMetalLayer with a new one set up the same but one pixel large, and returns it.
/// A hidden layer keeps the last drawable it presented whatever its size and contents are set to,
/// so only the layer's end frees it.
pub(crate) fn renew_layer(view: Id) -> Id {
    // SAFETY: getters and setters with the documented types on a live view and its CAMetalLayers, on the main thread.
    unsafe {
        let old: Id = send(view, sel!("layer"), ());
        let new: Id = class!("CAMetalLayer").send(sel!("layer"), ());
        let device: Id = send(old, sel!("device"), ());
        let _: () = send(new, sel!("setDevice:"), (device,));
        let format: usize = send(old, sel!("pixelFormat"), ());
        let _: () = send(new, sel!("setPixelFormat:"), (format,));
        let space: *const c_void = send(old, sel!("colorspace"), ());
        let _: () = send(new, sel!("setColorspace:"), (space,));
        let framebuffer_only: bool = send(old, sel!("framebufferOnly"), ());
        let _: () = send(new, sel!("setFramebufferOnly:"), (framebuffer_only,));
        let count: usize = send(old, sel!("maximumDrawableCount"), ());
        let _: () = send(new, sel!("setMaximumDrawableCount:"), (count,));
        let synced: bool = send(old, sel!("displaySyncEnabled"), ());
        let _: () = send(new, sel!("setDisplaySyncEnabled:"), (synced,));
        let opaque: bool = send(old, sel!("isOpaque"), ());
        let _: () = send(new, sel!("setOpaque:"), (opaque,));
        let background: *const c_void = send(old, sel!("backgroundColor"), ());
        let _: () = send(new, sel!("setBackgroundColor:"), (background,));
        let scale: f64 = send(old, sel!("contentsScale"), ());
        let _: () = send(new, sel!("setContentsScale:"), (scale,));
        let _: () = send(new, sel!("setDrawableSize:"), (CGSize { width: 1.0, height: 1.0 },));
        let _: () = send(new, sel!("setDelegate:"), (view,));
        let _: () = send(view, sel!("setLayer:"), (new,));
        new
    }
}

/// Sets how many drawables the upper view's layer may keep, as the Metal view's.
pub(crate) fn set_upper_drawables(metal: Id, count: usize) {
    let upper = upper_of(metal);
    if upper == NIL {
        return;
    }
    // SAFETY: instance messages on a live view and its layer, on the main thread.
    unsafe {
        let layer: Id = send(upper, sel!("layer"), ());
        let _: () = send(layer, sel!("setMaximumDrawableCount:"), (count,));
    }
}

fn below_view(below: &mut Option<Strong>, metal: Id) -> Id {
    below
        .get_or_insert_with(|| {
            // SAFETY: as in `above_view`.
            unsafe {
                let window: Id = send(metal, sel!("window"), ());
                let opaque: bool = if window == NIL { false } else { send(window, sel!("isOpaque"), ()) };
                assert!(!opaque, "`.below()` shows under the Metal view, so its window has to be see-through\n  help: add `.transparent()` to the Window, or use `.vibrancy(..)` or `.borderless()`");
                let view = new_view(below_class(), CGRect::default());
                let _: () = send(view, sel!("setAutoresizingMask:"), (18usize,));
                Strong::own(view)
            }
        })
        .id()
}

/// Puts the Metal view inside a plain content view, for something to go under it, as a vibrancy
/// window has from the start. Returns the new content view.
///
/// # Safety
/// `window` is the live window of `metal`, on the main thread.
unsafe fn wrap_content(window: Id, metal: Id) -> Id {
    // SAFETY: as the function says.
    unsafe {
        let first: Id = send(window, sel!("firstResponder"), ());
        let frame = frame_of(metal);
        let wrapper = new_view(class!("NSView"), frame);
        let _: () = send(wrapper, sel!("setWantsLayer:"), (true,));
        let _: () = send(metal, sel!("setAutoresizingMask:"), (18usize,));
        let _: () = send(window, sel!("setContentView:"), (wrapper,));
        let _: () = send(wrapper, sel!("addSubview:"), (metal,));
        let _: () = send(wrapper, sel!("release"), ());
        let _: bool = send(window, sel!("makeFirstResponder:"), (first,));
        wrapper
    }
}

/// Gives the default buttons under `root` their Return again: AppKit clears the key equivalent of a sheet's buttons when the sheet begins.
///
/// # Safety
/// `root` is a live view, on the main thread.
pub(crate) unsafe fn restore_default_buttons(root: Id) {
    // SAFETY: `subviews`, `count`, `objectAtIndex:`, `isKindOfClass:`, `tag` and `setKeyEquivalent:` on live views, on the main thread.
    unsafe {
        if send::<_, bool>(root, sel!("isKindOfClass:"), (class!("NSButton").0,)) && send::<_, isize>(root, sel!("tag"), ()) == ButtonKind::Default as isize {
            let _: () = send(root, sel!("setKeyEquivalent:"), (nsstring("\r"),));
        }
        let subs: Id = send(root, sel!("subviews"), ());
        for i in 0..send::<_, usize>(subs, sel!("count"), ()) {
            restore_default_buttons(send(subs, sel!("objectAtIndex:"), (i,)));
        }
    }
}

/// Whether the keyboard is in `clip`: on the view in it, or a field editor editing one.
///
/// # Safety
/// Both views are live, on the main thread.
unsafe fn holds_first_responder(metal: Id, clip: Id) -> bool {
    // SAFETY: as the function says.
    unsafe {
        let window: Id = send(metal, sel!("window"), ());
        if window == NIL {
            return false;
        }
        let first: Id = send(window, sel!("firstResponder"), ());
        if first == NIL {
            return false;
        }
        let is_view: bool = send(first, sel!("isKindOfClass:"), (class!("NSView").0,));
        is_view && send::<_, bool>(first, sel!("isDescendantOf:"), (clip,))
    }
}

/// The field editor of a hosted AppKit text field that the keyboard is in: the first responder of the key window, or, when no window is key (a run that shows nothing), of the one window
/// that has an editor for first responder.
pub(crate) fn editing_field() -> Option<Id> {
    // SAFETY: NSApp, its windows and their first responders, asked on the main thread.
    unsafe {
        let is_editor = |first: Id| first != NIL && send::<_, bool>(first, sel!("isKindOfClass:"), (class!("NSTextView").0,)) && send::<_, bool>(first, sel!("isFieldEditor"), ());
        let app: Id = class!("NSApplication").send(sel!("sharedApplication"), ());
        let key: Id = send(app, sel!("keyWindow"), ());
        if key != NIL {
            let first: Id = send(key, sel!("firstResponder"), ());
            return is_editor(first).then_some(first);
        }
        let windows: Id = send(app, sel!("windows"), ());
        let mut editors = (0..send::<_, usize>(windows, sel!("count"), ()))
            .map(|i| send::<_, Id>(send::<_, Id>(windows, sel!("objectAtIndex:"), (i,)), sel!("firstResponder"), ()))
            .filter(|first| is_editor(*first));
        let first = editors.next()?;
        editors.next().is_none().then_some(first)
    }
}

/// After a view left the window, the window itself can be its first responder, where keys go
/// nowhere: they go back to the Metal view.
pub(crate) fn hand_back_first_responder(metal: Id) {
    // SAFETY: instance messages on live objects, on the main thread.
    unsafe {
        let window: Id = send(metal, sel!("window"), ());
        if window == NIL {
            return;
        }
        let first: Id = send(window, sel!("firstResponder"), ());
        if first == window {
            let _: bool = send(window, sel!("makeFirstResponder:"), (metal,));
        }
    }
}

/// What assistive tech finds at a screen point when a hosted view is there. Coffee's own elements,
/// which it would look at otherwise, know nothing about them.
pub(crate) fn accessibility_hit(metal: Id, screen: CGPoint) -> Id {
    // SAFETY: as in `hand_back_first_responder`. `hitTest:` takes the superview's coordinates.
    unsafe {
        let window: Id = send(metal, sel!("window"), ());
        if window == NIL {
            return NIL;
        }
        let in_window: CGPoint = send(window, sel!("convertPointFromScreen:"), (screen,));
        let parent: Id = send(metal, sel!("superview"), ());
        let at: CGPoint = send(parent, sel!("convertPoint:fromView:"), (in_window, NIL));
        let hit: Id = send(metal, sel!("hitTest:"), (at,));
        if hit == NIL || hit == metal { NIL } else { send(hit, sel!("accessibilityHitTest:"), (screen,)) }
    }
}

/// A mouse-down Coffee handles takes first responder back from a hosted control, in the window the view is
/// in: a menu bar panel or a popover shows the view of a Coffee window that stays off the screen.
pub(crate) fn take_first_responder(metal: Id) {
    // SAFETY: as in `hand_back_first_responder`.
    unsafe {
        let window: Id = send(metal, sel!("window"), ());
        if window == NIL {
            return;
        }
        let first: Id = send(window, sel!("firstResponder"), ());
        if first != metal {
            let _: bool = send(window, sel!("makeFirstResponder:"), (metal,));
        }
    }
}

/// Whether keys are the Metal view's: a hosted control's that it passes up aren't the app's.
pub(crate) fn holds_keys(metal: Id) -> bool {
    // SAFETY: as in `hand_back_first_responder`.
    unsafe {
        let window: Id = send(metal, sel!("window"), ());
        window == NIL || send::<_, Id>(window, sel!("firstResponder"), ()) == metal
    }
}

/// The view of AppKit's a click at `p` (Metal view points) would go to rather than to Coffee: one
/// hosted in the Metal view, or one the app put over it anywhere in the window, such as in its
/// frame view or toolbar. AppKit finds it from the frame view down, as for a real click. Nil if
/// Coffee takes it.
fn hosted_hit(metal: Id, p: crate::geom::Point) -> Id {
    // SAFETY: as in `hand_back_first_responder`. `hitTest:` takes the superview's coordinates, and
    // the frame view is the top of the window's views, with no superview.
    unsafe {
        let window: Id = send(metal, sel!("window"), ());
        if window == NIL {
            return NIL;
        }
        let content: Id = send(window, sel!("contentView"), ());
        let frame: Id = send(content, sel!("superview"), ());
        let top = if frame == NIL { content } else { frame };
        let at: CGPoint = send(metal, sel!("convertPoint:toView:"), (CGPoint { x: p.x as f64, y: p.y as f64 }, NIL));
        let hit: Id = send(top, sel!("hitTest:"), (at,));
        if hit == metal || send::<_, bool>(metal, sel!("isDescendantOf:"), (hit,)) { NIL } else { hit }
    }
}

/// Whether a click at `p` (Metal view points) would go to a view of AppKit's rather than to Coffee.
pub(crate) fn hosted_at(metal: Id, p: crate::geom::Point) -> bool {
    hosted_hit(metal, p) != NIL
}

/// A click at `p` on a control of a window that is not on screen, where a real click has no
/// tracking loop to run in: the control's own `performClick:`. Not a pop-up, whose click is a menu
/// tracked until a row is picked (`coffee set` chooses one). False if there's no such control.
pub(crate) fn click_unseen(metal: Id, p: crate::geom::Point) -> bool {
    // SAFETY: `isVisible`, `isKindOfClass:`, `superview` and `performClick:` on live views, on the main thread.
    unsafe {
        let window: Id = send(metal, sel!("window"), ());
        if window == NIL || send::<_, bool>(window, sel!("isVisible"), ()) {
            return false;
        }
        let mut view = hosted_hit(metal, p);
        while view != NIL && !send::<_, bool>(view, sel!("isKindOfClass:"), (class!("NSControl").0,)) {
            view = send(view, sel!("superview"), ());
        }
        if view == NIL || send::<_, bool>(view, sel!("isKindOfClass:"), (class!("NSPopUpButton").0,)) {
            return false;
        }
        if !send::<_, bool>(view, sel!("isEnabled"), ()) {
            return true;
        }
        let _: () = send(view, sel!("performClick:"), (NIL,));
        true
    }
}

#[inline(never)]
fn class_name(obj: Id) -> String {
    // SAFETY: `className` on a live object, on the main thread.
    crate::sys::string_from(unsafe { send(obj, sel!("className"), ()) })
}

fn responder_name(first: Id, metal: Id) -> String {
    if first == metal {
        "metal".to_string()
    } else if first == NIL {
        "none".to_string()
    } else {
        class_name(first)
    }
}

#[inline(never)]
fn rect_text(r: CGRect) -> String {
    format!("{}x{}+{}+{}", r.size.width, r.size.height, r.origin.x, r.origin.y)
}

fn remove(view: &Strong) {
    // SAFETY: `view` is live, on the main thread.
    unsafe {
        let _: () = send(view.id(), sel!("removeFromSuperview"), ());
    }
}

/// Takes a view out of the window and tells the app, whose reference goes with it.
fn forget(host_id: usize, gone: Hosted) {
    let view = gone.view.id();
    if let Some((el, said)) = &gone.said {
        write_words(el.id(), said, &Words::default());
    }
    promote_keyed_change(host_id, gone.key, view as usize);
    remove(&gone.clip);
    if let (Native::View(_), Some(f)) = (gone.control, ON_REMOVED.with(|r| r.get())) {
        f(view);
    }
    clear_change(view as usize);
}

/// Whether one view serves both: the same control, the same kind of button, the same row look.
fn same_kind(a: &Control, b: &Native<&str>) -> bool {
    match (a, b) {
        (Native::Switch { small: a, row: a2, .. }, Native::Switch { small: b, row: b2, .. }) => a == b && a2 == b2,
        (Native::Popup { row: a, .. }, Native::Popup { row: b, .. }) | (Native::Field { row: a, .. }, Native::Field { row: b, .. }) => a == b,
        (Native::Button { kind: a, .. }, Native::Button { kind: b, .. }) => a == b,
        _ => kind_of(a) == kind_of(b),
    }
}

/// At most 256 looks, sorted by key. A warm lookup touches at most nine entries
/// and there is no second hash table or allocation until a control is measured.
type Sizes = Vec<((u8, u8, u64), Control, CGSize)>;

/// The least size a measured control may have, for one AppKit answers no `fittingSize` for.
fn least_size(control: &Native<&str>) -> CGSize {
    match *control {
        Native::Stepper { .. } => CGSize { width: 19.0, height: 27.0 },
        Native::SecureField { .. } => CGSize { width: 120.0, height: 22.0 },
        Native::DatePicker { .. } => CGSize { width: 120.0, height: 24.0 },
        Native::ColorWell { .. } => CGSize { width: 44.0, height: 24.0 },
        _ => CGSize::default(),
    }
}

/// The size a control wants, in points.
pub(crate) fn fitting_size(control: NativeControl, tree: &crate::node::Tree) -> CGSize {
    let spec = control.borrow(tree);
    match spec {
        Native::Slider { .. } => CGSize { width: 120.0, height: 22.0 },
        Native::Spinner => CGSize { width: 20.0, height: 20.0 },
        Native::Progress { .. } => CGSize { width: 150.0, height: 20.0 },
        Native::Glass { .. } => CGSize::default(),
        // SAFETY: the tree that holds this node keeps the view alive.
        Native::View(v) => unsafe { send(v as Id, sel!("fittingSize"), ()) },
        Native::Switch { .. }
        | Native::Button { .. }
        | Native::Popup { .. }
        | Native::Field { .. }
        | Native::Segmented { .. }
        | Native::Search { .. }
        | Native::Stepper { .. }
        | Native::SecureField { .. }
        | Native::DatePicker { .. }
        | Native::ColorWell { .. }
        | Native::TabBar { .. } => {
            thread_local! {
                /// Each look's size, with the control it was measured with: the key hashes the text,
                /// so a hit makes no `String`.
                static SIZES: RefCell<Sizes> = const { RefCell::new(Vec::new()) };
            }
            let probe = match spec {
                Native::Switch { small, row, .. } => Native::Switch { on: false, small, enabled: true, row },
                Native::Popup { items, selected, enabled, row: true } => match items.lines().nth(titled_row(items, selected)) {
                    Some(line) => Native::Popup { items: line, selected: 0, enabled, row: true },
                    None => Native::Popup { items, selected, enabled, row: true },
                },
                Native::Stepper { min, max, step, .. } => Native::Stepper { value: min, min, max, step },
                Native::ColorWell { .. } => Native::ColorWell { color: crate::style::Color::BLACK },
                other => other,
            };
            let key = size_key(&probe);
            let measure = |control: &Native<&str>| {
                let view = create(control);
                if matches!(control, Native::Switch { .. }) {
                    // SAFETY: `layoutSubtreeIfNeeded` on a view made here and let go, on the main thread.
                    let _: () = unsafe { send(view.id(), sel!("layoutSubtreeIfNeeded"), ()) };
                }
                // SAFETY: `fittingSize` on a view made here and let go, on the main thread.
                let size: CGSize = unsafe { send(view.id(), sel!("fittingSize"), ()) };
                let least = least_size(control);
                CGSize { width: size.width.max(least.width), height: size.height.max(least.height) }
            };
            SIZES.with_borrow_mut(|sizes| match sizes.binary_search_by_key(&key, |entry| entry.0) {
                Ok(i) if sizes[i].1 == probe => sizes[i].2,
                Ok(_) => measure(&probe),
                Err(mut i) => {
                    let size = measure(&probe);
                    if sizes.len() >= 256 {
                        sizes.clear();
                        i = 0;
                    }
                    sizes.insert(i, (key, probe.into(), size));
                    size
                }
            })
        }
    }
}

fn create(control: &Native<&str>) -> Strong {
    // SAFETY: class and instance messages with the documented types, on the main thread.
    unsafe {
        let name = match control {
            Native::Switch { .. } => c"NSSwitch",
            Native::Slider { .. } => c"NSSlider",
            Native::Button { .. } => c"NSButton",
            Native::Popup { .. } => c"NSPopUpButton",
            Native::Field { .. } => c"NSTextField",
            Native::Segmented { .. } | Native::TabBar { .. } => c"NSSegmentedControl",
            Native::Spinner | Native::Progress { .. } => c"NSProgressIndicator",
            Native::Search { .. } => c"NSSearchField",
            Native::Glass { .. } => c"CoffeeGlass",
            Native::Stepper { .. } => c"NSStepper",
            Native::SecureField { .. } => c"NSSecureTextField",
            Native::DatePicker { .. } => c"NSDatePicker",
            Native::ColorWell { .. } => c"NSColorWell",
            Native::View(v) => return Strong::retain(*v as Id),
        };
        let cls = if matches!(control, Native::Glass { .. }) {
            glass_class()
        } else {
            let cls = crate::sys::objc::class_named(name);
            Class(cls.unwrap_or_else(|| panic!("objc class {} not found", name.to_string_lossy())))
        };
        let v = cls.alloc_init();
        if send::<_, bool>(v, sel!("isKindOfClass:"), (class!("NSControl").0,)) {
            let _: () = send(v, sel!("setTarget:"), (target(),));
            let _: () = send(v, sel!("setAction:"), (sel!("coffeeNative:"),));
        }
        match control {
            Native::Switch { small, row, .. } => {
                if *row {
                    let _: () = send(v, sel!("setControlSize:"), (CONTROL_SIZE_MINI,));
                } else if *small {
                    let _: () = send(v, sel!("setControlSize:"), (CONTROL_SIZE_SMALL,));
                }
            }
            Native::Slider { .. } => {
                let _: () = send(v, sel!("setContinuous:"), (true,));
            }
            Native::Button { kind, .. } => {
                let (button_type, bezel) = match kind {
                    ButtonKind::Checkbox => (BUTTON_SWITCH, 0isize),
                    ButtonKind::Radio => (BUTTON_RADIO, 0),
                    ButtonKind::Push | ButtonKind::Default => (BUTTON_MOMENTARY_PUSH_IN, BEZEL_ROUNDED),
                };
                let _: () = send(v, sel!("setButtonType:"), (button_type,));
                if bezel != 0 {
                    let _: () = send(v, sel!("setBezelStyle:"), (bezel,));
                }
                let _: () = send(v, sel!("setTag:"), (*kind as isize,));
            }
            Native::Popup { row, .. } => {
                if *row {
                    let _: () = send(v, sel!("setShowsBorderOnlyWhileMouseInside:"), (true,));
                }
            }
            Native::Field { .. } | Native::SecureField { .. } | Native::Search { .. } => {
                let row = matches!(control, Native::Field { row: true, .. });
                if let Native::Search { large: true, .. } = control {
                    let _: () = send(v, sel!("setDelegate:"), (search_arrows(),));
                    let _: () = send(v, sel!("setControlSize:"), (CONTROL_SIZE_LARGE,));
                    let font: Id = send(class!("NSFont").0, sel!("systemFontOfSize:"), (13.0f64,));
                    let _: () = send(v, sel!("setFont:"), (font,));
                }
                let _: () = send(v, sel!("setBezeled:"), (!row,));
                if row {
                    let _: () = send(v, sel!("setBordered:"), (false,));
                    let _: () = send(v, sel!("setDrawsBackground:"), (false,));
                    let _: () = send(v, sel!("setFocusRingType:"), (FOCUS_RING_NONE,));
                    let _: () = send(v, sel!("setAlignment:"), (TEXT_ALIGNMENT_RIGHT,));
                } else if !matches!(control, Native::Search { .. }) {
                    let _: () = send(v, sel!("setBezelStyle:"), (TEXT_FIELD_ROUNDED,));
                }
                let _: () = send(v, sel!("setEditable:"), (true,));
                let cell: Id = send(v, sel!("cell"), ());
                let _: () = send(cell, sel!("setSendsActionOnEndEditing:"), (true,));
                if matches!(control, Native::Field { stepping: true, .. }) {
                    let _: () = send(v, sel!("setDelegate:"), (stepper(),));
                } else if row || matches!(control, Native::SecureField { .. }) {
                    let _: () = send(v, sel!("setDelegate:"), (field_changes(),));
                } else if matches!(control, Native::Search { .. }) {
                    let _: () = send(cell, sel!("setSendsWholeSearchString:"), (false,));
                    let _: () = send(cell, sel!("setSendsSearchStringImmediately:"), (true,));
                }
            }
            Native::Segmented { .. } | Native::TabBar { .. } => {
                let _: () = send(v, sel!("setSegmentStyle:"), (SEGMENT_ROUNDED,));
                let _: () = send(v, sel!("setTrackingMode:"), (TRACKING_SELECT_ONE,));
                if matches!(control, Native::TabBar { .. }) {
                    let _: () = send(v, sel!("setTag:"), (TAB_BAR_TAG,));
                }
            }
            Native::Spinner => {
                let _: () = send(v, sel!("setStyle:"), (PROGRESS_SPINNING,));
                let _: () = send(v, sel!("setIndeterminate:"), (true,));
                let _: () = send(v, sel!("setControlSize:"), (CONTROL_SIZE_SMALL,));
                let _: () = send(v, sel!("startAnimation:"), (NIL,));
            }
            Native::Progress { .. } => {
                let _: () = send(v, sel!("setIndeterminate:"), (false,));
                let _: () = send(v, sel!("setStyle:"), (PROGRESS_BAR,));
                let _: () = send(v, sel!("setMinValue:"), (0.0f64,));
                let _: () = send(v, sel!("setMaxValue:"), (1.0f64,));
            }
            Native::Stepper { .. } => {
                let _: () = send(v, sel!("setValueWraps:"), (false,));
            }
            Native::DatePicker { .. } => {
                let _: () = send(v, sel!("setDatePickerStyle:"), (DATE_STYLE_TEXT_AND_STEPPER,));
                let _: () = send(v, sel!("setDatePickerElements:"), (DATE_ELEMENTS_YEAR_MONTH_DAY,));
                let calendar = utc_calendar();
                let _: () = send(v, sel!("setCalendar:"), (calendar.id(),));
                let zone: Id = send(calendar.id(), sel!("timeZone"), ());
                let _: () = send(v, sel!("setTimeZone:"), (zone,));
            }
            _ => {}
        }
        set_value(v, control);
        Strong::own(v)
    }
}

unsafe fn set_value(v: Id, control: &Native<&str>) {
    // SAFETY: the control is the kind `control` says, on the main thread.
    unsafe {
        match *control {
            Native::Switch { on, enabled, .. } => {
                let _: () = send(v, sel!("setState:"), (on as isize,));
                let _: () = send(v, sel!("setEnabled:"), (enabled,));
            }
            Native::Slider { value, min, max, step, enabled } => {
                let (value, min, max) = slider_range(value, min, max);
                let _: () = send(v, sel!("setMinValue:"), (min as f64,));
                let _: () = send(v, sel!("setMaxValue:"), (max as f64,));
                let marks = if step > 0.0 { (((max - min) / step).round() as isize + 1).min(1000) } else { 0 };
                let shown: isize = send(v, sel!("numberOfTickMarks"), ());
                if shown != marks {
                    let _: () = send(v, sel!("setNumberOfTickMarks:"), (marks,));
                    let _: () = send(v, sel!("setAllowsTickMarkValuesOnly:"), (marks > 0,));
                }
                let _: () = send(v, sel!("setDoubleValue:"), (value as f64,));
                let _: () = send(v, sel!("setEnabled:"), (enabled,));
            }
            Native::Button { title, on, kind, enabled } => {
                let _: () = send(v, sel!("setTitle:"), (nsstring(title),));
                let _: () = send(v, sel!("setState:"), (on as isize,));
                let _: () = send(v, sel!("setEnabled:"), (enabled,));
                if kind == ButtonKind::Default {
                    let _: () = send(v, sel!("setKeyEquivalent:"), (nsstring("\r"),));
                }
            }
            Native::Popup { items, selected, enabled, .. } => {
                let menu: Id = send(v, sel!("menu"), ());
                let _: () = send(menu, sel!("removeAllItems"), ());
                let mut row = 0isize;
                for line in items.lines() {
                    if line.starts_with(SEPARATOR) {
                        let _: () = send(menu, sel!("addItem:"), (class!("NSMenuItem").send::<_, Id>(sel!("separatorItem"), ()),));
                        continue;
                    }
                    let header = line.starts_with(HEADER);
                    let (title, symbol) = popup_row(line);
                    let item: Id = send(menu, sel!("addItemWithTitle:action:keyEquivalent:"), (nsstring(title), NIL, nsstring("")));
                    if !symbol.is_empty() {
                        let _: () = send(item, sel!("setImage:"), (symbol_image(symbol),));
                    }
                    let _: () = send(item, sel!("setEnabled:"), (!header,));
                    let _: () = send(item, sel!("setTag:"), (if header { -1 } else { row },));
                    row += usize::from(!header) as isize;
                }
                let chosen: bool = send(v, sel!("selectItemWithTag:"), (selected as isize,));
                if !chosen {
                    let _: () = send(v, sel!("selectItem:"), (NIL,));
                }
                let _: () = send(v, sel!("setEnabled:"), (enabled,));
            }
            Native::Field { text, .. } | Native::SecureField { text } | Native::Search { text, .. } => {
                let shown = string_from(send(v, sel!("stringValue"), ()));
                if shown != *text {
                    let _: () = send(v, sel!("setStringValue:"), (nsstring(text),));
                }
                if let Native::Field { enabled, .. } = *control {
                    let _: () = send(v, sel!("setEnabled:"), (enabled,));
                }
            }
            Native::Segmented { items, selected } | Native::TabBar { items, selected } => {
                let tabs = matches!(control, Native::TabBar { .. });
                let count = items.lines().count() as isize;
                if send::<_, isize>(v, sel!("segmentCount"), ()) != count {
                    let _: () = send(v, sel!("setSegmentCount:"), (count,));
                }
                for (i, line) in items.lines().enumerate() {
                    let i = i as isize;
                    let (title, symbol) = if tabs { tab_row(line) } else { (line, "") };
                    let shown = string_from(send(v, sel!("labelForSegment:"), (i,)));
                    if shown != title {
                        let _: () = send(v, sel!("setLabel:forSegment:"), (nsstring(title), i));
                    }
                    if tabs {
                        let image = if symbol.is_empty() { NIL } else { symbol_image(symbol) };
                        let _: () = send(v, sel!("setImage:forSegment:"), (image, i));
                        let _: () = send(v, sel!("setImageScaling:forSegment:"), (IMAGE_SCALE_DOWN, i));
                        let _: () = send(v, sel!("setWidth:forSegment:"), (0.0f64, i));
                    }
                }
                if tabs {
                    if send::<_, isize>(v, sel!("selectedSegment"), ()) != selected as isize {
                        let _: () = send(v, sel!("setSelectedSegment:"), (selected as isize,));
                    }
                } else {
                    for i in 0..count {
                        let _: () = send(v, sel!("setSelected:forSegment:"), (i == selected as isize, i));
                    }
                }
            }
            Native::Spinner => {}
            Native::Progress { value } => {
                let _: () = send(v, sel!("setDoubleValue:"), (value.clamp(0.0, 1.0) as f64,));
            }
            Native::Stepper { value, min, max, step } => {
                let (min, max) = if max >= min { (min, max) } else { (max, min) };
                let _: () = send(v, sel!("setMinValue:"), (min as f64,));
                let _: () = send(v, sel!("setMaxValue:"), (max as f64,));
                let _: () = send(v, sel!("setIncrement:"), (step.abs().max(f32::EPSILON) as f64,));
                let _: () = send(v, sel!("setDoubleValue:"), (value.clamp(min, max) as f64,));
            }
            Native::DatePicker { date } => {
                let _: () = send(v, sel!("setDateValue:"), (date_from(Date::parse(date).unwrap_or(Date::FALLBACK)),));
            }
            Native::ColorWell { color } => {
                let rgb: Id = send(
                    class!("NSColor").0,
                    sel!("colorWithSRGBRed:green:blue:alpha:"),
                    (color.r as f64, color.g as f64, color.b as f64, color.a as f64),
                );
                let _: () = send(v, sel!("setColor:"), (rgb,));
            }
            Native::Glass { radius, sidebar } => {
                // SAFETY: a runtime class lookup, on the main thread; nil when this macOS has no glass view.
                let glass = crate::sys::objc::objc_getClass(c"NSGlassEffectView".as_ptr());
                if !glass.is_null() && send::<_, bool>(v, sel!("isKindOfClass:"), (glass,)) {
                    let shown: f64 = send(v, sel!("cornerRadius"), ());
                    if shown != radius as f64 {
                        let _: () = send(v, sel!("setCornerRadius:"), (radius as f64,));
                    }
                    if sidebar {
                        style_sidebar_glass(v);
                    }
                } else {
                    let _: () = send(v, sel!("setWantsLayer:"), (true,));
                    let material = if sidebar { MATERIAL_SIDEBAR } else { MATERIAL_UNDER_WINDOW };
                    let _: () = send(v, sel!("setMaterial:"), (material,));
                    let _: () = send(v, sel!("setBlendingMode:"), (BLENDING_BEHIND_WINDOW,));
                    let layer: Id = send(v, sel!("layer"), ());
                    let shown: f64 = send(layer, sel!("cornerRadius"), ());
                    if shown != radius as f64 {
                        let _: () = send(layer, sel!("setCornerRadius:"), (radius as f64,));
                    }
                }
            }
            Native::View(_) => {}
        }
    }
}

/// `NSButtonType` and `NSBezelStyle` values: switch (a checkbox), radio, momentary push in; rounded.
const BUTTON_SWITCH: usize = 3;
const BUTTON_RADIO: usize = 4;
const BUTTON_MOMENTARY_PUSH_IN: usize = 7;
const BEZEL_ROUNDED: isize = 1;
const TEXT_FIELD_ROUNDED: isize = 1;
const FOCUS_RING_NONE: isize = 1;
/// `NSTextAlignmentRight`: 2 on Apple silicon and 1 on x86_64.
#[cfg(target_arch = "aarch64")]
const TEXT_ALIGNMENT_RIGHT: isize = 2;
#[cfg(target_arch = "x86_64")]
const TEXT_ALIGNMENT_RIGHT: isize = 1;
/// `NSSegmentStyleRounded`, `NSSegmentSwitchTrackingSelectOne`, `NSProgressIndicatorStyleSpinning`, `NSControlSizeSmall`.
const SEGMENT_ROUNDED: isize = 1;
const TRACKING_SELECT_ONE: usize = 1;
const PROGRESS_SPINNING: usize = 1;
const CONTROL_SIZE_SMALL: usize = 1;
/// `NSControlSizeMini`: a system switch in a row.
const CONTROL_SIZE_MINI: usize = 2;
/// `NSControlSizeLarge`: a search field at the large control size.
const CONTROL_SIZE_LARGE: usize = 3;
/// `NSProgressIndicatorStyleBar`, `NSDatePickerStyleTextFieldAndStepper`, `NSDatePickerElementFlagYearMonthDay`.
const PROGRESS_BAR: usize = 0;
const DATE_STYLE_TEXT_AND_STEPPER: usize = 0;
const DATE_ELEMENTS_YEAR_MONTH_DAY: usize = 0x00e0;
/// `NSVisualEffectMaterialUnderWindowBackground`, `NSVisualEffectMaterialSidebar` and `NSVisualEffectBlendingModeBehindWindow`.
const MATERIAL_UNDER_WINDOW: isize = 18;
const MATERIAL_SIDEBAR: isize = 7;
const BLENDING_BEHIND_WINDOW: isize = 0;
/// The glass variant `NSSplitViewController` gives its sidebar, and the one that follows the window's appearance.
const GLASS_SIDEBAR: isize = 17;
const GLASS_NOT_ADAPTIVE: isize = 1;
/// `NSImageScaleProportionallyDown`, and the tag that marks a segmented control as a tab bar: no
/// `ButtonKind` uses a negative one.
const IMAGE_SCALE_DOWN: usize = 3;
const TAB_BAR_TAG: isize = -1;

/// The `NSImage` of SF Symbol `symbol`, or nil where the system has none.
fn symbol_image(symbol: &str) -> Id {
    // SAFETY: an NSImage class method, on the main thread; nil for an unknown symbol.
    unsafe { class!("NSImage").send(sel!("imageWithSystemSymbolName:accessibilityDescription:"), (nsstring(symbol), NIL)) }
}

/// The view a `native::glass(..)` draws with: AppKit's Liquid Glass where the system has it (macOS 26),
/// else the material a translucent sidebar is drawn in, its corners rounded on its layer. Its `hitTest:`
/// is nil, so the mouse goes through it to the Coffee content drawn over it.
fn glass_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    Class(cached(&CLASS, || {
        extern "C" fn hit_test(_: Id, _: Sel, _: CGPoint) -> Id {
            NIL
        }
        let superclass = crate::sys::objc::class_named(c"NSGlassEffectView").map_or_else(|| class!("NSVisualEffectView"), Class);
        register(c"CoffeeGlass", superclass, &[
            (c"hitTest:", hit_test as *const c_void, c"@@:{CGPoint=dd}"),
        ]).0 as usize
    }))
}

/// A zero-size Liquid Glass view whose content overflows it, so a large search field inside has the
/// sidebar glass's look without the glass drawing anything itself. Its `hitTest:` asks the field,
/// as AppKit would never descend into a zero-size view.
fn field_glass_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    Class(cached(&CLASS, || {
        extern "C" fn hit_test(this: Id, _: Sel, p: CGPoint) -> Id {
            // SAFETY: `contentView`, `subviews`, `count`, `objectAtIndex:`, `superview`,
            // `convertPoint:fromView:` and `hitTest:` on live views, on the main thread.
            unsafe {
                let content: Id = send(this, sel!("contentView"), ());
                if content == NIL {
                    return NIL;
                }
                let subs: Id = send(content, sel!("subviews"), ());
                if send::<_, usize>(subs, sel!("count"), ()) == 0 {
                    return NIL;
                }
                let field: Id = send(subs, sel!("objectAtIndex:"), (0usize,));
                let parent: Id = send(this, sel!("superview"), ());
                let at: CGPoint = send(content, sel!("convertPoint:fromView:"), (p, parent));
                send(field, sel!("hitTest:"), (at,))
            }
        }
        register(c"CoffeeFieldGlass", class!("NSGlassEffectView"), &[
            (c"hitTest:", hit_test as *const c_void, c"@@:{CGPoint=dd}"),
        ]).0 as usize
    }))
}

/// Every action receiver and field delegate is a process-lifetime NSObject instance with one method.
#[inline(never)]
fn receiver(name: &CStr, selector: &CStr, action: *const c_void, types: &CStr) -> usize {
    register(name, class!("NSObject"), &[(selector, action, types)]).alloc_init() as usize
}

/// The delegate of a stepping field: ↑ and ↓ in its editor send the app a step of ±1, ±10 with ⇧, with the text as it stands.
fn stepper() -> Id {
    static STEPPER: OnceLock<usize> = OnceLock::new();
    cached(&STEPPER, || {
        extern "C" fn on_command(_: Id, _: Sel, control: Id, editor: Id, command: Sel) -> bool {
            let step = if command == sel!("moveUp:") {
                1.0
            } else if command == sel!("moveDown:") {
                -1.0
            } else if command == sel!("moveUpAndModifySelection:") {
                10.0
            } else if command == sel!("moveDownAndModifySelection:") {
                -10.0
            } else {
                return false;
            };
            // SAFETY: the field editor's `string`, on the main thread.
            let text = unsafe { string_from(send(editor, sel!("string"), ())) };
            send_change(control, step, &text);
            true
        }
        receiver(c"CoffeeFieldStepper", c"control:textView:doCommandBySelector:", on_command as *const c_void, c"B@:@@:")
    })
}

/// The delegate of a large search field: ↓ leaves the field for the app's results, with the text as it stands.
fn search_arrows() -> Id {
    static ARROWS: OnceLock<usize> = OnceLock::new();
    *ARROWS.get_or_init(|| {
        extern "C" fn on_command(_: Id, _: Sel, control: Id, editor: Id, command: Sel) -> bool {
            if command != sel!("moveDown:") {
                return false;
            }
            // SAFETY: the field editor's `string`, on the main thread.
            let text = unsafe { string_from(send(editor, sel!("string"), ())) };
            send_change(control, -1.0, &text);
            true
        }
        let cls: Class = ClassBuilder::new(c"CoffeeSearchArrows", class!("NSObject")).method(sel!("control:textView:doCommandBySelector:"), on_command as *const c_void, c"B@:@@:").register();
        cls.alloc_init() as usize
    }) as Id
}

/// The delegate of a password field and of a text field in a row: every keystroke and paste sends
/// its text as it changes, not only when the edit ends.
fn field_changes() -> Id {
    static DELEGATE: OnceLock<usize> = OnceLock::new();
    *DELEGATE.get_or_init(|| {
        extern "C" fn on_change(_: Id, _: Sel, note: Id) {
            // SAFETY: AppKit hands us the notification of the live field that changed, on the main thread.
            let (control, text) = unsafe {
                let control: Id = send(note, sel!("object"), ());
                (control, string_from(send(control, sel!("stringValue"), ())))
            };
            send_change(control, 0.0, &text);
        }
        let cls: Class = ClassBuilder::new(c"CoffeeFieldChanges", class!("NSObject"))
            .method(sel!("controlTextDidChange:"), on_change as *const c_void, c"v@:@")
            .register();
        cls.alloc_init() as usize
    }) as Id
}

fn target() -> Id {
    static TARGET: OnceLock<usize> = OnceLock::new();
    cached(&TARGET, || {
        extern "C" fn on_action(_: Id, _: Sel, sender: Id) {
            // SAFETY: AppKit hands us the live control that fired, on the main thread.
            let (value, text) = unsafe {
                let is = |class: Class| -> bool { send(sender, sel!("isKindOfClass:"), (class.0,)) };
                if is(class!("NSTextField")) {
                    (0.0, string_from(send(sender, sel!("stringValue"), ())))
                } else if is(class!("NSSegmentedControl")) {
                    let chosen = send::<_, isize>(sender, sel!("selectedSegment"), ());
                    let title = if send::<_, isize>(sender, sel!("tag"), ()) == TAB_BAR_TAG && chosen >= 0 {
                        string_from(send(sender, sel!("labelForSegment:"), (chosen,)))
                    } else {
                        String::new()
                    };
                    (chosen as f32, title)
                } else if is(class!("NSPopUpButton")) {
                    (send::<_, isize>(send::<_, Id>(sender, sel!("selectedItem"), ()), sel!("tag"), ()) as f32, String::new())
                } else if is(class!("NSButton")) && [ButtonKind::Push as isize, ButtonKind::Default as isize].contains(&send::<_, isize>(sender, sel!("tag"), ())) {
                    (1.0, String::new())
                } else if is(class!("NSSwitch")) || is(class!("NSButton")) {
                    (send::<_, isize>(sender, sel!("state"), ()) as f32, String::new())
                } else if is(class!("NSColorWell")) {
                    (0.0, color_hex(send(sender, sel!("color"), ())))
                } else if is(class!("NSDatePicker")) {
                    (0.0, date_of(send(sender, sel!("dateValue"), ())).text())
                } else {
                    (send::<_, f64>(sender, sel!("doubleValue"), ()) as f32, String::new())
                }
            };
            send_change(sender, value, &text);
        }
        receiver(c"CoffeeNativeTarget", c"coffeeNative:", on_action as *const c_void, c"v@:@")
    })
}

/// The `"#rrggbbaa"` `color` (an NSColor) names, read in sRGB; empty for a colour that has none, such
/// as a pattern, which the app's value then stands.
fn color_hex(color: Id) -> String {
    // SAFETY: NSColorSpace and the messages an NSColor documents, on the main thread; a conversion
    // to sRGB answers nil for a colour that isn't one.
    unsafe {
        if color == NIL {
            return String::new();
        }
        let space: Id = class!("NSColorSpace").send(sel!("sRGBColorSpace"), ());
        let rgb: Id = send(color, sel!("colorUsingColorSpace:"), (space,));
        if rgb == NIL {
            return String::new();
        }
        let (mut r, mut g, mut b, mut a) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        let _: () = send(rgb, sel!("getRed:green:blue:alpha:"), (&mut r as *mut f64, &mut g as *mut f64, &mut b as *mut f64, &mut a as *mut f64));
        crate::style::Color { r: r as f32, g: g as f32, b: b as f32, a: a as f32 }.to_hex()
    }
}

extern "C" fn flipped(_: Id, _: Sel) -> bool {
    true
}

/// A flipped view that isn't there for the mouse where nothing's in it, so clicks on its empty
/// area reach whatever's under it.
fn clip_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    Class(cached(&CLASS, || {
        extern "C" fn hit_test(this: Id, _: Sel, p: CGPoint) -> Id {
            // SAFETY: `[super hitTest:]`, on the main thread.
            let hit: Id = unsafe { send_super(this, class!("NSView"), sel!("hitTest:"), (p,)) };
            if hit == this { NIL } else { hit }
        }
        register(c"CoffeeClip", class!("NSView"), &[
            (c"isFlipped", flipped as *const c_void, c"B@:"),
            (c"hitTest:", hit_test as *const c_void, c"@@:{CGPoint=dd}"),
        ]).0 as usize
    }))
}

/// The container under the Metal view, a kind of `CoffeeClip`. Nothing in it ever gets the mouse.
fn below_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    Class(cached(&CLASS, || {
        extern "C" fn hit_test(_: Id, _: Sel, _: CGPoint) -> Id {
            NIL
        }
        register(c"CoffeeBelow", clip_class(), &[
            (c"hitTest:", hit_test as *const c_void, c"@@:{CGPoint=dd}"),
        ]).0 as usize
    }))
}

/// Both ends of the Tab loop: it takes first responder only to hand it to the Metal view.
fn terminus_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    Class(cached(&CLASS, || {
        extern "C" fn accepts(_: Id, _: Sel) -> bool {
            true
        }
        extern "C" fn become_first(this: Id, _: Sel) -> bool {
            // SAFETY: a message with the documented types, on the main thread.
            unsafe {
                let _: () = send(this, sel!("performSelector:withObject:afterDelay:"), (sel!("coffeeHandOff"), NIL, 0.0f64));
            }
            true
        }
        extern "C" fn hand_off(this: Id, _: Sel) {
            // SAFETY: instance messages on live views, on the main thread. The terminus is in the
            // container that's in the Metal view.
            unsafe {
                let window: Id = send(this, sel!("window"), ());
                if window == NIL {
                    return;
                }
                let first: Id = send(window, sel!("firstResponder"), ());
                if first == this {
                    let container: Id = send(this, sel!("superview"), ());
                    let metal: Id = send(container, sel!("superview"), ());
                    let _: bool = send(window, sel!("makeFirstResponder:"), (metal,));
                }
            }
        }
        register(c"CoffeeTerminus", class!("NSView"), &[
            (c"acceptsFirstResponder", accepts as *const c_void, c"B@:"),
            (c"becomeFirstResponder", become_first as *const c_void, c"B@:"),
            (c"coffeeHandOff", hand_off as *const c_void, c"v@:"),
        ]).0 as usize
    }))
}

/// Sends a real click at `p` (Metal view points) through the window, so AppKit tracks it as its
/// own: the mouse-up goes in the queue for the control's tracking loop to find.
pub(crate) fn real_click(window: Id, metal: Id, p: crate::geom::Point, clicks: u32) {
    // SAFETY: class and instance messages with the documented types, on the main thread.
    unsafe {
        let at: CGPoint = send(metal, sel!("convertPoint:toView:"), (CGPoint { x: p.x as f64, y: p.y as f64 }, NIL));
        let number: isize = send(window, sel!("windowNumber"), ());
        let event = |kind: usize, count: u32| -> Id {
            class!("NSEvent").send(
                sel!("mouseEventWithType:location:modifierFlags:timestamp:windowNumber:context:eventNumber:clickCount:pressure:"),
                (kind, at, 0usize, crate::sys::media_time(), number, NIL, 0isize, count as isize, 1.0f32),
            )
        };
        let app: Id = class!("NSApplication").send(sel!("sharedApplication"), ());
        for n in 1..=clicks {
            let _: () = send(app, sel!("postEvent:atStart:"), (event(2, n), false));
            let _: () = send(window, sel!("sendEvent:"), (event(1, n),));
        }
    }
}

/// A step of a real drag: what the hand on the mouse does.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Press {
    Down,
    Drag,
    Up,
}

/// One step of a real drag at `p` (Metal view points), as AppKit sees a hand on the mouse: every
/// step through the event queue, as hardware's arrive, so local event monitors see the press, a
/// control tracking it in its own loop finds the rest there, and AppKit routes the drags to the
/// view that took the press (one sent straight to the window doesn't move a sidebar grip).
pub(crate) fn real_press(window: Id, metal: Id, p: crate::geom::Point, press: Press) {
    // SAFETY: class and instance messages with the documented types, on the main thread.
    let at: CGPoint = unsafe { send(metal, sel!("convertPoint:toView:"), (CGPoint { x: p.x as f64, y: p.y as f64 }, NIL)) };
    post_event(mouse_event(window, at, press));
}

/// A real mouse event at `at` (`window`'s points), with the pointer moved there first, so a view
/// reading `NSEvent.mouseLocation` as it tracks, or a menu tracking the pointer, finds it where the
/// event says, as with a hand on the mouse.
pub(crate) fn mouse_event(window: Id, at: CGPoint, press: Press) -> Id {
    // SAFETY: class and instance messages with the documented types, on the main thread.
    unsafe {
        let number: isize = send(window, sel!("windowNumber"), ());
        let screen: CGPoint = send(window, sel!("convertPointToScreen:"), (at,));
        let screens: Id = class!("NSScreen").send(sel!("screens"), ());
        let main: Id = send(screens, sel!("firstObject"), ());
        let frame: crate::sys::CGRect = send(main, sel!("frame"), ());
        let display = CGPoint { x: screen.x, y: frame.size.height - screen.y };
        if let Err(e) = crate::sys::cg::warp_cursor(display) {
            eprintln!("coffee: CGWarpMouseCursorPosition failed (CGError {e}); a view reading NSEvent.mouseLocation won't see the pointer move");
        }
        let kind: usize = match press {
            Press::Down => 1,
            Press::Up => 2,
            Press::Drag => 6,
        };
        class!("NSEvent").send(
            sel!("mouseEventWithType:location:modifierFlags:timestamp:windowNumber:context:eventNumber:clickCount:pressure:"),
            (kind, at, 0usize, crate::sys::media_time(), number, NIL, 0isize, 1isize, if press == Press::Up { 0.0f32 } else { 1.0 }),
        )
    }
}

/// Puts `event` at the back of the app's queue, for whatever loop is taking events to find.
pub(crate) fn post_event(event: Id) {
    // SAFETY: as in `mouse_event`.
    unsafe {
        let app: Id = class!("NSApplication").send(sel!("sharedApplication"), ());
        let _: () = send(app, sel!("postEvent:atStart:"), (event, false));
    }
}

/// Where the pointer is, in global display points, for `coffee drag` to put it back after.
pub(crate) fn pointer() -> CGPoint {
    crate::sys::cg::cursor_location()
}

/// Puts the pointer back at `global` (display points) after a real drag, and says where that is
/// in Metal view points if it's over the view, for Coffee's hover to follow; the warp sends no
/// event of its own.
pub(crate) fn restore_pointer(window: Id, metal: Id, global: CGPoint) -> Option<crate::geom::Point> {
    if let Err(e) = crate::sys::cg::warp_cursor(global) {
        eprintln!("coffee drag: CGWarpMouseCursorPosition failed (CGError {e}); the pointer stays where the drag left it");
    }
    // SAFETY: class and instance messages with the documented types, on the main thread.
    unsafe {
        let screens: Id = class!("NSScreen").send(sel!("screens"), ());
        let main: Id = send(screens, sel!("firstObject"), ());
        let frame: crate::sys::CGRect = send(main, sel!("frame"), ());
        let screen = CGPoint { x: global.x, y: frame.size.height - global.y };
        let in_window: CGPoint = send(window, sel!("convertPointFromScreen:"), (screen,));
        let p: CGPoint = send(metal, sel!("convertPoint:fromView:"), (in_window, NIL));
        let bounds: crate::sys::CGRect = send(metal, sel!("bounds"), ());
        let inside = p.x >= 0.0 && p.y >= 0.0 && p.x < bounds.size.width && p.y < bounds.size.height;
        inside.then_some(crate::geom::Point { x: p.x as f32, y: p.y as f32 })
    }
}

/// Sends a real click at `p` (Metal view points) to the sheet attached to the view's window, if
/// one is and `p` lands on it: AppKit puts sheets in windows of their own, over the window, and
/// only they take clicks while they're up. False if there's no sheet there.
pub(crate) fn real_click_sheet(metal: Id, p: crate::geom::Point, clicks: u32) -> bool {
    // SAFETY: as in `real_click`; the sheet is the window's own, alive while attached.
    unsafe {
        let window: Id = send(metal, sel!("window"), ());
        if window == NIL {
            return false;
        }
        let sheet: Id = send(window, sel!("attachedSheet"), ());
        if sheet == NIL {
            return false;
        }
        let in_window: CGPoint = send(metal, sel!("convertPoint:toView:"), (CGPoint { x: p.x as f64, y: p.y as f64 }, NIL));
        let on_screen: CGPoint = send(window, sel!("convertPointToScreen:"), (in_window,));
        let frame = frame_of(sheet);
        let inside = on_screen.x >= frame.origin.x
            && on_screen.x < frame.origin.x + frame.size.width
            && on_screen.y >= frame.origin.y
            && on_screen.y < frame.origin.y + frame.size.height;
        if !inside {
            return false;
        }
        let at: CGPoint = send(sheet, sel!("convertPointFromScreen:"), (on_screen,));
        let number: isize = send(sheet, sel!("windowNumber"), ());
        let event = |kind: usize, count: u32| -> Id {
            class!("NSEvent").send(
                sel!("mouseEventWithType:location:modifierFlags:timestamp:windowNumber:context:eventNumber:clickCount:pressure:"),
                (kind, at, 0usize, crate::sys::media_time(), number, NIL, 0isize, count as isize, 1.0f32),
            )
        };
        let app: Id = class!("NSApplication").send(sel!("sharedApplication"), ());
        for n in 1..=clicks {
            let _: () = send(app, sel!("postEvent:atStart:"), (event(2, n), false));
            let _: () = send(sheet, sel!("sendEvent:"), (event(1, n),));
        }
        true
    }
}

/// Sends a real key press to the window's first responder.
pub(crate) fn real_key(window: Id, key: &str, text: &str, mods: crate::event::Mods) {
    let (code, mut chars) = key_code(key, text);
    if key == "tab" && mods.shift {
        chars = "\u{19}";
    }
    let mut flags = 0usize;
    for (on, bit) in [(mods.shift, 17), (mods.ctrl, 18), (mods.alt, 19), (mods.cmd, 20)] {
        if on {
            flags |= 1 << bit;
        }
    }
    key_events(Some(window), flags, code, chars);
}

/// A real key press and release (`key` named as in a chord) put at the back of the app's queue, for
/// whatever loop is taking events, such as a menu's while it tracks, to find.
pub(crate) fn post_key(key: &str, text: &str) {
    let (code, chars) = key_code(key, text);
    key_events(None, 0, code, chars);
}

fn key_events(window: Option<Id>, flags: usize, code: u16, chars: &str) {
    // SAFETY: as in `real_click`.
    unsafe {
        let number = window.map_or(0isize, |w| send(w, sel!("windowNumber"), ()));
        let chars = nsstring(chars);
        for kind in [10usize, 11] {
            let e: Id = class!("NSEvent").send(
                sel!("keyEventWithType:location:modifierFlags:timestamp:windowNumber:context:characters:charactersIgnoringModifiers:isARepeat:keyCode:"),
                (kind, CGPoint::default(), flags, crate::sys::media_time(), number, NIL, chars, chars, false, code),
            );
            if let Some(w) = window {
                let _: () = send(w, sel!("sendEvent:"), (e,));
            } else {
                post_event(e);
            }
        }
    }
}

/// The virtual key code and characters of a named key, the reverse of `platform::key_name`.
fn key_code<'a>(key: &'a str, text: &'a str) -> (u16, &'a str) {
    match key {
        "enter" => (0x24, "\r"),
        "tab" => (0x30, "\t"),
        "space" => (0x31, " "),
        "backspace" => (0x33, "\u{7f}"),
        "delete" => (0x75, "\u{f728}"),
        "escape" => (0x35, "\u{1b}"),
        "left" => (0x7b, "\u{f702}"),
        "right" => (0x7c, "\u{f703}"),
        "down" => (0x7d, "\u{f701}"),
        "up" => (0x7e, "\u{f700}"),
        _ => (0, if text.is_empty() { key } else { text }),
    }
}
}

#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "ios")]
#[path = "native_ios.rs"]
mod ios_impl;

#[cfg(target_os = "ios")]
pub use ios_impl::*;
