//! Accessibility: VoiceOver sees the painted nodes as nested accessibility elements. Roles, ids and
//! values come from what a node is or says (`.ax(..)`, `.ax_id(..)`, `.label(..)`), and an element
//! nests in the nearest painted ancestor that is one. On a Mac a native control is AppKit's own element,
//! listed where its node is painted. Built only when assistive tech asks, or when `coffee a11y` reads the tree.
//!
//! macOS builds `NSAccessibilityElement`s; iOS builds `UIAccessibilityElement`s and hands them to the
//! window's view as its `accessibilityElements`, since UIKit has no delegate to ask.

use std::borrow::Cow;

use crate::app::Cx;
use crate::geom::Rect;
use crate::node::{HandlerKind, Hit, ImageSrc, Kind, Role, NONE};

/// What assistive tech is told about one node.
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) struct A11yNode<'a> {
    pub id: u64,
    /// The element this one nests in: an index into the same list, always before this one. None for
    /// an element that sits directly in the view.
    pub parent: Option<usize>,
    pub role: &'static str,
    pub subrole: &'static str,
    /// Only a label assembled from multiple children needs a buffer of its own.
    pub label: Cow<'a, str>,
    pub identifier: &'a str,
    pub value: Option<&'a str>,
    /// `value` is a number (a checkbox's 1, a slider's position), not text.
    pub number: bool,
    pub level: Option<i32>,
    pub selected: Option<bool>,
    pub disabled: bool,
    /// Whether this Coffee text field has the keyboard; None for anything that isn't one, and for an
    /// input that ignores the pointer, which nobody can type into.
    pub focused: Option<bool>,
    /// The node's tooltip, empty for none.
    pub help: &'a str,
    pub selectable: bool,
    #[cfg(target_os = "macos")]
    pub custom: Vec<&'a str>,
    /// A press selects this element or clicks it.
    pub pressable: bool,
    /// It can be raised and lowered: the node has an `on_adjust`.
    pub adjustable: bool,
    /// It has a context menu: the node or one around it has an `on_right_click`.
    pub menu: bool,
    /// AppKit's own element stands for it, and `label`, `value`, `identifier` and `help` are only what
    /// the app says about it, for that element to say too.
    pub native: bool,
    pub rect: Rect,
}

/// What a frame node adds to the tree being built, passed down to its children.
#[derive(Clone, Copy, Default)]
struct Below {
    /// One-based element index, or zero for the view. There are at most as many
    /// elements as frame nodes, whose indices fit in a u32.
    element: u32,
    /// Inside a control, whose text and pictures are its label.
    control: bool,
    /// Left out by `.ax_hidden()` above.
    hidden: bool,
    /// An `on_right_click` at or above this node.
    menu: bool,
}

impl Cx {
    /// AX, hot snapshots and the hot inspector all read nodes from a painted
    /// frame. Share the tree/serial check and compact kind decoding.
    #[inline(never)]
    pub(crate) fn painted_data(&self, window: usize, n: &crate::input::FrameNode) -> Option<(&crate::node::Tree, &crate::node::NodeData, Kind)> {
        let tree = self.tree_of(window, n)?;
        let data = &tree.nodes[n.idx() as usize];
        Some((tree, data, data.kind(tree)))
    }

    /// Emit in paint order, so AppKit can link each element without first
    /// storing a second, Rust-side tree. UIKit collects the nodes for reuse.
    #[cold]
    fn a11y_nodes<'a>(&'a self, window: usize, mut emit: impl FnMut(A11yNode<'a>)) {
        let Some(w) = self.windows.get(window) else { return };
        let nodes = &w.input.nodes;
        let mut emitted = 0;
        #[cfg(target_os = "macos")]
        let keyboard = w.active_field.filter(|_| crate::platform::native::holds_keys(w.platform.view.id()));
        #[cfg(not(target_os = "macos"))]
        let keyboard = w.active_field;
        let mut below = vec![Below::default(); nodes.len()];
        for (i, n) in nodes.iter().enumerate() {
            let parent = nodes.parent_at(i as u32);
            let inherited = if parent == NONE { Below::default() } else { below[parent as usize] };
            let here = &mut below[i];
            *here = inherited;
            if inherited.hidden {
                continue;
            }
            let Some((tree, d, kind)) = self.painted_data(window, n) else { continue };
            let ax = tree.ax(d);
            if ax.hidden {
                here.hidden = true;
                continue;
            }
            here.menu |= tree.has_handler(n.idx(), HandlerKind::RightClick);
            let native = cfg!(target_os = "macos") && matches!(kind, Kind::Native(_)) && !matches!(kind, Kind::Native(crate::platform::native::Native::Glass { .. }));
            let clickable = tree.has_handler(n.idx(), HandlerKind::Click);
            let label = ax_str(tree, ax.label);
            #[cfg(target_os = "ios")]
            if crate::platform::embedded() && let Kind::Native(control) = kind {
                let view = match control {
                    crate::platform::native::Native::View(view) => Some(view),
                    _ => None,
                };
                self.windows[window].native.name_control(n.id, view, label, ax_str(tree, ax.id));
                continue;
            }
            let role = match tree.role(n.idx()) {
                Role::Auto if clickable && !matches!(kind, Kind::Input { .. }) => Role::Button,
                role => role,
            };
            let says = !label.is_empty() || ax.value.is_some() || ax.id.len > 0 || !ax.subrole.is_empty() || ax.level.is_some() || ax.selected.is_some();
            let (name, text) = match kind {
                _ if native => ("AXUnknown", None),
                Kind::Text(s) if role == Role::StaticText => (role.name(), Some(s)),
                _ if role != Role::Auto => (role.name(), None),
                Kind::Text(s) if !inherited.control => ("AXStaticText", Some(s)),
                Kind::Input { value, .. } => ("AXTextField", Some(value)),
                Kind::Image(ImageSrc::Path(_) | ImageSrc::Symbol(_)) if !label.is_empty() && !inherited.control => ("AXImage", None),
                Kind::Items { .. } => ("AXList", None),
                _ if !inherited.control && says => ("AXGroup", None),
                _ => continue,
            };
            if name.is_empty() {
                continue;
            }
            let control = !native && role.is_control();
            let secure = matches!(kind, Kind::Native(crate::platform::native::Native::SecureField { .. }));
            let label = if !label.is_empty() || native {
                Cow::Borrowed(label)
            } else if let (Kind::Text(s), None) = (kind, text) {
                Cow::Borrowed(ax_str(tree, s))
            } else if control && !secure {
                self.text_under(window, i as u32, nodes)
            } else if let Kind::Input { placeholder, .. } = kind {
                Cow::Borrowed(ax_str(tree, placeholder))
            } else {
                Cow::Borrowed("")
            };
            let value = if secure { None } else { ax.value.or(text).map(|v| ax_str(tree, v)) };
            let reachable = !ax.disabled && !n.rect.intersect(nodes.clip(n)).is_empty();
            let selectable = cfg!(target_os = "macos") && reachable && ax.selected.is_some() && tree.has_handler(n.idx(), HandlerKind::AxSelect);
            #[cfg(target_os = "macos")]
            let mut custom = Vec::new();
            #[cfg(target_os = "macos")]
            if reachable && !native {
                for h in crate::input::handlers(tree, n.idx()) {
                    let h = &tree.handlers[h as usize];
                    if h.kind == HandlerKind::AxAction {
                        custom.push(tree.str(h.chord));
                    }
                }
                custom.reverse();
            }
            emit(A11yNode {
                id: n.id,
                parent: (inherited.element as usize).checked_sub(1),
                role: name,
                subrole: ax.subrole,
                label,
                identifier: ax_str(tree, ax.id),
                number: ax.value.is_some() && role.has_number_value(),
                value,
                level: ax.level,
                selected: ax.selected,
                disabled: ax.disabled,
                focused: (matches!(kind, Kind::Input { .. }) && (n.hit() != Hit::Pass || keyboard == Some(n.id))).then(|| keyboard == Some(n.id)),
                help: ax_str(tree, ax.tooltip),
                selectable,
                #[cfg(target_os = "macos")]
                custom,
                pressable: selectable || (clickable && (!cfg!(target_os = "macos") || reachable)),
                adjustable: tree.has_handler(n.idx(), HandlerKind::Adjust),
                menu: here.menu,
                native,
                rect: n.rect,
            });
            emitted += 1;
            if !native {
                here.element = emitted;
            }
            here.control |= control;
        }
    }

