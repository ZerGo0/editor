//! Popovers: a Coffee view in a real system popover, with the system's material, arrow and shadow.
//!
//! The view is the root of an ordinary Coffee window of its own, so it renders, takes input and is
//! driven from the terminal like any window (`coffee tree --window N`). That window's Metal view lives
//! in the popover's content view controller instead of in its own window: an `NSPopover` on macOS, and
//! on iOS a `UIPopoverPresentationController` on iPad and a page sheet with the system's detents and
//! grabber on iPhone.
//! In a parent window that isn't on screen the popover is made and holds the view but isn't shown, so
//! the window stays what it was: hidden, still drawing, still there for `coffee` to drive.

use crate::app::{Cx, Entity, View, Window, WindowId};
use crate::geom::Rect;
use std::cell::RefCell;

/// The side of the anchor a popover opens on: `Bottom` hangs it below, with its arrow at the top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    /// Above the anchor.
    Top,
    /// Below the anchor.
    Bottom,
    /// To the left of the anchor.
    Left,
    /// To the right of the anchor.
    Right,
}

/// What makes a popover go away, as `NSPopover.behavior` says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PopoverBehavior {
    /// Only `cx.close_popover(id)` closes it.
    ApplicationDefined,
    /// A click or key press outside it closes it, wherever in the app (the default).
    #[default]
    Transient,
    /// A click in the window it hangs from, outside the popover, closes it; other windows don't.
    SemiTransient,
}

/// What to show, and where: build with `Popover::new(anchor, Edge::Bottom)` and hand to `cx.popover`.
#[derive(Clone, Copy, Debug)]
pub struct Popover {
    anchor: Rect,
    edge: Edge,
    behavior: PopoverBehavior,
    size: (f32, f32),
}

impl Popover {
    /// A popover pointing at `anchor`, a rect in the window's points (`cx.anchor("key")`,
    /// `cx.toolbar_item_frame(..)`), opening on `edge` of it.
    pub fn new(anchor: Rect, edge: Edge) -> Popover {
        Popover { anchor, edge, behavior: PopoverBehavior::default(), size: (320.0, 240.0) }
    }

    /// What dismisses it; `Transient` unless said.
    pub fn behavior(mut self, behavior: PopoverBehavior) -> Popover {
        self.behavior = behavior;
        self
    }

    /// The size its view lays out in at first, 320×240. A root that sets its own size, or sits at its
    /// content size with `.self_start()`, is the popover's size instead, and it follows that as the
    /// content changes.
    pub fn size(mut self, w: impl crate::node::Points, h: impl crate::node::Points) -> Popover {
        self.size = (w.points(), h.points());
        self
    }
}

/// Names an open popover, for `cx.close_popover`. `Copy`, and harmless once the popover has closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PopoverId(u32);

type ClosedFn = Box<dyn FnOnce(&mut Cx)>;

/// One open popover.
/// The system's popover: what the platform module makes, and whether it is on screen.
pub(crate) struct State {
    /// The Coffee window its view is the root of.
    window: WindowId,
    /// The window it hangs from.
    parent: usize,
    pub(crate) spec: Popover,
    /// The system side, made once its window has had its first frame.
    pub(crate) ns: Option<Ns>,
    /// The size the popover was last given.
    pub(crate) sized: Option<(f32, f32)>,
    /// Fading out with the system menu it hangs from, which closes it when that is over.
    leaving: bool,
    on_closed: Vec<ClosedFn>,
}

struct Hooks {
    sync: fn(&mut Cx),
    window_note: fn(usize) -> String,
    #[cfg(target_os = "macos")]
    inspect: fn() -> String,
    #[cfg(target_os = "macos")]
    close_all: fn(&mut Cx),
}

thread_local! {
    static HOOKS: std::cell::Cell<Option<&'static Hooks>> = const { std::cell::Cell::new(None) };
    static POPOVERS: RefCell<Vec<Option<State>>> = const { RefCell::new(Vec::new()) };
}

fn next_size(root: Option<(f32, f32)>, given: Option<(f32, f32)>) -> Option<(f32, f32)> {
    root.filter(|r| r.0 > 0.0 && r.1 > 0.0 && Some(*r) != given)
}

impl Cx {
    /// Shows `view` in a popover hanging from `popover.anchor` in `this_window`, once the current turn
    /// ends. The view is the root of a window of its own: `cx.popover_window(id)` names it, and
    /// `coffee tree --window N` shows it. Leave the root unpainted, or paint it with alpha, to show the
    /// popover's material. Closing the popover closes that window and releases the view, as closing a
    /// window does; a view that should outlast it reads its state from an entity of its own.
    ///
    /// Escape isn't the popover's: bind `on_key("escape")` in the view to `cx.close_popover(id)` for it.
    /// In a window that isn't on screen nothing is shown, but the window is there to drive.
    pub fn popover<V: View>(&mut self, popover: Popover, view: Entity<V>) -> PopoverId {
        #[cfg(target_os = "ios")]
        if crate::platform::host_presents("popover") { return PopoverId(u32::MAX); }
        let parent = self.this_window().0 as usize;
        assert!(self.windows.get(parent).is_some(), "cx.popover(..) needs an open window to hang from");
        let size = popover.size;
        let window = self.window(Window::new("Popover").size(size.0, size.1).transparent().hidden().activate(false), view);
        HOOKS.set(Some(&Hooks {
            sync: sync_open,
            window_note: open_window_note,
            #[cfg(target_os = "macos")]
            inspect: appkit::inspect_open,
            #[cfg(target_os = "macos")]
            close_all: close_open,
        }));
        let id = POPOVERS.with_borrow_mut(|p| {
            p.push(Some(State { window, parent, spec: popover, ns: None, sized: None, leaving: false, on_closed: Vec::new() }));
            PopoverId(p.len() as u32 - 1)
        });
        self.on_window_closed(WindowId(parent as u32), &view, move |_, cx| cx.close_popover(id));
        self.on_window_closed(window, &view, move |_, cx| cx.close_popover(id));
        crate::sys::run_loop_soon(move || crate::task::on_main(move |cx| show(cx, id)));
        id
    }