    /// All text painted inside node `fi`, joined with spaces.
    #[inline(never)]
    fn text_under(&self, window: usize, fi: u32, nodes: &crate::input::FrameList) -> Cow<'_, str> {
        let mut i = fi as usize + 1;
        join_label(std::iter::from_fn(move || self.next_label_part(window, nodes, fi, &mut i)))
    }

    #[inline(never)]
    fn next_label_part(&self, window: usize, nodes: &crate::input::FrameList, fi: u32, i: &mut usize) -> Option<&str> {
        let frames = nodes.as_slice();
        while let Some(n) = frames.get(*i) {
            let parent = nodes.parent_at(*i as u32);
            if parent == NONE || parent < fi {
                break;
            }
            *i += 1;
            if let Some((tree, _, Kind::Text(s))) = self.painted_data(window, n) {
                return Some(ax_str(tree, s));
            }
        }
        None
    }

    /// `coffee a11y [--local]`: the window's accessibility tree as an external tool would read it, one
    /// element a line, children indented. Frames are in screen points from the top-left of the display,
    /// or with `local` from the window's own top-left, which doesn't move with the window.
    #[cold]
    pub(crate) fn inspect_a11y(&mut self, window: usize, local: bool) -> String {
        inspect_a11y(self, window, local)
    }

    /// `coffee a11y press ID`: presses the element with accessibility identifier `ident` the way
    /// VoiceOver's press action does; the click lands once this command lets go of the `Cx`.
    #[cold]
    pub(crate) fn inspect_a11y_press(&mut self, window: usize, ident: &str) -> String {
        inspect_a11y_press(self, window, ident)
    }

    #[cfg(target_os = "macos")]
    fn a11y_custom(&mut self, window: usize, id: u64, name: &str) {
        let Some(w) = self.windows.get(window) else { return };
        let Some(fi) = w.input.find(id) else { return };
        let n = w.input.nodes.node_at(fi);
        let Some((tree, d, _)) = self.painted_data(window, &n) else { return };
        if !tree.ax(d).disabled && !n.rect.intersect(w.input.nodes.clip(&n)).is_empty() {
            self.fire(window, fi, HandlerKind::AxAction, name, &crate::event::Event::default());
        }
    }

    /// A selection request is not a mouse gesture, even when it came from AXPress.
    #[cfg(target_os = "macos")]
    fn a11y_select(&mut self, window: usize, id: u64, selected: bool) {
        let Some(w) = self.windows.get(window) else { return };
        let Some(fi) = w.input.find(id) else { return };
        let n = w.input.nodes.node_at(fi);
        let Some((tree, d, _)) = self.painted_data(window, &n) else { return };
        let ax = tree.ax(d);
        if ax.selected.is_some() && !ax.disabled && !n.rect.intersect(w.input.nodes.clip(&n)).is_empty() {
            self.fire(window, fi, HandlerKind::AxSelect, "", &crate::event::Event { value: if selected { 1. } else { 0. }, ..Default::default() });
        }
    }

    /// Presses that element, not a child, sibling or scroll bar covering its centre.
    #[cfg(target_os = "macos")]
    pub(crate) fn a11y_press(&mut self, window: usize, id: u64) {
        let Some(w) = self.windows.get(window) else { return };
        let Some(fi) = w.input.find(id) else { return };
        let n = w.input.nodes.node_at(fi);
        let Some((tree, d, kind)) = self.painted_data(window, &n) else { return };
        let r = n.rect.intersect(w.input.nodes.clip(&n));
        if r.is_empty() || tree.ax(d).disabled || !tree.has_handler(n.idx(), HandlerKind::Click) {
            return;
        }
        let focus = matches!(kind, Kind::Input { .. }).then_some(id);
        let path: Vec<u32> = w.input.ancestors(fi).collect();
        let p = crate::geom::Point { x: r.x + r.w / 2.0, y: r.y + r.h / 2.0 };
        crate::platform::native::take_first_responder(w.platform.view.id());
        self.set_mods(crate::event::Mods::default());
        self.set_focus(window, focus);
        let pointer = self.windows[window].input.pointer.replace(p);
        let e = crate::event::Event { window_pos: p, clicks: 1, ..Default::default() };
        for i in path {
            self.fire(window, i, HandlerKind::Press, "", &e);
        }
        if let Some(i) = self.windows.get(window).and_then(|w| w.input.find(id)) {
            self.fire(window, i, HandlerKind::Click, "", &e);
        }
        if let Some(w) = self.windows.get_mut(window) {
            w.input.pointer = pointer;
        }
    }

    #[cfg(target_os = "ios")]
    pub(crate) fn a11y_press(&mut self, window: usize, id: u64) {
        let Some(fi) = self.windows.get(window).and_then(|w| w.input.find(id)) else { return };
        let r = self.windows[window].input.nodes.node_at(fi).rect;
        let p = crate::geom::Point { x: r.x + r.w / 2.0, y: r.y + r.h / 2.0 };
        let mods = crate::event::Mods::default();
        self.on_mouse_down(window, p, crate::platform::MouseButton::Left, 1, mods);
        self.on_mouse_up(window, p, crate::platform::MouseButton::Left, mods);
    }

    /// Whether Coffee's text field `id` in `window` has the keyboard: it is the active field, and the
    /// Metal view holds the keys rather than a hosted native field.
    #[cfg(target_os = "macos")]
    pub(crate) fn a11y_has_keyboard(&self, window: usize, id: u64) -> bool {
        self.windows.get(window).is_some_and(|w| w.active_field == Some(id) && crate::platform::native::holds_keys(w.platform.view.id()))
    }

    /// Gives the node with id `id` the keyboard as VoiceOver's "move focus here" does; a field that
    /// already has it is left as it is, so its text isn't selected again.
    #[cfg(target_os = "macos")]
    pub(crate) fn a11y_focus(&mut self, window: usize, id: u64) {
        let Some(w) = self.windows.get(window) else { return };
        if w.input.find(id).is_none() || self.a11y_has_keyboard(window, id) {
            return;
        }
        self.focus_id(window, id, None);
    }

    /// Takes the keyboard from node `id` if it has it, as VoiceOver's "move focus away" does.
    #[cfg(target_os = "macos")]
    pub(crate) fn a11y_blur(&mut self, window: usize, id: u64) {
        if self.a11y_has_keyboard(window, id) {
            self.set_focus(window, None);
        }
    }

    /// Raises (`by` 1.0) or lowers (-1.0) the node with id `id` as VoiceOver's "increment" and
    /// "decrement" actions do.
    #[cfg(target_os = "macos")]
    pub(crate) fn a11y_adjust(&mut self, window: usize, id: u64, by: f32) {
        let Some(fi) = self.windows.get(window).and_then(|w| w.input.find(id)) else { return };
        self.fire(window, fi, HandlerKind::Adjust, "", &crate::event::Event { value: by, ..Default::default() });
    }

    /// Opens the context menu of the node with id `id` as VoiceOver's "show menu" action does: a right
    /// click at its centre, given to its own `on_right_click` or the nearest one around it whatever is
    /// painted over it.
    #[cfg(target_os = "macos")]
    pub(crate) fn a11y_show_menu(&mut self, window: usize, id: u64) {
        let Some(w) = self.windows.get(window) else { return };
        let Some(fi) = w.input.find(id) else { return };
        let path: Vec<u32> = w.input.ancestors(fi).collect();
        let r = w.input.nodes.node_at(fi).rect;
        let p = crate::geom::Point { x: r.x + r.w / 2.0, y: r.y + r.h / 2.0 };
        crate::platform::native::take_first_responder(w.platform.view.id());
        self.set_mods(crate::event::Mods::default());
        let pointer = self.windows[window].input.pointer.replace(p);
        let e = crate::event::Event { window_pos: p, clicks: 1, ..Default::default() };
        for i in path {
            if self.fire(window, i, HandlerKind::RightClick, "", &e) > 0 {
                break;
            }
        }
        if let Some(w) = self.windows.get_mut(window) {
            w.input.pointer = pointer;
        }
    }

    /// Whether the node with id `id` is painted in `window` and its tree is still there to read.
    #[cfg(target_os = "macos")]
    fn a11y_reads(&self, window: usize, id: u64) -> bool {
        self.windows.get(window).is_some_and(|w| w.input.find(id).is_some_and(|fi| self.tree_of(window, &w.input.nodes.node_at(fi)).is_some()))
    }
}

#[inline(never)]
fn ax_str(tree: &crate::node::Tree, s: crate::node::Str) -> &str {
    tree.str(s)
}

/// Size the label exactly, with one allocation and no intermediate strings.
/// An empty text child still counts for the separators, as with slice::join.
fn join_label<'a>(mut parts: impl Iterator<Item = &'a str> + Clone) -> Cow<'a, str> {
    let Some(first) = parts.next() else { return Cow::Borrowed("") };
    let Some(second) = parts.next() else { return Cow::Borrowed(first) };
    let bytes = first.len() + 1 + second.len() + parts.clone().map(|s| 1 + s.len()).sum::<usize>();
    let mut label = String::with_capacity(bytes);
    label.push_str(first);
    let mut next = Some(second);
    while let Some(part) = next {
        label.push(' ');
        label.push_str(part);
        next = parts.next();
    }
    Cow::Owned(label)
}

#[cfg(target_os = "macos")]
mod appkit {
    use super::*;
    use crate::platform::native::{HostedView, NativeHost, Words};
    use crate::sys::objc::{self, send, Class, ClassBuilder, Id, Sel, Strong, NIL};
    use crate::sys::{nsstring, string_from, CGPoint, CGRect};
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::collections::hash_map::Entry;
    use std::ffi::c_void;
    use std::fmt::Write;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicPtr, Ordering};

    #[inline(never)]
    fn selector(slot: &AtomicPtr<c_void>, name_nul: &'static str) -> Sel {
        let mut p = slot.load(Ordering::Relaxed);
        if p.is_null() {
            p = objc::intern_sel(name_nul);
            slot.store(p, Ordering::Relaxed);
        }
        Sel(p)
    }

    #[inline(never)]
    fn cached_class(slot: &AtomicPtr<c_void>, name_nul: &'static str) -> Class {
        let mut p = slot.load(Ordering::Relaxed);
        if p.is_null() {
            p = objc::lookup_class(name_nul);
            slot.store(p, Ordering::Relaxed);
        }
        Class(p)
    }

    macro_rules! ax_class {
        ($name:literal) => {{
            static CACHE: AtomicPtr<c_void> = AtomicPtr::new(NIL);
            cached_class(&CACHE, concat!($name, "\0"))
        }};
    }

    macro_rules! ax_sel {
        ($name:literal) => {{
            static CACHE: AtomicPtr<c_void> = AtomicPtr::new(NIL);
            selector(&CACHE, concat!($name, "\0"))
        }};
    }

    pub(crate) fn inspect_a11y(cx: &mut Cx, window: usize, local: bool) -> String {
        inspect(cx, window, local, None)
    }

    pub(crate) fn inspect_a11y_press(cx: &mut Cx, window: usize, ident: &str) -> String {
        inspect(cx, window, false, Some(ident))
    }

    /// Build once with the Cx in hand. AppKit asks the view for its elements
    /// while the app is busy and gets the very same tree the inspector walks.
    #[inline(never)]
    fn inspect(cx: &mut Cx, window: usize, local: bool, ident: Option<&str>) -> String {
        let Some(w) = cx.windows.get(window) else { return "error: no window\n".into() };
        let (ns_window, view) = (w.platform.window.id(), w.platform.view.id());
        let mut out = String::new();
        let pressed = objc::autoreleasepool(|| {
            let top = children(cx, window, view);
            // SAFETY: the window's own objects and the accessibility messages AppKit documents, on the
            // main thread; the elements are autoreleased into this pool.
            unsafe {
                let mut walk = Walk { top, view, height: 0.0, origin: (0.0, 0.0), out: &mut out };
                if ident.is_none() {
                    walk.height = main_screen_height();
                    if local {
                        walk.origin = top_left(send(ns_window, ax_sel!("frame"), ()), walk.height);
                    }
                    let title = string_from(send(ns_window, ax_sel!("title"), ()));
                    let _ = writeln!(walk.out, "window {title:?}");
                }
                walk.visit(ns_window, 0, ident)
            }
        });
        let Some(ident) = ident else { return out };
        match pressed {
            Some(true) => format!("pressed {ident}\n"),
            Some(false) => format!("error: {ident} has no press action; give its node an `on_click`\n"),
            None => format!("error: no element has the accessibility identifier {ident:?}; `coffee a11y` lists them\n"),
        }
    }

    /// AppKit tells VoiceOver about an edited field itself, so there is no notification to post.
    pub(crate) fn value_changed(_cx: &mut Cx, _window: usize, _id: u64) {}

    /// Drops the window's kept elements, clearing each element's parent first.
    pub(crate) fn window_closed(window: usize) {
        let Some(built) = CACHE.with_borrow_mut(|c| c.remove(&window)) else { return };
        // SAFETY: the window's live elements on the main thread.
        for (_, el) in built.elements.iter().flatten() {
            let _: () = unsafe { send(el.id(), ax_sel!("setAccessibilityParent:"), (NIL,)) };
        }
    }