    /// Closes the popover, as clicking outside a transient one does; its window closes and its view is
    /// released. A closed `id` does nothing.
    pub fn close_popover(&mut self, id: PopoverId) {
        let Some((shown, leaving)) = POPOVERS.with_borrow(|p| p.get(id.0 as usize)?.as_ref().map(|s| (s.ns.as_ref().is_some_and(|ns| ns.shown), s.leaving))) else { return };
        if leaving {
            return;
        }
        if shown {
            close(id);
        } else {
            finish(self, id);
        }
    }

    /// Runs `f` on `entity` when the popover closes, by itself or by `cx.close_popover`, once its window
    /// is gone. Does nothing if it already has.
    pub fn on_popover_closed<T: 'static>(&mut self, id: PopoverId, entity: &Entity<T>, f: impl FnOnce(&mut T, &mut Cx) + 'static) {
        let entity = *entity;
        POPOVERS.with_borrow_mut(|p| {
            if let Some(s) = p.get_mut(id.0 as usize).and_then(Option::as_mut) {
                s.on_closed.push(Box::new(move |cx| {
                    if entity.is_alive(cx) {
                        entity.update(cx, f);
                    }
                }));
            }
        });
    }

    /// The Coffee window whose root is the popover's view, for `cx.window_size`, `cx.set_title` and the
    /// like. None once it has closed.
    pub fn popover_window(&self, id: PopoverId) -> Option<WindowId> {
        POPOVERS.with_borrow(|p| p.get(id.0 as usize).and_then(Option::as_ref).map(|s| s.window))
    }
}

/// Makes the system's popover over the parent window, holding the Coffee view, and shows it when that
/// window is on screen.
fn show(cx: &mut Cx, id: PopoverId) {
    let Some((window, parent, spec)) = POPOVERS.with_borrow(|p| p.get(id.0 as usize).and_then(Option::as_ref).filter(|s| !s.leaving).map(|s| (s.window, s.parent, s.spec))) else {
        return;
    };
    let (Some(content), Some(hanging)) = (cx.windows.get(window.0 as usize), cx.windows.get(parent)) else { return };
    let (content_view, parent_view) = (content.platform.view.clone(), hanging.platform.view.clone());
    let fit = root_size(cx, window).unwrap_or(spec.size);
    let ns = make(&content_view, &parent_view, spec, fit, id);
    POPOVERS.with_borrow_mut(|p| {
        if let Some(s) = p.get_mut(id.0 as usize).and_then(Option::as_mut) {
            s.sized = Some(fit);
            s.ns = Some(ns);
        }
    });
}

fn root_size(cx: &Cx, window: WindowId) -> Option<(f32, f32)> {
    let root = cx.windows.get(window.0 as usize)?.root;
    let tree = cx.slots.get(root as usize)?.tree.as_ref()?;
    let rect = tree.rects.get(tree.root as usize)?;
    Some((rect.w, rect.h))
}

/// Gives each popover the size its root has laid out at, so it follows its content. Runs as each turn
/// ends; it does nothing with no popover up.
pub(crate) fn sync(cx: &mut Cx) {
    if let Some(hooks) = HOOKS.get() {
        (hooks.sync)(cx);
    }
}

fn sync_open(cx: &mut Cx) {
    POPOVERS.with_borrow_mut(|p| {
        for s in p.iter_mut().flatten() {
            let Some(ns) = &s.ns else { continue };
            if let Some(size) = next_size(root_size(cx, s.window), s.sized) {
                s.sized = Some(size);
                set_size(ns, size);
            }
        }
    });
}

/// The popover is gone, by `popoverDidClose:` or because it never showed: closes its window and tells
/// whoever asked. Does nothing the second time.
fn finish(cx: &mut Cx, id: PopoverId) {
    let Some(state) = POPOVERS.with_borrow_mut(|p| p.get_mut(id.0 as usize).and_then(Option::take)) else { return };
    if let Some(ns) = &state.ns {
        teardown(ns);
    }
    cx.close_window(state.window);
    for f in state.on_closed {
        f(cx);
    }
}

/// Closes every popover now, without waiting for one to animate out: a hot update takes the app's
/// windows over, and a transient popover's isn't one to hand on.
#[cfg(target_os = "macos")]
pub(crate) fn close_all(cx: &mut Cx) {
    if let Some(hooks) = HOOKS.get() {
        (hooks.close_all)(cx);
    }
}

#[cfg(target_os = "macos")]
fn close_open(cx: &mut Cx) {
    let count = POPOVERS.with_borrow(Vec::len);
    for i in 0..count {
        POPOVERS.with_borrow(|p| {
            if let Some(ns) = p[i].as_ref().and_then(|s| s.ns.as_ref()) {
                teardown(ns);
                dismiss(ns);
            }
        });
        finish(cx, PopoverId(i as u32));
    }
}