const NODE_ID: &std::ffi::CStr = c"coffeeNode";
const WINDOW: &std::ffi::CStr = c"coffeeWindow";
const ACTIONS: &std::ffi::CStr = c"coffeeActions";
const FOCUSED: &std::ffi::CStr = c"coffeeFocused";

/// What an element can do, as bits: an action for each `accessibilityPerform` method a class has,
/// and a Coffee text field's own focus methods.
const PRESS: u8 = 1;
const ADJUST: u8 = 2;
const MENU: u8 = 4;
/// A Coffee text field, which can have the keyboard.
const FIELD: u8 = 8;
const SELECT: u8 = 16;
const CUSTOM: u8 = 32;

/// What `n` is and can do, as bits: the actions it offers, and whether it is a Coffee text field.
fn actions(n: &A11yNode) -> u8 {
    n.pressable as u8 * PRESS + n.adjustable as u8 * ADJUST + n.menu as u8 * MENU + n.focused.is_some() as u8 * FIELD + n.selectable as u8 * SELECT
        + !n.custom.is_empty() as u8 * CUSTOM
}

/// What an element's node, actions and properties that can't be taken back are; one that differs is a new element.
type ElementKey = (u64, u8, bool, bool);

/// A window's elements, one a node, with none where AppKit's own stands for it.
type Elements = Vec<Option<(ElementKey, Strong)>>;

thread_local! {
    static CACHE: RefCell<HashMap<usize, Built>> = RefCell::default();
}

/// AX often asks for the same hierarchy repeatedly, including on hit tests: what a window's kept
/// elements were built from, so an unchanged window answers with them as they are.
#[derive(Clone, Copy, PartialEq)]
struct Snapshot {
    view: Id,
    ns_window: Id,
    paint: u64,
    in_window: CGPoint,
    on_screen: CGPoint,
    /// The field with the keyboard, which can move without a paint.
    keyboard: Option<u64>,
}

impl Snapshot {
    fn current(cx: &Cx, window: usize, view: Id, ns_window: Id) -> Option<Self> {
        let w = &cx.windows[window];
        let nodes = &w.input.nodes;
        if ns_window == NIL || !nodes.as_slice().chunk_by(|a, b| a.tree() == b.tree()).all(|run| cx.tree_of(window, &run[0]).is_some()) {
            return None;
        }
        let keyboard = w.active_field.filter(|_| crate::platform::native::holds_keys(view));
        // SAFETY: live AppKit objects on the main thread. CoffeeView is flipped. Without
        // rotation or scaling the two translations determine every screen rect. Either can
        // change without painting, e.g. when the window moves or the view is reparented.
        unsafe {
            if send::<_, bool>(view, ax_sel!("isRotatedOrScaledFromBase"), ()) {
                return None;
            }
            let in_window = send(view, ax_sel!("convertPoint:toView:"), (CGPoint::default(), NIL));
            let on_screen = send(ns_window, ax_sel!("convertPointToScreen:"), (CGPoint::default(),));
            Some(Self { view, ns_window, paint: cx.paint_pass, in_window, on_screen, keyboard })
        }
    }
}

/// What AppKit reports for a hosted view, which can change between paints.
struct Reported {
    view: HostedView,
    elements: Strong,
}

impl Reported {
    fn of(view: HostedView) -> Self {
        // SAFETY: AppKit's own answer for a live hosted view, on the main thread; the array is retained.
        unsafe {
            let one: Id = ax_class!("NSArray").send(ax_sel!("arrayWithObject:"), (view.view.id(),));
            Self { view, elements: Strong::retain(crate::sys::NSAccessibilityUnignoredChildren(one)) }
        }
    }

    fn same(&self, other: &Self) -> bool {
        let (a, b) = (&self.view, &other.view);
        a.node == b.node && a.showing == b.showing && a.view.id() == b.view.id()
            // SAFETY: two live NSArrays, on the main thread.
            && unsafe { send::<_, bool>(self.elements.id(), ax_sel!("isEqualToArray:"), (other.elements.id(),)) }
    }
}

/// A window's elements, kept from query to query, and what they were built from.
struct Built {
    /// None if they can't be answered with again.
    snapshot: Option<Snapshot>,
    hosted: Vec<Reported>,
    elements: Elements,
    /// The NSArray of the ones directly in the view.
    top: Strong,
}

/// The autoreleased NSArray of the view's top-level accessibility elements, each holding the
/// ones nested in it, hosted AppKit views' among them where their nodes are painted.
pub(crate) fn children(cx: &mut Cx, window: usize, view: Id) -> Id {
    cx.paint_for_a11y(window);
    // SAFETY: AppKit calls with live objects on the main thread. On a hit, extend the array's
    // lifetime through the caller's pool as on a fresh build, even if another query replaces it.
    unsafe {
        let ns_window: Id = send(view, ax_sel!("window"), ());
        let snapshot = Snapshot::current(cx, window, view, ns_window);
        let native = &cx.windows[window].native;
        let hosted: Vec<Reported> = if native.is_empty() { Vec::new() } else { native.views().into_iter().map(Reported::of).collect() };
        let unchanged = |b: &&Built| {
            snapshot.is_some() && b.snapshot == snapshot && b.hosted.len() == hosted.len() && b.hosted.iter().zip(&hosted).all(|(a, b)| a.same(b))
        };
        if let Some(top) = CACHE.with_borrow(|c| c.get(&window).filter(unchanged).map(|b| b.top.clone())) {
            return send(objc::objc_retain(top.id()), ax_sel!("autorelease"), ());
        }
        let previous = CACHE.with_borrow_mut(|c| c.remove(&window));
        let (top, built) = build(cx, window, view, ns_window, snapshot, hosted, previous);
        crate::platform::keep_elements(view, top);
        CACHE.with_borrow_mut(|c| c.insert(window, built));
        top
    }
}

/// The element in the cached elements of `window` whose FOCUSED ivar is set, else nil: for AppKit
/// when the app is busy and the elements can't be built now. Only elements with the FIELD action
/// can have it set.
pub(crate) fn focused_while_busy(window: usize) -> Id {
    CACHE.with_borrow(|c| {
        let Some(built) = c.get(&window) else { return NIL };
        built.elements.iter().flatten().find(|(_, el)| objc::ivar_get(el.id(), FOCUSED) != NIL).map_or(NIL, |(_, el)| el.id())
    })
}

/// The element that has the keyboard in `window`, or nil: the window has no active field with the
/// keyboard, or its elements aren't built. Builds the window's elements first so the element's value
/// and frame are current.
pub(crate) fn focused(cx: &mut Cx, window: usize, view: Id) -> Id {
    let Some(id) = cx.windows.get(window).and_then(|w| w.active_field) else { return NIL };
    if !cx.a11y_has_keyboard(window, id) {
        return NIL;
    }
    children(cx, window, view);
    focused_while_busy(window)
}

/// Tells assistive tech that keyboard focus moved to node `id` in `window`. Elements exist only once
/// assistive tech has read the window, so without it a focus move costs one lookup.
pub(crate) fn focus_moved(window: usize, id: u64) {
    if !CACHE.with_borrow(|c| c.contains_key(&window)) {
        return;
    }
    crate::task::post(move |cx| {
        if !cx.a11y_has_keyboard(window, id) {
            return;
        }
        let Some(view) = cx.windows.get(window).map(|w| w.platform.view.id()) else { return };
        crate::sys::objc::autoreleasepool(|| {
            let el = focused(cx, window, view);
            if el != NIL {
                // SAFETY: AppKit's notification function and notification name, with a live element
                // of this window, on the main thread.
                unsafe {
                    crate::sys::NSAccessibilityPostNotification(el, crate::sys::NSAccessibilityFocusedUIElementChangedNotification);
                }
            }
        });
    });
}

/// Appends what AppKit reports for a hosted view, if it's showing, to the NSMutableArray `array` (nil for
/// nowhere), and has it say `words` too. A view that reports several elements, or none, has no one
/// element to say them.
unsafe fn add_hosted(host: &NativeHost, hosted: &Reported, words: Words, array: Id) {
    unsafe {
        let reported = hosted.elements.id();
        let count: usize = send(reported, ax_sel!("count"), ());
        let only: Id = if count == 1 { send(reported, ax_sel!("objectAtIndex:"), (0usize,)) } else { NIL };
        host.say(hosted.view.view.id(), only, words);
        if hosted.view.showing {
            let _: () = send(array, ax_sel!("addObjectsFromArray:"), (reported,));
        }
    }
}

/// The window's elements as it is now, each node's the one it had in `previous`, and their
/// autoreleased top-level array.
unsafe fn build(cx: &Cx, window: usize, view: Id, ns_window: Id, snapshot: Option<Snapshot>, hosted: Vec<Reported>, previous: Option<Built>) -> (Id, Built) {
    // SAFETY: AppKit calls with live objects on the main thread; each element is made with +1 and held
    // by the cache, linked into its parent's array, and released with the node.
    unsafe {
        let (_old_top, old) = previous.map_or_else(Default::default, |b| (Some(b.top), b.elements));
        let mut pool: HashMap<ElementKey, Strong> = HashMap::with_capacity(old.len());
        let mut gone: Vec<Strong> = Vec::new();
        for (key, el) in old.into_iter().flatten() {
            match pool.entry(key) {
                Entry::Vacant(at) => {
                    at.insert(el);
                }
                Entry::Occupied(_) => gone.push(el),
            }
        }
        let host = &cx.windows[window].native;
        let by_node: HashMap<u64, usize> = hosted.iter().enumerate().map(|(i, h)| (h.view.node, i)).collect();
        let mut listed = vec![false; hosted.len()];
        let mut names = Names::default();
        let top = child_array();
        let count = cx.windows[window].input.nodes.len();
        let mut elements: Elements = Vec::with_capacity(count);
        let mut kids: Vec<Id> = Vec::with_capacity(count);
        cx.a11y_nodes(window, |n| {
            let (parent, array) = match n.parent.and_then(|p| Some((p, elements[p].as_ref()?.1.id()))) {
                None => (NIL, top),
                Some((p, el)) => {
                    if kids[p] == NIL {
                        kids[p] = child_array();
                    }
                    (el, kids[p])
                }
            };
            kids.push(NIL);
            if n.native {
                elements.push(None);
                if let Some(&h) = by_node.get(&n.id) {
                    listed[h] = true;
                    let texts = [n.label.into_owned(), n.value.unwrap_or_default().to_string(), n.identifier.to_string(), n.help.to_string()];
                    add_hosted(host, &hosted[h], Words { texts, parent: parent as usize }, array);
                }
                return;
            }
            let key = (n.id, actions(&n), n.selected.is_some(), n.level.is_some());
            let kept = pool.remove(&key);
            let fresh = kept.is_none();
            let el = kept.unwrap_or_else(|| Strong::own(new_element(&n, window)));
            apply_element(el.id(), &n, view, ns_window, fresh, &mut names);
            let _: () = send(el.id(), ax_sel!("setAccessibilityParent:"), (if parent == NIL { view } else { parent },));
            let _: () = send(array, ax_sel!("addObject:"), (el.id(),));
            elements.push(Some((key, el)));
        });
        for (h, _) in hosted.iter().zip(&listed).filter(|(_, listed)| !**listed) {
            let array = if cx.a11y_reads(window, h.view.node) { NIL } else { top };
            add_hosted(host, h, Words::default(), array);
        }
        for (el, array) in elements.iter().zip(&kids) {
            if let Some((_, el)) = el {
                let _: () = send(el.id(), ax_sel!("setAccessibilityChildren:"), (*array,));
            }
        }
        gone.extend(pool.into_values());
        for el in &gone {
            let _: () = send(el.id(), ax_sel!("setAccessibilityParent:"), (NIL,));
        }
        (top, Built { snapshot, hosted, elements, top: Strong::retain(top) })
    }
}