/// The open popovers hanging from `window`, or from a popover that does, the newest first.
#[cfg(target_os = "macos")]
fn over(popovers: &[Option<State>], window: WindowId) -> Vec<usize> {
    let mut from = vec![window.0 as usize];
    let mut found = Vec::new();
    for (i, s) in popovers.iter().enumerate() {
        if let Some(s) = s.as_ref().filter(|s| from.contains(&s.parent)) {
            from.push(s.window.0 as usize);
            found.push(i);
        }
    }
    found.reverse();
    found
}

/// The window popover `id` hangs from, itself or through the popovers in between.
#[cfg(target_os = "macos")]
fn root_of(popovers: &[Option<State>], id: PopoverId) -> Option<WindowId> {
    let mut root = popovers.get(id.0 as usize)?.as_ref()?.parent;
    for s in popovers[..id.0 as usize].iter().rev().flatten() {
        if s.window.0 as usize == root {
            root = s.parent;
        }
    }
    Some(WindowId(root as u32))
}

/// Closes every popover over `window` now, without waiting for one to animate out.
#[cfg(target_os = "macos")]
pub(crate) fn close_over(cx: &mut Cx, window: WindowId) {
    for i in POPOVERS.with_borrow(|p| over(p, window)) {
        let id = PopoverId(i as u32);
        put_out(id);
        finish(cx, id);
    }
}

pub(crate) fn window_note(window: usize) -> String {
    HOOKS.get().map_or_else(String::new, |hooks| (hooks.window_note)(window))
}

fn open_window_note(window: usize) -> String {
    POPOVERS.with_borrow(|p| {
        p.iter().enumerate().find_map(|(i, s)| s.as_ref().filter(|s| s.window.0 as usize == window).map(|s| format!("  popover {i} of window {}", s.parent)))
    })
    .unwrap_or_default()
}

/// `coffee popovers`: each open popover, read back from the NSPopover itself.
#[cfg(target_os = "macos")]
mod appkit {
    use super::*;
    use crate::sys::objc::{self, send, Class, ClassBuilder, Id, Sel, Strong, NIL};
    use crate::sys::{nsstring, CGRect, CGSize};
    use crate::toolbar::{cold_sel, register_delegate};
    use std::ffi::c_void;
    use std::sync::OnceLock;

    /// The `NSPopover` and its delegate, which the Coffee view's controller holds.
    pub(crate) struct Ns {
        popover: Strong,
        delegate: Strong,
        /// The Coffee view, which the popover's controller holds.
        view: Strong,
        /// On screen: the window it hangs from was.
        pub(crate) shown: bool,
    }

    /// `NSWindowStyleMaskNonactivatingPanel`.
    const NONACTIVATING: usize = 1 << 7;

    /// Whether popover `id` hangs from a system menu's panel.
    fn on_system_menu(id: PopoverId) -> bool {
        POPOVERS.with_borrow(|p| root_of(p, id)).is_some_and(crate::status_item::is_system_menu)
    }

    /// The NSWindow `view` is in, if it is in one.
    fn window_of(view: &Strong) -> Option<Strong> {
        // SAFETY: a getter of a live NSView, on the main thread.
        let window: Id = unsafe { send(view.id(), sel!("window"), ()) };
        (window != NIL).then(|| Strong::retain(window))
    }

    /// Keeps the app inactive as the popover in `window` opens and is clicked: activating it would close
    /// the system menu it hangs from. Nothing in it has the keyboard until it is asked for.
    unsafe fn keep_inactive(window: Id) {
        let prevent = Sel::named("_setPreventsActivation:");
        // SAFETY: a live popover's window, on the main thread; the private setter takes a BOOL and is checked first.
        unsafe {
            let mask: usize = send(window, sel!("styleMask"), ());
            let _: () = send(window, sel!("setStyleMask:"), (mask | NONACTIVATING,));
            if send(window, sel!("respondsToSelector:"), (prevent,)) {
                let _: () = send(window, prevent, (true,));
            }
            let _: bool = send(window, sel!("makeFirstResponder:"), (NIL,));
        }
    }

    /// The popovers on screen over `window`, the newest first: each one's Coffee window, NSWindow and view.
    pub(crate) fn shown_over(window: WindowId) -> Vec<(WindowId, Strong, Strong)> {
        let views: Vec<(WindowId, Strong)> = POPOVERS.with(|p| {
            let Ok(p) = p.try_borrow() else { return Vec::new() };
            over(&p, window).into_iter().filter_map(|i| p[i].as_ref()).filter_map(|s| Some((s.window, s.ns.as_ref().filter(|ns| ns.shown)?.view.clone()))).collect()
        });
        views.into_iter().filter_map(|(id, view)| Some((id, window_of(&view)?, view))).collect()
    }

    /// Leaves the popovers over `window` to its panel's fade, which ends in [`close_over`]: the windows to
    /// fade with it.
    pub(crate) fn leave(window: WindowId) -> Vec<Strong> {
        POPOVERS.with_borrow_mut(|p| {
            for i in over(p, window) {
                if let Some(s) = p[i].as_mut() {
                    s.leaving = true;
                }
            }
        });
        shown_over(window).into_iter().map(|(_, window, _)| window).collect()
    }

    /// Takes popover `id` off screen at once, its window as opaque as it was.
    pub(super) fn put_out(id: PopoverId) {
        let shown = POPOVERS.with_borrow(|p| {
            let ns = p.get(id.0 as usize)?.as_ref()?.ns.as_ref().filter(|ns| ns.shown)?;
            Some((ns.popover.clone(), ns.view.clone()))
        });
        let Some((popover, view)) = shown else { return };
        let window = window_of(&view);
        // SAFETY: the NSPopover this module made and its window, both retained here, on the main thread.
        unsafe {
            let _: () = send(popover.id(), sel!("setAnimates:"), (false,));
            let _: () = send(popover.id(), sel!("close"), ());
            if let Some(window) = window {
                let _: () = send(window.id(), sel!("setAlphaValue:"), (1.0f64,));
            }
        }
    }

fn rect_edge(edge: Edge) -> isize {
    match edge {
        Edge::Left => 0,
        Edge::Top => 1,
        Edge::Right => 2,
        Edge::Bottom => 3,
    }
}