/// Roles repeat from row to row. Keep only a handful, for this build's pool; even
/// arbitrary Role::Other names cannot grow the table or outlive the query.
#[derive(Default)]
struct Names {
    slots: [(&'static str, Id); 8],
    next: usize,
}

impl Names {
    fn get(&mut self, name: &'static str) -> Id {
        if let Some((_, id)) = self.slots.iter().find(|(key, _)| *key == name) {
            return *id;
        }
        let id = nsstring(name);
        self.slots[self.next] = (name, id);
        self.next = (self.next + 1) % self.slots.len();
        id
    }
}

#[inline(never)]
unsafe fn child_array() -> Id {
    unsafe { ax_class!("NSMutableArray").send(ax_sel!("array"), ()) }
}

/// Sets a text of `el`, empty for none, which a `fresh` one starts with.
#[inline(never)]
unsafe fn set_text(el: Id, setter: Sel, text: &str, fresh: bool) {
    if !text.is_empty() || !fresh {
        let value = if text.is_empty() { NIL } else { nsstring(text) };
        let _: () = unsafe { send(el, setter, (value,)) };
    }
}

/// One new element, +1, for `n`.
unsafe fn new_element(n: &A11yNode, window: usize) -> Id {
    let el = element_class(actions(n)).alloc_init();
    objc::ivar_set(el, NODE_ID, n.id as *mut c_void);
    objc::ivar_set(el, WINDOW, window as *mut c_void);
    objc::ivar_set(el, ACTIONS, actions(n) as usize as *mut c_void);
    el
}

/// Writes all of `n` to `el`, clearing properties `n` doesn't have unless `el` is `fresh`; its frame is
/// in screen coordinates.
#[inline(never)]
unsafe fn apply_element(el: Id, n: &A11yNode, view: Id, ns_window: Id, fresh: bool, names: &mut Names) {
    // SAFETY: the element, view, window and cached role strings are all live within this
    // synchronous query on the main thread.
    unsafe {
        let _: () = send(el, ax_sel!("setAccessibilityRole:"), (names.get(n.role),));
        if !n.subrole.is_empty() {
            let _: () = send(el, ax_sel!("setAccessibilitySubrole:"), (names.get(n.subrole),));
        } else if !fresh {
            let _: () = send(el, ax_sel!("setAccessibilitySubrole:"), (NIL,));
        }
        set_text(el, ax_sel!("setAccessibilityLabel:"), &n.label, fresh);
        set_text(el, ax_sel!("setAccessibilityIdentifier:"), n.identifier, fresh);
        set_text(el, ax_sel!("setAccessibilityHelp:"), n.help, fresh);
        if n.value.is_some() || !fresh {
            let value = match n.value {
                Some(v) if n.number && let Ok(x) = v.parse::<f64>() => ax_class!("NSNumber").send(ax_sel!("numberWithDouble:"), (x,)),
                Some(v) => nsstring(v),
                None => NIL,
            };
            let _: () = objc::send_super(el, ax_class!("NSAccessibilityElement"), ax_sel!("setAccessibilityValue:"), (value,));
        }
        if let Some(level) = n.level {
            let _: () = send(el, ax_sel!("setAccessibilityDisclosureLevel:"), (level as isize,));
        }
        if let Some(on) = n.selected {
            let _: () = objc::send_super(el, ax_class!("NSAccessibilityElement"), ax_sel!("setAccessibilitySelected:"), (on,));
        }
        if !n.custom.is_empty() {
            let array = child_array();
            for name in &n.custom {
                let obj: Id = ax_class!("NSAccessibilityCustomAction").send(ax_sel!("alloc"), ());
                let action = Strong::own(send(obj, ax_sel!("initWithName:target:selector:"), (nsstring(name), el, ax_sel!("coffeePerformAction:"))));
                let _: () = send(array, ax_sel!("addObject:"), (action.id(),));
            }
            let _: () = send(el, ax_sel!("setAccessibilityCustomActions:"), (array,));
        }
        objc::ivar_set(el, FOCUSED, (n.focused == Some(true)) as usize as *mut c_void);
        let _: () = send(el, sel!("setAccessibilityEnabled:"), (!n.disabled,));
        let local = CGRect::new(n.rect.x as f64, n.rect.y as f64, n.rect.w as f64, n.rect.h as f64);
        let in_window: CGRect = send(view, ax_sel!("convertRect:toView:"), (local, NIL));
        let on_screen: CGRect = send(ns_window, ax_sel!("convertRectToScreen:"), (in_window,));
        let _: () = send(el, ax_sel!("setAccessibilityFrame:"), (on_screen,));
    }
}

/// Whether the screen point `p` is in `frame`, both in AppKit's screen points.
fn contains(frame: CGRect, p: CGPoint) -> bool {
    p.x >= frame.origin.x && p.x < frame.origin.x + frame.size.width && p.y >= frame.origin.y && p.y < frame.origin.y + frame.size.height
}

/// The deepest element under screen point `p` among `elements` (an NSArray, later ones in front), or
/// nil if none is there.
pub(crate) unsafe fn hit_in(elements: Id, p: CGPoint) -> Id {
    unsafe {
        if elements == NIL {
            return NIL;
        }
        let count: usize = send(elements, ax_sel!("count"), ());
        for i in (0..count).rev() {
            let el: Id = send(elements, ax_sel!("objectAtIndex:"), (i,));
            let frame: CGRect = send(el, ax_sel!("accessibilityFrame"), ());
            if contains(frame, p) {
                let deeper: Id = send(el, ax_sel!("accessibilityHitTest:"), (p,));
                return if deeper == NIL { el } else { deeper };
            }
        }
        NIL
    }
}

/// The class of an element with exactly `actions`: AppKit offers an action for each `accessibilityPerform`
/// method a class has, and a text field's element can report and set keyboard focus, so each set of
/// bits is a class of its own, made when first needed.
fn element_class(actions: u8) -> Class {
    static CLASSES: [OnceLock<usize>; 64] = [const { OnceLock::new() }; 64];
    extern "C" fn hit(this: Id, _: Sel, p: CGPoint) -> Id {
        // SAFETY: an element of ours and its children, on the main thread.
        let deeper = unsafe { hit_in(send(this, sel!("accessibilityChildren"), ()), p) };
        if deeper == NIL { this } else { deeper }
    }
    extern "C" fn names(this: Id, _: Sel) -> Id {
        let actions = objc::ivar_get(this, ACTIONS) as usize as u8;
        let all = [(PRESS, "AXPress"), (ADJUST, "AXIncrement"), (ADJUST, "AXDecrement"), (MENU, "AXShowMenu")];
        action_names(&all.iter().filter(|(bit, _)| actions & bit != 0).map(|(_, name)| *name).collect::<Vec<_>>())
    }
    /// Runs `f` with the element's window and node once the `Cx` is free.
    fn act(this: Id, f: fn(&mut Cx, usize, u64)) -> bool {
        let id = objc::ivar_get(this, NODE_ID) as u64;
        let window = objc::ivar_get(this, WINDOW) as usize;
        crate::task::with_cx(move |cx| f(cx, window, id));
        true
    }
    extern "C" fn press(this: Id, _: Sel) -> bool {
        act(this, Cx::a11y_press)
    }
    extern "C" fn select(this: Id, _: Sel) -> bool {
        act(this, |cx, window, id| cx.a11y_select(window, id, true))
    }
    extern "C" fn set_selected(this: Id, _: Sel, on: bool) {
        if on {
            act(this, |cx, window, id| cx.a11y_select(window, id, true));
        } else {
            act(this, |cx, window, id| cx.a11y_select(window, id, false));
        }
    }
    extern "C" fn custom(this: Id, _: Sel, action: Id) -> bool {
        let id = objc::ivar_get(this, NODE_ID) as u64;
        let window = objc::ivar_get(this, WINDOW) as usize;
        // SAFETY: AppKit sends the live NSAccessibilityCustomAction to its weak target.
        let name = unsafe { string_from(send(action, sel!("name"), ())) };
        crate::task::with_cx(move |cx| cx.a11y_custom(window, id, &name));
        true
    }
    extern "C" fn increment(this: Id, _: Sel) -> bool {
        act(this, |cx, window, id| cx.a11y_adjust(window, id, 1.0))
    }
    extern "C" fn decrement(this: Id, _: Sel) -> bool {
        act(this, |cx, window, id| cx.a11y_adjust(window, id, -1.0))
    }
    extern "C" fn show_menu(this: Id, _: Sel) -> bool {
        act(this, Cx::a11y_show_menu)
    }
    extern "C" fn is_focused(this: Id, _: Sel) -> bool {
        let id = objc::ivar_get(this, NODE_ID) as u64;
        let window = objc::ivar_get(this, WINDOW) as usize;
        crate::task::try_with_cx(|cx| cx.a11y_has_keyboard(window, id))
            .unwrap_or_else(|| objc::ivar_get(this, FOCUSED) != NIL)
    }
    extern "C" fn set_focused(this: Id, _: Sel, on: bool) {
        if on {
            act(this, Cx::a11y_focus);
        } else {
            act(this, Cx::a11y_blur);
        }
    }
    extern "C" fn set_value(this: Id, _: Sel, value: Id) {
        // SAFETY: an element of ours, its ivars, and an argument from AppKit, on the main thread.
        unsafe {
            if value != NIL && send::<_, bool>(value, sel!("isKindOfClass:"), (class!("NSString").0,)) {
                let id = objc::ivar_get(this, NODE_ID) as u64;
                let window = objc::ivar_get(this, WINDOW) as usize;
                let text = string_from(value);
                crate::task::with_cx(move |cx| cx.a11y_set_text(window, id, &text));
            }
        }
    }
    Class(*CLASSES[actions as usize].get_or_init(|| {
        let name = std::ffi::CString::new(format!("CoffeeA11yElement{actions}")).expect("no NUL in a class name");
        let mut class = ClassBuilder::new(&name, class!("NSAccessibilityElement"))
            .ivar_ptr(NODE_ID)
            .ivar_ptr(WINDOW)
            .ivar_ptr(ACTIONS)
            .ivar_ptr(FOCUSED)
            .method(sel!("accessibilityHitTest:"), hit as *const c_void, c"@@:{CGPoint=dd}");
        if actions & (PRESS | ADJUST | MENU) != 0 {
            class = class.method(sel!("accessibilityActionNames"), names as *const c_void, c"@@:");
        }
        if actions & FIELD != 0 {
            class = class
                .method(sel!("isAccessibilityFocused"), is_focused as *const c_void, c"B@:")
                .method(sel!("setAccessibilityFocused:"), set_focused as *const c_void, c"v@:B")
                .method(sel!("setAccessibilityValue:"), set_value as *const c_void, c"v@:@");
        }
        if actions & CUSTOM != 0 {
            class = class.method(sel!("coffeePerformAction:"), custom as *const c_void, c"B@:@");
        }
        if actions & SELECT != 0 {
            class = class
                .method(sel!("setAccessibilitySelected:"), set_selected as *const c_void, c"v@:B")
                .method(sel!("accessibilityPerformPress"), select as *const c_void, c"B@:");
        } else if actions & PRESS != 0 {
            class = class.method(sel!("accessibilityPerformPress"), press as *const c_void, c"B@:");
        }
        if actions & ADJUST != 0 {
            class = class
                .method(sel!("accessibilityPerformIncrement"), increment as *const c_void, c"B@:")
                .method(sel!("accessibilityPerformDecrement"), decrement as *const c_void, c"B@:");
        }
        if actions & MENU != 0 {
            class = class.method(sel!("accessibilityPerformShowMenu"), show_menu as *const c_void, c"B@:");
        }
        class.register().0 as usize
    }) as Id)
}

/// An autoreleased NSArray of `names`.
fn action_names(names: &[&str]) -> Id {
    let names: Vec<Id> = names.iter().map(|n| nsstring(n)).collect();
    // SAFETY: an NSArray class method that copies `names.len()` live strings, on the main thread.
    unsafe { class!("NSArray").send(sel!("arrayWithObjects:count:"), (names.as_ptr(), names.len())) }
}

/// The display does not change during a synchronous inspector walk.
unsafe fn main_screen_height() -> f64 {
    unsafe {
        let screens: Id = ax_class!("NSScreen").send(ax_sel!("screens"), ());
        let main: Id = send(screens, ax_sel!("firstObject"), ());
        if main == NIL { 0.0 } else { send::<_, CGRect>(main, ax_sel!("frame"), ()).size.height }
    }
}

/// A rect's top-left in screen points from the top-left of the main display.
fn top_left(frame: CGRect, height: f64) -> (f64, f64) {
    (frame.origin.x, height - (frame.origin.y + frame.size.height))
}

/// `coffee a11y`'s walk over any accessibility object: ours, AppKit's window parts, hosted views'.
struct Walk<'a> {
    /// The same tree we handed AppKit for callbacks while the inspector holds the Cx.
    top: Id,
    view: Id,
    height: f64,
    /// Subtracted from every frame's top-left, so a window's tree reads the same wherever it is.
    origin: (f64, f64),
    out: &'a mut String,
}

#[inline(never)]
unsafe fn has(el: Id, getter: Sel) -> bool {
    unsafe { send(el, ax_sel!("respondsToSelector:"), (getter,)) }
}

/// Optional, object-valued accessibility attributes of hosted and Coffee elements.
#[inline(never)]
unsafe fn attribute(el: Id, getter: Sel) -> Id {
    unsafe { if has(el, getter) { send(el, getter, ()) } else { NIL } }
}

#[inline(never)]
unsafe fn offers(el: Id, name: &str) -> bool {
    unsafe {
        let names = attribute(el, ax_sel!("accessibilityActionNames"));
        names != NIL && send::<_, bool>(names, ax_sel!("containsObject:"), (nsstring(name),))
    }
}

impl Walk<'_> {
    /// With an identifier, press the first matching object and stop. Otherwise print
    /// the whole tree; the window itself is the header `inspect_a11y` already wrote.
    unsafe fn visit(&mut self, el: Id, indent: usize, ident: Option<&str>) -> Option<bool> {
        unsafe {
            if let Some(ident) = ident {
                let id = attribute(el, ax_sel!("accessibilityIdentifier"));
                if id != NIL && string_from(id) == ident {
                    return Some(offers(el, "AXPress") && send::<_, bool>(el, ax_sel!("accessibilityPerformPress"), ()));
                }
            } else if indent != 0 {
                self.line(el, indent);
            }
            let kids = if el == self.view { self.top } else { attribute(el, ax_sel!("accessibilityChildren")) };
            if kids != NIL {
                let count: usize = send(kids, ax_sel!("count"), ());
                for i in 0..count {
                    let child = send(kids, ax_sel!("objectAtIndex:"), (i,));
                    if let Some(pressed) = self.visit(child, indent + 1, ident) {
                        return Some(pressed);
                    }
                }
            }
            None
        }
    }

    /// One element: role/subrole, label, id=, value=, spoken=, help=, level=, selected, press, menu, then
    /// size and place.
    /// AppKit's own parts answer only some of these, so each is asked for only if it's there.
    unsafe fn line(&mut self, el: Id, indent: usize) {
        unsafe {
            let text = |getter: Sel| string_from(attribute(el, getter));
            let role = text(ax_sel!("accessibilityRole"));
            let subrole = text(ax_sel!("accessibilitySubrole"));
            let mut label = text(ax_sel!("accessibilityLabel"));
            if label.is_empty() {
                label = text(ax_sel!("accessibilityTitle"));
            }
            let id = text(ax_sel!("accessibilityIdentifier"));
            let is_secure = subrole == "AXSecureTextField" || send::<_, bool>(el, ax_sel!("isKindOfClass:"), (ax_class!("NSSecureTextField").0,));
            let value = if is_secure { NIL } else { attribute(el, ax_sel!("accessibilityValue")) };
            let frame_sel = ax_sel!("accessibilityFrame");
            let frame: CGRect = if has(el, frame_sel) { send(el, frame_sel, ()) } else { CGRect::default() };
            let (x, y) = top_left(frame, self.height);
            let line = &mut *self.out;
            for _ in 0..indent {
                line.push_str("  ");
            }
            line.push_str(if role.is_empty() { "?" } else { &role });
            if !subrole.is_empty() {
                let _ = write!(line, "/{subrole}");
            }
            for (prefix, field) in [(" ", &label), (" id=", &id)] {
                if !field.is_empty() {
                    let _ = write!(line, "{prefix}{field:?}");
                }
            }
            if value != NIL {
                let is_text: bool = send(value, ax_sel!("isKindOfClass:"), (ax_class!("NSString").0,));
                let shown = string_from(send(value, ax_sel!("description"), ()));
                let _ = if is_text { write!(line, " value={shown:?}") } else { write!(line, " value={shown}") };
            }
            for (word, getter) in [("spoken", ax_sel!("accessibilityValueDescription")), ("help", ax_sel!("accessibilityHelp"))] {
                let said = text(getter);
                if !said.is_empty() {
                    let _ = write!(line, " {word}={said:?}");
                }
            }
            let disclosure = ax_sel!("accessibilityDisclosureLevel");
            if has(el, disclosure) {
                let level: isize = send(el, disclosure, ());
                if level != 0 || role == "AXRow" {
                    let _ = write!(line, " level={level}");
                }
            }
            let selected = ax_sel!("isAccessibilitySelected");
            if has(el, selected) && send::<_, bool>(el, selected, ()) {
                line.push_str(" selected");
            }
            let focused = ax_sel!("isAccessibilityFocused");
            if has(el, focused) && send::<_, bool>(el, focused, ()) {
                line.push_str(" focused");
            }
            for (name, word) in [("AXPress", " press"), ("AXShowMenu", " menu")] {
                if offers(el, name) {
                    line.push_str(word);
                }
            }
            let custom = attribute(el, ax_sel!("accessibilityCustomActions"));
            for i in 0..send::<_, usize>(custom, ax_sel!("count"), ()) {
                let action = send(custom, ax_sel!("objectAtIndex:"), (i,));
                let _ = write!(line, " action={:?}", string_from(send(action, ax_sel!("name"), ())));
            }
            let (w, h) = (frame.size.width, frame.size.height);
            let (x, y) = (x - self.origin.0, y - self.origin.1);
            let _ = writeln!(line, "  {w}×{h} at ({x}, {y})");
        }
    }
}
}

#[cfg(target_os = "macos")]
pub(crate) use appkit::*;
#[cfg(target_os = "ios")]
mod uikit {
    use super::*;
    use crate::sys::objc::{self, send, Class, ClassBuilder, Id, Sel, Strong, NIL};
    use crate::sys::{nsstring, CGRect};
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::sync::OnceLock;

    #[link(name = "UIKit", kind = "framework")]
    unsafe extern "C" {
        static UIAccessibilityTraitButton: u64;
        static UIAccessibilityTraitLink: u64;
        static UIAccessibilityTraitImage: u64;
        static UIAccessibilityTraitSelected: u64;
        static UIAccessibilityTraitStaticText: u64;
        static UIAccessibilityTraitHeader: u64;
        static UIAccessibilityTraitUpdatesFrequently: u64;
        static UIAccessibilityTraitAdjustable: u64;
        /// The notification for "this element changed": passed the element, VoiceOver reads it again.
        static UIAccessibilityLayoutChangedNotification: u32;
        fn UIAccessibilityIsVoiceOverRunning() -> bool;
        /// Posts a notification: the function UIKit exports for it, not `UIAccessibility`'s class
        /// methods, which no SDK declares.
        fn UIAccessibilityPostNotification(notification: u32, argument: *mut c_void);
    }

    /// The traits an element of `n` carries.
    fn traits(n: &A11yNode) -> u64 {
        // SAFETY: the trait constants UIKit exports, read once each.
        unsafe {
            let mut t = 0u64;
            if n.pressable || matches!(n.role, "AXButton" | "AXCheckBox" | "AXRadioButton" | "AXPopUpButton") {
                t |= UIAccessibilityTraitButton;
            }
            if n.role == "AXLink" {
                t |= UIAccessibilityTraitLink;
            }
            if n.role == "AXImage" {
                t |= UIAccessibilityTraitImage;
            }
            if n.role == "AXStaticText" {
                t |= UIAccessibilityTraitStaticText;
            }
            if n.role.ends_with("Header") || n.role == "AXHeading" {
                t |= UIAccessibilityTraitHeader;
            }
            if n.selected == Some(true) {
                t |= UIAccessibilityTraitSelected;
            }
            if n.role == "AXSlider" {
                t |= UIAccessibilityTraitAdjustable;
            }
            if n.role == "AXTextField" {
                t |= UIAccessibilityTraitUpdatesFrequently;
            }
            t
        }
    }

    const NODE_ID: &std::ffi::CStr = c"coffeeNode";
    const WINDOW: &std::ffi::CStr = c"coffeeWindow";

    thread_local! {
        static CACHE: RefCell<HashMap<usize, Built>> = RefCell::default();
    }

    /// One window's elements, and the array its view was handed.
    #[derive(Default)]
    struct Built {
        /// The elements of this query, in paint order.
        live: Vec<Kept>,
        /// The last query's, by node, to be matched against this one's.
        pool: HashMap<u64, Kept>,
        /// The elements that left the pool with the query before this one. VoiceOver and UIKit's
        /// accessibility hit-tester may still hold the pointers they were handed for them, so an
        /// element outlives the query it vanished from by one, and only then is it let go.
        retired: Vec<Kept>,
        /// The ids the view's array was filled with, in order, and how many hosted views followed.
        roots: Vec<u64>,
        hosted: usize,
        /// The array the view holds, held here too so an unchanged query sets nothing.
        array: Option<Strong>,
    }

    /// One node's element, with what it was last told.
    struct Kept {
        id: u64,
        /// The role word the node was read with, which the element itself can't answer: `coffee a11y`
        /// prints this rather than reading roles back out of UIKit's trait bits.
        role: &'static str,
        /// Held, so the object VoiceOver knows lives as long as the node does.
        el: Strong,
        label: String,
        ident: String,
        value: Option<String>,
        traits: u64,
        frame: CGRect,
        /// The element it was last put inside: its parent's id, or 0 for the view itself.
        parent: u64,
        kids: Vec<u64>,
    }

    /// Builds the window's elements, hands them to its view as its `accessibilityElements`, and returns
    /// them: UIKit has no delegate to ask, so they are made here, with the `Cx` in hand. An element a
    /// node already had is reused and told only what changed, so VoiceOver keeps its focus across a
    /// query, and the array is set on the view only when what it holds differs.
    pub(crate) fn children(cx: &mut Cx, window: usize, view: Id) -> Id {
        if cx.windows.get(window).is_none() {
            return NIL;
        }
        cx.paint_for_a11y(window);
        let mut nodes = Vec::with_capacity(cx.windows[window].input.nodes.len());
        cx.a11y_nodes(window, |n| nodes.push(n));
        let hosted = cx.windows[window].native.hosted_views();
        let mut built = CACHE.with_borrow_mut(|c| c.remove(&window)).unwrap_or_default();
        for kept in built.live.drain(..) {
            built.pool.insert(kept.id, kept);
        }
        let mut kids: Vec<Vec<u64>> = Vec::with_capacity(nodes.len());
        kids.resize_with(nodes.len(), Vec::new);
        let same_roots = !crate::platform::embedded() || nodes.iter().filter(|n| n.parent.is_none())
            .map(|n| n.id).eq(built.roots.iter().copied());
        built.roots.clear();
        for n in &nodes {
            match n.parent {
                Some(p) => kids[p].push(n.id),
                None => built.roots.push(n.id),
            }
        }
        // SAFETY: UIKit calls with live objects on the main thread; an element is made with +1 and
        // held by the cache, and the array is held for as long as the view holds it.
        unsafe {
            for n in nodes.iter() {
                let mut kept = built.pool.remove(&n.id).unwrap_or_else(|| Kept {
                    id: n.id,
                    role: "",
                    el: Strong::own(make_element(n, window, view)),
                    label: String::new(),
                    ident: String::new(),
                    value: None,
                    traits: 0,
                    frame: CGRect::default(),
                    parent: u64::MAX,
                    kids: Vec::new(),
                });
                let (parent, container) = match n.parent {
                    None => (0, view),
                    Some(p) => (nodes[p].id, element_of(&built.live, nodes[p].id)),
                };
                let mut moved = false;
                if kept.parent != parent {
                    kept.parent = parent;
                    moved = true;
                    let _: () = send(kept.el.id(), sel!("setAccessibilityContainer:"), (container,));
                }
                if kept.label != n.label {
                    kept.label.clear();
                    kept.label.push_str(&n.label);
                    let _: () = send(kept.el.id(), sel!("setAccessibilityLabel:"), (nsstring(&kept.label),));
                }
                kept.role = n.role;
                if kept.ident != n.identifier {
                    kept.ident.clear();
                    kept.ident.push_str(n.identifier);
                    let _: () = send(kept.el.id(), sel!("setAccessibilityIdentifier:"), (nsstring(&kept.ident),));
                }
                if kept.value.as_deref() != n.value {
                    let value = if let Some(v) = n.value {
                        v.clone_into(kept.value.get_or_insert_with(String::new));
                        nsstring(v)
                    } else {
                        kept.value = None;
                        NIL
                    };
                    let _: () = send(kept.el.id(), sel!("setAccessibilityValue:"), (value,));
                }
                let traits = traits(n);
                if kept.traits != traits {
                    kept.traits = traits;
                    let _: () = send(kept.el.id(), sel!("setAccessibilityTraits:"), (traits,));
                }
                let frame = container_frame(n, &nodes);
                if moved || kept.frame != frame {
                    kept.frame = frame;
                    let _: () = send(kept.el.id(), sel!("setAccessibilityFrameInContainerSpace:"), (frame,));
                }
                built.live.push(kept);
            }
            for (i, order) in kids.iter().enumerate() {
                if built.live[i].kids == *order {
                    continue;
                }
                let ids: Vec<Id> = order.iter().map(|id| element_of(&built.live, *id)).filter(|el| *el != NIL).collect();
                let kept = &mut built.live[i];
                if !ids.is_empty() {
                    let array = container_array();
                    for el in ids {
                        let _: () = send(array, sel!("addObject:"), (el,));
                    }
                    let _: () = send(kept.el.id(), sel!("setAccessibilityElements:"), (array,));
                } else {
                    let _: () = send(kept.el.id(), sel!("setAccessibilityElements:"), (NIL,));
                }
                kept.kids.clear();
                kept.kids.extend_from_slice(order);
            }
            let gone = std::mem::take(&mut built.pool);
            let vanished = !gone.is_empty();
            let previous = std::mem::take(&mut built.retired);
            drop(previous);
            built.retired = gone.into_values().collect();
            let roots_same = same_roots && built.array.is_some()
                && built.hosted == hosted
                && built.live.iter().filter(|k| k.parent == 0).map(|k| k.id).eq(built.roots.iter().copied());
            let list = if roots_same {
                built.array.as_ref().map_or(NIL, Strong::id)
            } else {
                let list: Id = send(class!("NSMutableArray").0, sel!("array"), ());
                for el in built.live.iter().filter(|k| k.parent == 0).map(|k| k.el.id()) {
                    let _: () = send(list, sel!("addObject:"), (el,));
                }
                cx.windows[window].native.add_accessibility(list);
                let _: () = send(view, sel!("setAccessibilityElements:"), (list,));
                crate::platform::keep_elements(view, list);
                built.array = Some(Strong::retain(list));
                built.hosted = hosted;
                list
            };
            if vanished && UIAccessibilityIsVoiceOverRunning() {
                UIAccessibilityPostNotification(UIAccessibilityLayoutChangedNotification, std::ptr::null_mut());
            }
            CACHE.with_borrow_mut(|c| c.insert(window, built));
            list
        }
    }