    /// Makes the `NSPopover` holding `view`, and shows it over `parent` if that window is on screen.
    pub(crate) fn make(content_view: &Strong, parent_view: &Strong, spec: Popover, fit: (f32, f32), id: PopoverId) -> Ns {
        // SAFETY: AppKit calls with live objects on the main thread; each object made is owned by `Ns`.
        unsafe {
            let parent_window: Id = send(parent_view.id(), cold_sel(c"window"), ());
            let on_screen = parent_window != NIL && send::<_, bool>(parent_window, cold_sel(c"isVisible"), ());
            let popover: Id = class!("NSPopover").alloc_init();
            let _: () = send(popover, cold_sel(c"setBehavior:"), (spec.behavior as isize,));
            let _: () = send(popover, cold_sel(c"setAnimates:"), (true,));
            let _: () = send(popover, cold_sel(c"setContentSize:"), (CGSize { width: fit.0 as f64, height: fit.1 as f64 },));
            let delegate: Id = delegate_class().alloc_init();
            objc::ivar_set(delegate, ID, id.0 as usize as *mut c_void);
            let _: () = send(popover, cold_sel(c"setDelegate:"), (delegate,));
            let controller: Id = class!("NSViewController").alloc_init();
            let _: () = send(content_view.id(), cold_sel(c"removeFromSuperview"), ());
            let _: () = send(controller, cold_sel(c"setView:"), (content_view.id(),));
            let _: () = send(popover, cold_sel(c"setContentViewController:"), (controller,));
            let _: () = send(controller, cold_sel(c"release"), ());
            if on_screen {
                let r = spec.anchor;
                let rect = CGRect::new(r.x as f64, r.y as f64, r.w as f64, r.h as f64);
                let _: () = send(popover, cold_sel(c"showRelativeToRect:ofView:preferredEdge:"), (rect, parent_view.id(), rect_edge(spec.edge)));
                if on_system_menu(id)
                    && let Some(window) = window_of(content_view)
                {
                    keep_inactive(window.id());
                }
            }
            Ns { popover: Strong::own(popover), delegate: Strong::own(delegate), view: content_view.clone(), shown: on_screen }
        }
    }

    /// Closes the shown popover; `popoverDidClose:` finishes up once it has animated out.
    pub(crate) fn close(id: PopoverId) {
        let popover = POPOVERS.with_borrow(|p| p.get(id.0 as usize).and_then(Option::as_ref).and_then(|s| s.ns.as_ref()).map(|ns| ns.popover.id()));
        let Some(popover) = popover else { return };
        // SAFETY: the NSPopover this module made, on the main thread.
        unsafe {
            let _: () = send(popover, cold_sel(c"close"), ());
        }
    }

    /// Gives the popover the size its content laid out at.
    pub(crate) fn set_size(ns: &Ns, size: (f32, f32)) {
        // SAFETY: the NSPopover this module made, on the main thread.
        unsafe {
            let _: () = send(ns.popover.id(), sel!("setContentSize:"), (CGSize { width: size.0 as f64, height: size.1 as f64 },));
        }
    }

    /// Takes the popover off screen at once.
    pub(crate) fn dismiss(ns: &Ns) {
        // SAFETY: the NSPopover this module made, on the main thread.
        unsafe {
            let _: () = send(ns.popover.id(), cold_sel(c"setAnimates:"), (false,));
            let _: () = send(ns.popover.id(), cold_sel(c"close"), ());
        }
    }

    /// Lets go of the popover and the Coffee view it showed.
    pub(crate) fn teardown(ns: &Ns) {
        // SAFETY: the NSPopover and delegate this module made, and the Coffee view it showed, on the main thread.
        unsafe {
            let _: () = send(ns.view.id(), cold_sel(c"removeFromSuperview"), ());
            let _: () = send(ns.popover.id(), cold_sel(c"setDelegate:"), (NIL,));
            let _: () = send(ns.popover.id(), cold_sel(c"setContentViewController:"), (NIL,));
            let center: Id = class!("NSNotificationCenter").send(cold_sel(c"defaultCenter"), ());
            let _: () = send(center, cold_sel(c"removeObserver:"), (ns.delegate.id(),));
        }
    }

const ID: &std::ffi::CStr = c"coffeePopover";

/// The popover this delegate or observer was made for.
fn id_of(delegate: Id) -> PopoverId {
    PopoverId(objc::ivar_get(delegate, ID) as usize as u32)
}

fn delegate_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    Class(*CLASS.get_or_init(|| {
        extern "C" fn did_show(this: Id, _: Sel, _: Id) {
            let id = id_of(this);
            let delegate = this as usize;
            crate::task::on_main(move |cx| {
                let Some(window) = POPOVERS.with_borrow(|p| p.get(id.0 as usize).and_then(Option::as_ref).map(|s| s.window)) else { return };
                let Some(content) = cx.windows.get(window.0 as usize) else { return };
                // SAFETY: the Coffee view now in the popover's window, and the delegate that is told
                // when that window gains or loses key, on the main thread.
                unsafe {
                    let view = content.platform.view.id();
                    let ns_window: Id = send(view, sel!("window"), ());
                    if ns_window != NIL {
                        if !on_system_menu(id) {
                            let _: bool = send(ns_window, sel!("makeFirstResponder:"), (view,));
                        } else if crate::status_item::has_sessions() {
                            crate::platform::focus_changed(view, true);
                            return;
                        }
                        let center: Id = class!("NSNotificationCenter").send(sel!("defaultCenter"), ());
                        for (name, selector) in [("NSWindowDidBecomeKeyNotification", sel!("windowDidBecomeKey:")), ("NSWindowDidResignKeyNotification", sel!("windowDidResignKey:"))] {
                            let _: () = send(center, sel!("addObserver:selector:name:object:"), (delegate as Id, selector, nsstring(name), ns_window));
                        }
                    }
                }
            });
        }
        extern "C" fn did_close(this: Id, _: Sel, _: Id) {
            let id = id_of(this);
            crate::task::on_main(move |cx| finish(cx, id));
        }
        extern "C" fn should_close(_: Id, _: Sel, _: Id) -> bool {
            true
        }
        extern "C" fn key_changed(this: Id, sel: Sel, _: Id) {
            let id = id_of(this);
            let key = sel == sel!("windowDidBecomeKey:");
            crate::task::on_main(move |cx| {
                let Some(window) = POPOVERS.with_borrow(|p| p.get(id.0 as usize).and_then(Option::as_ref).map(|s| s.window)) else { return };
                if let Some(content) = cx.windows.get(window.0 as usize) {
                    crate::platform::focus_changed(content.platform.view.id(), key);
                }
            });
        }
        let builder = ClassBuilder::new(c"CoffeePopoverDelegate", class!("NSObject")).ivar_ptr(ID);
        register_delegate(builder, &[
            (c"popoverDidShow:", did_show as *const c_void, c"v@:@"),
            (c"popoverDidClose:", did_close as *const c_void, c"v@:@"),
            (c"popoverShouldClose:", should_close as *const c_void, c"B@:@"),
            (c"windowDidBecomeKey:", key_changed as *const c_void, c"v@:@"),
            (c"windowDidResignKey:", key_changed as *const c_void, c"v@:@"),
        ]).0 as usize
    }) as Id)
}

/// `coffee popovers`: each open popover, read back from the controller itself.
#[cold]
pub(crate) fn inspect() -> String {
    let out = HOOKS.get().map_or_else(String::new, |hooks| (hooks.inspect)());
    if out.is_empty() { "no popover is open\n".into() } else { out }
}

#[cold]
pub(super) fn inspect_open() -> String {
    use std::fmt::Write;
    let mut out = String::new();
    POPOVERS.with_borrow(|p| {
        for (i, s) in p.iter().enumerate().filter_map(|(i, s)| s.as_ref().map(|s| (i, s))) {
            let a = s.spec.anchor;
            let _ = write!(out, "{i}  window {}  of window {}  {:?}  anchor {}×{} at ({}, {})", s.window.0, s.parent, s.spec.edge, a.w, a.h, a.x, a.y);
            match &s.ns {
                None => out += "  not made yet\n",
                Some(ns) => {
                    // SAFETY: the NSPopover this module made and its controller, on the main thread.
                    let (behavior, size, shown, hosted): (isize, CGSize, bool, bool) = unsafe {
                        let controller: Id = send(ns.popover.id(), cold_sel(c"contentViewController"), ());
                        let view: Id = if controller == NIL { NIL } else { send(controller, cold_sel(c"view"), ()) };
                        (send(ns.popover.id(), cold_sel(c"behavior"), ()), send(ns.popover.id(), cold_sel(c"contentSize"), ()), send(ns.popover.id(), cold_sel(c"isShown"), ()), view == ns.view.id())
                    };
                    let behavior = ["application-defined", "transient", "semi-transient"].get(behavior as usize).copied().unwrap_or("?");
                    let shown = if shown { "shown" } else { "not shown: its window is not on screen" };
                    let hosted = if hosted { "" } else { "  (view is NOT in its controller)" };
                    let _ = writeln!(out, "  {behavior}  content {}×{}  {shown}{hosted}", size.width, size.height);
                }
            }
        }
    });
    out
}
}

#[cfg(target_os = "macos")]
pub(crate) use appkit::*;
#[cfg(target_os = "ios")]
mod uikit {
    use super::*;
    use crate::platform::{attached, finite_rect, is_stable_presenter};
    use crate::sys::objc::{self, send, Class, ClassBuilder, Id, Sel, Strong, NIL};
    use crate::sys::CGSize;
    use std::ffi::c_void;
    use std::sync::OnceLock;

    /// `UIModalPresentationPopover`, `UIModalPresentationPageSheet`, `UIUserInterfaceSizeClassRegular`,
    /// and the `UIPopoverArrowDirection` bit for each side of the anchor.
    const POPOVER: isize = 7;
    const PAGE_SHEET: isize = 1;
    const WIDTH_REGULAR: isize = 2;
    /// How far the walk back up the presenting controllers goes before it gives up.
    const MAX_WALK: usize = 16;
    /// How long a popover waits for the controller it hangs from to be free, and how many times: 25
    /// tries of 25 ms is longer than UIKit takes to slide the last one out.
    const RETRY: f64 = 0.025;
    const RETRIES: usize = 25;

    /// The controller presenting the Coffee view, and the presenting one it hangs from.
    pub(crate) struct Ns {
        controller: Strong,
        /// The Coffee view, which the controller shows.
        view: Strong,
        /// The controller it is presented from, once it is, held: UIKit may let go of a controller that
        /// presented only a popover, and a dismissal is sent to it long after the popover was shown.
        from: Option<Strong>,
        /// The delegate the presentation controller and the sheet report a dismissal to, held because
        /// UIKit keeps a delegate weak: without it, a swipe away would reach freed memory.
        delegate: Option<Strong>,
        /// On screen: the window it hangs from was.
        pub(crate) shown: bool,
    }