    /// The element held for the node `id`, or nil: only called for a node already in `live`.
    fn element_of(live: &[Kept], id: u64) -> Id {
        live.iter().find(|k| k.id == id).map_or(NIL, |k| k.el.id())
    }

    /// The window's elements go with it: an element's container is the view that's going, and a
    /// reused window slot starts with none.
    pub(crate) fn window_closed(window: usize) {
        CACHE.with_borrow_mut(|c| drop(c.remove(&window)));
    }

    /// Tells VoiceOver that the element of node `id` changed, told what the node now says first: what
    /// it reads after a keystroke is the text as it now is. iOS has no "value changed" notification of
    /// its own (AppKit has), so this is `UIAccessibilityLayoutChangedNotification` with that element,
    /// which is how a custom text field says its value is new. Nothing is built or posted while
    /// VoiceOver is off, so typing costs nothing then.
    pub(crate) fn value_changed(cx: &mut Cx, window: usize, id: u64) {
        // SAFETY: a UIKit function with no arguments, on the main thread.
        if !unsafe { UIAccessibilityIsVoiceOverRunning() } {
            return;
        }
        let Some(view) = cx.windows.get(window).map(|w| w.platform.view.id()) else { return };
        children(cx, window, view);
        let el = CACHE.with_borrow(|c| c.get(&window).map_or(NIL, |b| element_of(&b.live, id)));
        if el == NIL {
            return;
        }
        // SAFETY: the notification UIKit exports and a live element of ours, on the main thread.
        unsafe {
            UIAccessibilityPostNotification(UIAccessibilityLayoutChangedNotification, el);
        }
    }

    /// Rebuilds the window's elements, so what VoiceOver reads is what the app shows.
    pub(crate) fn update(cx: &mut Cx, window: usize) {
        let Some(view) = cx.windows.get(window).map(|w| w.platform.view.id()) else { return };
        children(cx, window, view);
    }

    /// The deepest element of `elements` (an NSArray) whose frame holds `p`, a screen point, or nil.
    pub(crate) unsafe fn hit_in(elements: Id, p: crate::sys::CGPoint) -> Id {
        unsafe {
            if elements == NIL {
                return NIL;
            }
            let count: usize = send(elements, sel!("count"), ());
            for i in (0..count).rev() {
                let el: Id = send(elements, sel!("objectAtIndex:"), (i,));
                let frame: CGRect = send(el, sel!("accessibilityFrame"), ());
                let inside = p.x >= frame.origin.x
                    && p.x < frame.origin.x + frame.size.width
                    && p.y >= frame.origin.y
                    && p.y < frame.origin.y + frame.size.height;
                if inside {
                    return el;
                }
            }
            NIL
        }
    }

    /// An `NSMutableArray` for a parent's children.
    fn container_array() -> Id {
        // SAFETY: a class method, on the main thread.
        unsafe { send(class!("NSMutableArray").0, sel!("array"), ()) }
    }

    fn frame_of(n: &A11yNode) -> CGRect {
        CGRect::new(n.rect.x as f64, n.rect.y as f64, n.rect.w as f64, n.rect.h as f64)
    }

    /// Where a node's element sits in its container's space. A container element's space starts at its
    /// own top-left, so an element nested in one is its node's rect less its parent's origin; an
    /// element in the view's list is in the view's points already.
    fn container_frame(n: &A11yNode, nodes: &[A11yNode]) -> CGRect {
        let frame = frame_of(n);
        match n.parent {
            None => frame,
            Some(p) => {
                let parent = nodes[p].rect;
                CGRect::new(frame.origin.x - parent.x as f64, frame.origin.y - parent.y as f64, frame.size.width, frame.size.height)
            }
        }
    }

    /// One new element, +1, for `n`, in the window's points. What it says is set by the query that
    /// made it, as it is for one that was reused, so a new element and an old one are filled alike.
    unsafe fn make_element(n: &A11yNode, window: usize, view: Id) -> Id {
        unsafe {
            let class = if n.pressable { pressable_class() } else { element_class() };
            let el: Id = send(class.0, sel!("alloc"), ());
            let el: Id = send(el, sel!("initWithAccessibilityContainer:"), (view,));
            objc::ivar_set(el, NODE_ID, n.id as *mut c_void);
            objc::ivar_set(el, WINDOW, window as *mut c_void);
            el
        }
    }

    fn element_class() -> Class {
        static CLASS: OnceLock<usize> = OnceLock::new();
        Class(*CLASS.get_or_init(|| {
            extern "C" fn yes(_: Id, _: Sel) -> bool {
                true
            }
            ClassBuilder::new(c"CoffeeA11yElement", class!("UIAccessibilityElement"))
                .ivar_ptr(NODE_ID)
                .ivar_ptr(WINDOW)
                .method(sel!("isAccessibilityElement"), yes as *const c_void, c"B@:")
                .register()
                .0 as usize
        }) as Id)
    }

    /// An element VoiceOver's "activate" presses: it clicks its node.
    fn pressable_class() -> Class {
        static CLASS: OnceLock<usize> = OnceLock::new();
        Class(*CLASS.get_or_init(|| {
            extern "C" fn activate(this: Id, _: Sel) -> bool {
                let id = objc::ivar_get(this, NODE_ID) as u64;
                let window = objc::ivar_get(this, WINDOW) as usize;
                crate::task::with_cx(move |cx| cx.a11y_press(window, id));
                true
            }
            ClassBuilder::new(c"CoffeeA11yPressable", element_class())
                .method(sel!("accessibilityActivate"), activate as *const c_void, c"B@:")
                .register()
                .0 as usize
        }) as Id)
    }

    /// `coffee a11y [--local]`: the window's accessibility tree, read back from the elements UIKit was
    /// given, one element a line, children indented. Frames are in the window's points; with `local`
    /// each element is measured from its container's top-left, the way UIKit was told them.
    pub(crate) fn inspect_a11y(cx: &mut Cx, window: usize, local: bool) -> String {
        let Some(view) = cx.windows.get(window).map(|w| w.platform.view.id()) else { return "error: no window\n".into() };
        update(cx, window);
        let mut out = String::new();
        crate::sys::objc::autoreleasepool(|| {
            // SAFETY: the view's own elements, read back on the main thread.
            unsafe {
                let title = crate::sys::string_from(send(view, sel!("accessibilityLabel"), ()));
                out += &format!("window {title:?}\n");
                let corner: CGRect = send(view, sel!("convertRect:toView:"), (CGRect::default(), NIL));
                let origin = (corner.origin.x, corner.origin.y);
                let list: Id = send(view, sel!("accessibilityElements"), ());
                let count: usize = if list == NIL { 0 } else { send(list, sel!("count"), ()) };
                for i in 0..count {
                    let el: Id = send(list, sel!("objectAtIndex:"), (i,));
                    walk(el, window, 1, local, origin, &mut out);
                }
            }
        });
        out
    }