    /// A popover UIKit wasn't ready to present, and where it hangs from: the window's view says both
    /// which size class it is and what an iPad's popover points at.
    struct Waiting {
        id: u32,
        parent: Strong,
        spec: Popover,
        tries: usize,
    }

    /// The arrow directions a popover on `edge` may use: `UIPopoverArrowDirectionUp` is an arrow on the
    /// popover's bottom, pointing at an anchor above it.
    fn arrow_directions(edge: Edge) -> usize {
        match edge {
            Edge::Top => 1 << 3,
            Edge::Bottom => 1 << 0,
            Edge::Left => 1 << 1,
            Edge::Right => 1 << 2,
        }
    }

    /// Makes the view controller holding `content_view`, as a popover on a regular-width window and a
    /// page sheet with medium and large detents on a compact one, and shows it over `parent_view` when
    /// that window is on screen.
    pub(crate) fn make(content_view: &Strong, parent_view: &Strong, spec: Popover, fit: (f32, f32), id: PopoverId) -> Ns {
        // SAFETY: UIKit calls with live objects on the main thread; each object made is owned by `Ns`.
        unsafe {
            let parent_window: Id = send(parent_view.id(), sel!("window"), ());
            let on_screen = parent_window != NIL && !send::<_, bool>(parent_window, sel!("isHidden"), ());
            let owner: Id = send(content_view.id(), sel!("nextResponder"), ());
            let found: Id = match owner == NIL {
                true => NIL,
                false if send::<_, bool>(owner, sel!("isKindOfClass:"), (class!("UIViewController").0,)) => owner,
                false => NIL,
            };
            let kept: Strong = if found != NIL {
                Strong::retain(found)
            } else {
                let made: Id = controller_class().alloc_init();
                objc::ivar_set(made, ID, id.0 as usize as *mut c_void);
                let _: () = send(content_view.id(), sel!("removeFromSuperview"), ());
                let _: () = send(made, sel!("setView:"), (content_view.id(),));
                Strong::own(made)
            };
            let controller: Id = kept.id();
            let _: () = send(controller, sel!("setPreferredContentSize:"), (CGSize { width: fit.0 as f64, height: fit.1 as f64 },));
            let _: () = send(controller, sel!("setModalInPresentation:"), (matches!(spec.behavior, PopoverBehavior::ApplicationDefined),));
            APPEARED.with_borrow_mut(|a| a.retain(|&i| i != id.0));
            let shown = on_screen && top_controller(parent_window) != NIL;
            let delegate = if shown {
                let made: Id = delegate_class().alloc_init();
                objc::ivar_set(made, ID, id.0 as usize as *mut c_void);
                Some(Strong::own(made))
            } else {
                None
            };
            let mut ns = Ns { controller: kept, view: content_view.clone(), from: None, delegate, shown: false };
            if let Some(delegate) = ns.delegate.as_ref().map(Strong::id) {
                let from = put_up(id, ns.controller.id(), delegate, parent_view, spec);
                if from != NIL {
                    ns.from = Some(Strong::retain(from));
                    ns.shown = true;
                } else {
                    let waiting = Waiting { id: id.0, parent: parent_view.clone(), spec, tries: 0 };
                    crate::sys::dispatch_main_after(RETRY, move || retry(waiting));
                }
            }
            ns
        }
    }

    /// Puts `controller` up over the window's own controller, as the app asked: a popover pointing at
    /// its anchor on a regular-width window, a page sheet with the system's detents on a compact one.
    /// NIL when UIKit isn't ready for it — the last sheet is still going away, or the window's view
    /// isn't in a window yet — since presenting then is what throws.
    fn put_up(id: PopoverId, controller: Id, delegate: Id, parent_view: &Strong, spec: Popover) -> Id {
        // SAFETY: live objects on the main thread, each made here or by the window it hangs from.
        unsafe {
            let from = top_controller(send(parent_view.id(), sel!("window"), ()));
            if !is_stable_presenter(from) {
                return NIL;
            }
            let traits: Id = send(parent_view.id(), sel!("traitCollection"), ());
            let width: isize = send(traits, sel!("horizontalSizeClass"), ());
            if width == WIDTH_REGULAR {
                if !attached(parent_view.id()) {
                    return NIL;
                }
                let _: () = send(controller, sel!("setModalPresentationStyle:"), (POPOVER,));
                let popover: Id = send(controller, sel!("popoverPresentationController"), ());
                let _: () = send(popover, sel!("setSourceView:"), (parent_view.id(),));
                let _: () = send(popover, sel!("setSourceRect:"), (finite_rect(spec.anchor),));
                let _: () = send(popover, sel!("setPermittedArrowDirections:"), (arrow_directions(spec.edge),));
                let _: () = send(popover, sel!("setDelegate:"), (delegate,));
            } else {
                let _: () = send(controller, sel!("setModalPresentationStyle:"), (PAGE_SHEET,));
                let sheet: Id = send(controller, sel!("sheetPresentationController"), ());
                if sheet != NIL {
                    let detents: Id = send(class!("NSMutableArray").0, sel!("array"), ());
                    let medium: Id = send(class!("UISheetPresentationControllerDetent").0, sel!("mediumDetent"), ());
                    let large: Id = send(class!("UISheetPresentationControllerDetent").0, sel!("largeDetent"), ());
                    let _: () = send(detents, sel!("addObject:"), (medium,));
                    let _: () = send(detents, sel!("addObject:"), (large,));
                    let _: () = send(sheet, sel!("setDetents:"), (detents,));
                    let _: () = send(sheet, sel!("setPrefersGrabberVisible:"), (true,));
                    let _: () = send(sheet, sel!("setPreferredCornerRadius:"), (24.0f64,));
                    let _: () = send(sheet, sel!("setDelegate:"), (delegate,));
                }
            }
            let up = crate::sys::block::Callback::new(move |_| appeared(id));
            let block = up.block();
            let _: () = send(from, sel!("presentViewController:animated:completion:"), (controller, true, block.as_ptr()));
            from
        }
    }

    /// Asks again for the popover `waiting` says UIKit wasn't ready for; when a dismissal has been
    /// going on for longer than one takes, the popover stays what it was made as, not shown, rather
    /// than being presented where UIKit would refuse it.
    fn retry(mut waiting: Waiting) {
        let ready = POPOVERS.with_borrow(|p| {
            p.get(waiting.id as usize)
                .and_then(Option::as_ref)
                .and_then(|s| s.ns.as_ref())
                .filter(|ns| !ns.shown)
                .map(|ns| (ns.controller.id(), ns.delegate.as_ref().map(Strong::id)))
        });
        let Some((controller, Some(delegate))) = ready else { return };
        let from = put_up(PopoverId(waiting.id), controller, delegate, &waiting.parent, waiting.spec);
        if from != NIL {
            POPOVERS.with_borrow_mut(|p| {
                if let Some(ns) = p.get_mut(waiting.id as usize).and_then(Option::as_mut).and_then(|s| s.ns.as_mut())
                    && !ns.shown
                {
                    ns.from = Some(Strong::retain(from));
                    ns.shown = true;
                }
            });
            return;
        }
        waiting.tries += 1;
        if waiting.tries < RETRIES {
            crate::sys::dispatch_main_after(RETRY, move || retry(waiting));
        }
    }

    /// The topmost controller presenting from `window`, or NIL when nothing there can present. The walk
    /// back is over the controllers UIKit is done with: a popover closed a moment ago is animating out,
    /// and a sheet or alert of the system's that isn't the window's own is on its way out too, so a
    /// popover opened over one of them would be presented where UIKit refuses it.
    fn top_controller(window: Id) -> Id {
        // SAFETY: instance messages on live windows and controllers, on the main thread.
        unsafe {
            if window == NIL {
                return NIL;
            }
            let root: Id = send(window, sel!("rootViewController"), ());
            if root == NIL {
                return NIL;
            }
            let mut top = root;
            while top != NIL {
                let shown: Id = send(top, sel!("presentedViewController"), ());
                if shown == NIL {
                    break;
                }
                top = shown;
            }
            let mut here = top;
            for _ in 0..MAX_WALK {
                if here == NIL || here == root {
                    break;
                }
                let transient = send::<_, bool>(here, sel!("isKindOfClass:"), (class!("UIAlertController").0,));
                let busy = send::<_, bool>(here, sel!("isBeingDismissed"), ()) || send::<_, bool>(here, sel!("isBeingPresented"), ());
                if !transient && !busy {
                    break;
                }
                let up: Id = send(here, sel!("presentingViewController"), ());
                if up == NIL {
                    break;
                }
                here = up;
            }
            here
        }
    }

    /// Dismisses the shown popover: UIKit's completion, or the delegate's word for a sheet dragged
    /// down, finishes it up once it has animated out.
    pub(crate) fn close(id: PopoverId) {
        let from = POPOVERS.with_borrow(|p| p.get(id.0 as usize).and_then(Option::as_ref).and_then(|s| s.ns.as_ref()).and_then(|ns| ns.from.as_ref()).map(Strong::id));
        let Some(from) = from else { return };
        DISMISSING.with_borrow_mut(|d| d.push(id.0));
        // SAFETY: the controller this module presented from, on the main thread; UIKit copies the
        // block, which keeps its closure alive until the dismissal is over.
        unsafe {
            let done = dismissed_block().block();
            let _: () = send(from, sel!("dismissViewControllerAnimated:completion:"), (true, done.as_ptr()));
        }
    }

    thread_local! {
        /// The popovers dismissed and waiting for UIKit to finish animating them out, oldest first:
        /// one block serves every dismissal, and each call finishes the oldest that's waiting.
        static DISMISSING: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// The block a dismissal's completion calls: it finishes the popover that asked for it, with the
    /// app's `Cx` free by then.
    fn dismissed_block() -> &'static crate::sys::block::Callback {
        static BLOCK: OnceLock<crate::sys::block::Callback> = OnceLock::new();
        BLOCK.get_or_init(|| {
            crate::sys::block::Callback::new(|_: Id| {
                let next = DISMISSING.with_borrow_mut(|d| if d.is_empty() { None } else { Some(d.remove(0)) });
                if let Some(id) = next {
                    crate::task::on_main(move |cx| finish(cx, PopoverId(id)));
                }
            })
        })
    }

    /// Gives the popover the size its content laid out at: the controller's own size on a popover, and
    /// the sheet's detent it grows to on a phone.
    pub(crate) fn set_size(ns: &Ns, size: (f32, f32)) {
        // SAFETY: the controller this module made, on the main thread.
        unsafe {
            let _: () = send(ns.controller.id(), sel!("setPreferredContentSize:"), (CGSize { width: size.0 as f64, height: size.1 as f64 },));
        }
    }