    /// Writes `el` and everything under it, indented `indent` levels. `origin` is where its container's
    /// space starts in the window's points, which `local` measures from.
    unsafe fn walk(el: Id, window: usize, indent: usize, local: bool, origin: (f64, f64), out: &mut String) {
        // SAFETY: `el` is a live `UIAccessibilityElement` or `UIView` in this window's accessibility
        // hierarchy, queried on the main thread inside `inspect_a11y`'s autorelease pool.
        unsafe {
            let ours = send::<_, bool>(el, sel!("isKindOfClass:"), (element_class().0,));
            let is_view = !ours && send::<_, bool>(el, sel!("isKindOfClass:"), (class!("UIView").0,));
            if is_view && (send::<_, bool>(el, sel!("isHidden"), ()) || send::<_, bool>(el, sel!("accessibilityElementsHidden"), ())) {
                return;
            }
            let answers = |getter: Sel| send::<_, bool>(el, sel!("respondsToSelector:"), (getter,));
            let text = |getter: Sel| -> Id { if answers(getter) { send(el, getter, ()) } else { NIL } };
            let hosted = if ours { None } else { host_role(el) };
            if is_view && hosted.is_none() && !send::<_, bool>(el, sel!("isAccessibilityElement"), ()) {
                let kids: Id = text(sel!("accessibilityElements"));
                let list = if kids != NIL { kids } else { send(el, sel!("subviews"), ()) };
                let count: usize = if list == NIL { 0 } else { send(list, sel!("count"), ()) };
                for i in 0..count {
                    walk(send(list, sel!("objectAtIndex:"), (i,)), window, indent, local, origin, out);
                }
                return;
            }
            let label = crate::sys::string_from(text(sel!("accessibilityLabel")));
            let ident = crate::sys::string_from(text(sel!("accessibilityIdentifier")));
            let traits: u64 = if answers(sel!("accessibilityTraits")) { send(el, sel!("accessibilityTraits"), ()) } else { 0 };
            let role = if ours { kept_role(window, el).unwrap_or_else(|| trait_role(traits)) } else { hosted.unwrap_or_else(|| trait_role(traits)) };
            let is_secure = !ours && send::<_, bool>(el, sel!("isKindOfClass:"), (class!("UITextField").0,)) && send::<_, bool>(el, sel!("isSecureTextEntry"), ());
            let value = if is_secure {
                NIL
            } else {
                let asked = text(sel!("accessibilityValue"));
                if asked == NIL && !ours { hosted_value(el) } else { asked }
            };
            let mut line = format!("{}{role}", "  ".repeat(indent));
            if !label.is_empty() {
                line += &format!(" {label:?}");
            }
            if !ident.is_empty() {
                line += &format!(" id={ident:?}");
            }
            if value != NIL {
                let shown = crate::sys::string_from(value);
                if !shown.is_empty() {
                    line += &format!(" value={shown:?}");
                }
            }
            // SAFETY: the trait constant UIKit exports, read once.
            let selected = traits & UIAccessibilityTraitSelected != 0;
            if selected {
                line += " selected";
            }
            if send::<_, bool>(el, sel!("isKindOfClass:"), (pressable_class().0,)) {
                line += " press";
            }
            let (mut frame, mut in_container) = if ours && answers(sel!("accessibilityFrameInContainerSpace")) {
                (send::<_, CGRect>(el, sel!("accessibilityFrameInContainerSpace"), ()), true)
            } else if answers(sel!("accessibilityFrame")) {
                (send::<_, CGRect>(el, sel!("accessibilityFrame"), ()), false)
            } else {
                (CGRect::default(), false)
            };
            if is_view && frame.size.width == 0.0 && frame.size.height == 0.0 {
                let bounds: CGRect = send(el, sel!("bounds"), ());
                frame = send(el, sel!("convertRect:toView:"), (bounds, NIL));
                in_container = false;
            }
            let (x, y) = if in_container {
                (frame.origin.x, frame.origin.y)
            } else {
                (frame.origin.x - origin.0, frame.origin.y - origin.1)
            };
            let here = (origin.0 + x, origin.1 + y);
            let (at_x, at_y) = if local { (x, y) } else { here };
            out.push_str(&format!("{line}  {}×{} at ({at_x}, {at_y})\n", frame.size.width, frame.size.height));
            let kids: Id = text(sel!("accessibilityElements"));
            let list = if kids != NIL {
                kids
            } else if hosted == Some("AXRadioGroup") {
                send(el, sel!("subviews"), ())
            } else {
                NIL
            };
            let count: usize = if list == NIL { 0 } else { send(list, sel!("count"), ()) };
            for i in 0..count {
                walk(send(list, sel!("objectAtIndex:"), (i,)), window, indent + 1, local, here, out);
            }
        }
    }

    /// The role word of the element node `id` was made for, from the query that made it: an element of
    /// Coffee's carries no role of its own, only the traits `traits(n)` derived.
    fn kept_role(window: usize, el: Id) -> Option<&'static str> {
        let id = objc::ivar_get(el, NODE_ID) as u64;
        CACHE.with_borrow(|c| c.get(&window)?.live.iter().find(|k| k.id == id).map(|k| k.role).filter(|role| !role.is_empty()))
    }

    /// The role `traits` names, for an element that has no role word of its own.
    fn trait_role(traits: u64) -> &'static str {
        // SAFETY: the trait constants UIKit exports, read once each.
        let (button, link, image, static_text, header) =
            unsafe { (UIAccessibilityTraitButton, UIAccessibilityTraitLink, UIAccessibilityTraitImage, UIAccessibilityTraitStaticText, UIAccessibilityTraitHeader) };
        if traits & button != 0 {
            "AXButton"
        } else if traits & link != 0 {
            "AXLink"
        } else if traits & image != 0 {
            "AXImage"
        } else if traits & static_text != 0 {
            "AXStaticText"
        } else if traits & header != 0 {
            "AXHeader"
        } else {
            "AXGroup"
        }
    }

    /// The role of a hosted view, by the control it is: UIKit's own views answer no role, so the class
    /// is what names them, in AppKit's vocabulary.
    unsafe fn host_role(el: Id) -> Option<&'static str> {
        // SAFETY: `isKindOfClass:` on a live view, on the main thread.
        unsafe {
            let is = |class: Class| -> bool { send(el, sel!("isKindOfClass:"), (class.0,)) };
            Some(if is(class!("UISwitch")) {
                "AXCheckBox"
            } else if is(class!("UISlider")) {
                "AXSlider"
            } else if is(class!("UIProgressView")) {
                "AXProgressIndicator"
            } else if is(class!("UIStepper")) {
                "AXIncrementor"
            } else if is(class!("UISegmentedControl")) {
                "AXRadioGroup"
            } else if is(class!("UITextField")) {
                "AXTextField"
            } else if is(class!("UIDatePicker")) {
                "AXDateField"
            } else if is(class!("UIColorWell")) {
                "AXColorWell"
            } else {
                return None;
            })
        }
    }

    /// What a hosted control holds, for one whose view answers no `accessibilityValue`: the number its
    /// own property has, read the type that property is.
    unsafe fn hosted_value(el: Id) -> Id {
        // SAFETY: the getters UIKit documents on its own controls, on the main thread; the string comes
        // back autoreleased inside the walk's pool.
        unsafe {
            let is = |class: Class| -> bool { send(el, sel!("isKindOfClass:"), (class.0,)) };
            if is(class!("UISwitch")) {
                crate::sys::nsstring(if send::<_, bool>(el, sel!("isOn"), ()) { "1" } else { "0" })
            } else if is(class!("UISlider")) {
                crate::sys::nsstring(&format!("{}", send::<_, f32>(el, sel!("value"), ())))
            } else if is(class!("UIProgressView")) {
                crate::sys::nsstring(&format!("{}", send::<_, f32>(el, sel!("progress"), ())))
            } else if is(class!("UIStepper")) {
                crate::sys::nsstring(&format!("{}", send::<_, f64>(el, sel!("value"), ())))
            } else if is(class!("UIDatePicker")) {
                crate::sys::nsstring(&crate::platform::native::date_of(send(el, sel!("date"), ())).text())
            } else if is(class!("UIColorWell")) {
                let hex = crate::platform::native::color_hex(send(el, sel!("selectedColor"), ()));
                if hex.is_empty() { NIL } else { crate::sys::nsstring(&hex) }
            } else if is(class!("UITextField")) && !send::<_, bool>(el, sel!("isSecureTextEntry"), ()) {
                send(el, sel!("text"), ())
            } else {
                NIL
            }
        }
    }

    /// `coffee a11y press ID`: presses the element with accessibility identifier `ident` the way
    /// VoiceOver's activate does; the click lands once this command lets go of the `Cx`.
    pub(crate) fn inspect_a11y_press(cx: &mut Cx, window: usize, ident: &str) -> String {
        let Some(view) = cx.windows.get(window).map(|w| w.platform.view.id()) else { return "error: no window\n".into() };
        update(cx, window);
        let found = crate::sys::objc::autoreleasepool(|| {
            // SAFETY: the view's own elements, read on the main thread.
            unsafe {
                let list: Id = send(view, sel!("accessibilityElements"), ());
                let count: usize = if list == NIL { 0 } else { send(list, sel!("count"), ()) };
                (0..count)
                    .map(|i| send::<_, Id>(list, sel!("objectAtIndex:"), (i,)))
                    .find(|&el| find_by_ident(el, ident).is_some())
                    .and_then(|el| find_by_ident(el, ident))
            }
        });
        match found {
            Some(el) => {
                // SAFETY: `accessibilityActivate` on an element of ours, on the main thread.
                let pressed: bool = unsafe { send(el, sel!("accessibilityActivate"), ()) };
                if pressed { format!("pressed {ident}\n") } else { format!("error: {ident} has no press action; give its node an `on_click`\n") }
            }
            None => format!("error: no element has the accessibility identifier {ident:?}; `coffee a11y` lists them\n"),
        }
    }

    /// `el` or the first element under it whose identifier is `ident`.
    unsafe fn find_by_ident(el: Id, ident: &str) -> Option<Id> {
        unsafe {
            let has: Id = send(el, sel!("accessibilityIdentifier"), ());
            if has != NIL && crate::sys::string_from(has) == ident {
                return Some(el);
            }
            let kids: Id = send(el, sel!("accessibilityElements"), ());
            let count: usize = if kids == NIL { 0 } else { send(kids, sel!("count"), ()) };
            (0..count).find_map(|i| find_by_ident(send(kids, sel!("objectAtIndex:"), (i,)), ident))
        }
    }
}

#[cfg(target_os = "ios")]
pub(crate) use uikit::*;