    /// Lets go of the controller and the Coffee view it showed. The window that owns them closes
    /// right after, and takes the controller's view with it, so nothing here may take the view off it.
    pub(crate) fn teardown(ns: &Ns) {
        // SAFETY: the controller this module made, on the main thread.
        unsafe {
            let _: () = send(ns.controller.id(), sel!("setView:"), (NIL,));
        }
    }

    const ID: &std::ffi::CStr = c"coffeePopover";

    thread_local! {
        /// The popovers already reported as up: the presentation's completion and the controller's
        /// `viewDidAppear:` both say so, and the first of them is the one that counts.
        static APPEARED: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// The popover this delegate was made for.
    fn id_of(delegate: Id) -> PopoverId {
        PopoverId(objc::ivar_get(delegate, ID) as usize as u32)
    }

    /// The popover is up: its Coffee view takes the keys, so hardware presses reach the app without
    /// the sheet bringing the software keyboard up (a controller takes presses without conforming to
    /// `UITextInput`).
    fn appeared(id: PopoverId) {
        let first = APPEARED.with_borrow_mut(|a| {
            let first = !a.contains(&id.0);
            if first {
                a.push(id.0);
            }
            first
        });
        if !first {
            return;
        }
        crate::task::on_main(move |cx| {
            let Some(window) = POPOVERS.with_borrow(|p| p.get(id.0 as usize).and_then(Option::as_ref).map(|s| s.window)) else { return };
            let Some(content) = cx.windows.get(window.0 as usize) else { return };
            crate::platform::take_keys(content.platform.view.id());
            crate::platform::focus_changed(content.platform.view.id(), true);
        });
    }

    /// The delegate that finishes a popover up once the system has dismissed it. A sheet dragged down
    /// and a popover tapped away are told to two different delegates in UIKit, so both messages come
    /// here, and either one finishing the popover is all that happens.
    fn delegate_class() -> Class {
        static CLASS: OnceLock<usize> = OnceLock::new();
        Class(*CLASS.get_or_init(|| {
            extern "C" fn did_dismiss(this: Id, _: Sel, _: Id) {
                let id = id_of(this);
                crate::task::on_main(move |cx| {
                    let Some(window) = POPOVERS.with_borrow(|p| p.get(id.0 as usize).and_then(Option::as_ref).map(|s| s.window)) else {
                        return;
                    };
                    if let Some(content) = cx.windows.get(window.0 as usize) {
                        crate::platform::focus_changed(content.platform.view.id(), false);
                    }
                    finish(cx, id);
                });
            }
            ClassBuilder::new(c"CoffeePopoverDelegate", class!("NSObject"))
                .protocol(c"UIPopoverPresentationControllerDelegate")
                .ivar_ptr(ID)
                .method(sel!("presentationControllerDidDismiss:"), did_dismiss as *const c_void, c"v@:@")
                .method(sel!("popoverPresentationControllerDidDismissPopover:"), did_dismiss as *const c_void, c"v@:@")
                .register()
                .0 as usize
        }) as Id)
    }

    /// The controller a popover's Coffee view lives in when it had none: what is shown is the
    /// controller, so `viewDidAppear:` is the system's word that the popover is up, and the moment
    /// the view gets the keys. A presentation controller's delegate is never sent it.
    fn controller_class() -> Class {
        static CLASS: OnceLock<usize> = OnceLock::new();
        Class(*CLASS.get_or_init(|| {
            extern "C" fn did_appear(this: Id, _: Sel, animated: bool) {
                // SAFETY: the class this method is on and the receiver UIKit sent it to.
                unsafe {
                    let _: () = objc::send_super(this, class!("UIViewController"), sel!("viewDidAppear:"), (animated,));
                }
                appeared(id_of(this));
            }
            ClassBuilder::new(c"CoffeePopoverController", class!("UIViewController"))
                .ivar_ptr(ID)
                .method(sel!("viewDidAppear:"), did_appear as *const c_void, c"v@:B")
                .register()
                .0 as usize
        }) as Id)
    }

    /// `coffee popovers`: each open popover, read back from the controller itself.
    pub(crate) fn inspect() -> String {
        let mut out = String::new();
        POPOVERS.with_borrow(|p| {
            for (i, s) in p.iter().enumerate().filter_map(|(i, s)| s.as_ref().map(|s| (i, s))) {
                let a = s.spec.anchor;
                out += &format!("{i}  window {}  of window {}  {:?}  anchor {}×{} at ({}, {})", s.window.0, s.parent, s.spec.edge, a.w, a.h, a.x, a.y);
                match &s.ns {
                    None => out += "  not made yet\n",
                    Some(ns) => {
                        // SAFETY: the controller this module made, on the main thread.
                        let (style, size, presented): (isize, CGSize, bool) = unsafe {
                            let controller = ns.controller.id();
                            let shown: Id = send(controller, sel!("presentingViewController"), ());
                            (send(controller, sel!("modalPresentationStyle"), ()), send(controller, sel!("preferredContentSize"), ()), shown != NIL)
                        };
                        let style = match style {
                            7 => "popover",
                            1 => "page sheet",
                            _ => "other",
                        };
                        let shown = if presented { "shown" } else { "not shown: its window is not on screen" };
                        let hosted = unsafe {
                            // SAFETY: as above.
                            send::<_, Id>(ns.controller.id(), sel!("view"), ()) == ns.view.id()
                        };
                        let hosted = if hosted { "" } else { "  (view is NOT in its controller)" };
                        out += &format!("  {style}  content {}×{}  {shown}{hosted}\n", size.width, size.height);
                    }
                }
            }
        });
        if out.is_empty() { "no popover is open\n".into() } else { out }
    }
}

#[cfg(target_os = "ios")]
pub(crate) use uikit::*;
