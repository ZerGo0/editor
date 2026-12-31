//! What `StatusItem::system_menu()` changes: a panel shown, placed and taken down as the system's own
//! menu bar panels are.
//!
//! The Coffee window and its panel are made the first time the item opens and kept from then on, so the
//! view keeps its state. Between openings the window is asleep: nothing it is asked to draw is drawn, its
//! pixels are freed, and no monitor, observer or timer is left. The panel is a transparent window bigger
//! than what it shows, placed once per opening; in it the glass and the Coffee view lie side by side at the
//! root's laid-out size, so content that grows moves neither the panel nor the glass's own shadow, which
//! needs the margin.

use super::*;

/// The panel's widest content, unless `.size(..)` asks for more.
const WIDEST: f64 = 458.0;
/// What the tallest content leaves of its screen's height.
const HEIGHT_LEFT: f64 = 100.0;
/// The transparent margin at the content's sides and below it, where the glass's shadow falls.
const MARGIN: f64 = 32.0;
/// The margin above it: the content starts one point under the menu bar.
const TOP_MARGIN: f64 = 1.0;
/// How much wider than its button an item is on each side, where the system has expanded sessions.
const ITEM_PADDING: f64 = 10.0;
/// Seconds the panel fades out over, linearly.
const FADE_SECS: f64 = 0.238;

/// `NSGlassEffectView`'s regular variant, and the value of its adaptive appearance that keeps it from
/// following what is behind it.
const GLASS_REGULAR: isize = 1;
const GLASS_NOT_ADAPTIVE: isize = 1;

/// The window an item's openings share, and the panel around its view.
pub(super) struct Kept {
    window: WindowId,
    /// What the window was made with: an item given another size or other keys gets another window.
    size: (f32, f32),
    own_chords: Vec<String>,
    /// `None` until the item is first shown, and in headless runs.
    panel: Option<Panel>,
}

pub(super) struct Panel {
    panel: Strong,
    material: Strong,
    view: Strong,
    /// The `NSStatusItemNavigationController` that has the keyboard while the panel is up.
    capture: Option<Strong>,
    /// The button was lit here, not by an expanded session, so it is put out here.
    lit: bool,
}

/// Where an item is: its own frame, its screen's, and the y the panel hangs from, in screen coordinates.
struct Spot {
    item: CGRect,
    screen: CGRect,
    top: f64,
}

/// The most the content may take of `screen`, for an item of `.size(..)` `size`.
fn room(size: (f32, f32), screen: CGRect) -> CGSize {
    CGSize {
        width: WIDEST.max(size.0 as f64).min(screen.size.width),
        height: (screen.size.height - HEIGHT_LEFT).max(1.0).min(screen.size.height),
    }
}

/// The panel's size for content of up to `room`.
fn panel_size(room: CGSize) -> CGSize {
    CGSize { width: room.width + MARGIN * 2.0, height: room.height + TOP_MARGIN + MARGIN }
}

/// The panel's frame, and its `content`'s in it (up from its bottom-left corner). The content starts at
/// the item's leading edge if it fits on the screen from there, and else ends at its trailing one.
fn arrange(spot: &Spot, room: CGSize, content: CGSize, right_to_left: bool) -> (CGRect, CGRect) {
    let size = panel_size(room);
    let (left, right) = (spot.item.origin.x, spot.item.origin.x + spot.item.size.width);
    let from_left = if right_to_left {
        right - content.width < spot.screen.origin.x
    } else {
        left + content.width <= spot.screen.origin.x + spot.screen.size.width
    };
    let x = if from_left { left - MARGIN } else { right + MARGIN - size.width };
    let frame = CGRect::new(x, spot.top - size.height, size.width, size.height);
    (frame, content_rect(size, content, from_left))
}

/// Where `content` is in a panel of `size`: against the left margin or the right one, under the top one.
fn content_rect(size: CGSize, content: CGSize, from_left: bool) -> CGRect {
    let x = if from_left { MARGIN } else { (size.width - MARGIN - content.width).max(MARGIN) };
    CGRect::new(x, size.height - TOP_MARGIN - content.height, content.width, content.height)
}

/// Whether the system opens an item's own interface in expanded sessions (macOS 27), which light the
/// button and tell the item's delegate when to show and hide it. Before that the button's action does.
pub(crate) fn has_sessions() -> bool {
    // SAFETY: a class message to a class every macOS has.
    unsafe { class!("NSStatusItem").send(sel!("instancesRespondToSelector:"), (Sel::named("setExpandedInterfaceDelegate:"),)) }
}

/// The expanded session `item` is in, if it is in one.
pub(super) fn session(item: Id) -> Option<Strong> {
    let get = Sel::named("expandedInterfaceSession");
    if !responds(item, get) {
        return None;
    }
    // SAFETY: a getter of a live NSStatusItem, on the main thread.
    let session: Id = unsafe { send(item, get, ()) };
    (session != NIL).then(|| Strong::retain(session))
}

/// Has the system open and close `item` through `target`, its expanded interface delegate. `false` on a
/// system without sessions, whose button's action does it.
pub(super) unsafe fn attach(item: Id, target: Id) -> bool {
    let set = Sel::named("setExpandedInterfaceDelegate:");
    if !responds(item, set) {
        return false;
    }
    // SAFETY: a live NSStatusItem and its target, which outlives the item, on the main thread.
    unsafe {
        let _: () = send(item, set, (target,));
    }
    true
}

/// Ends `item`'s session and lets go of its delegate, as it leaves the menu bar.
pub(super) unsafe fn detach(item: Id) {
    let set = Sel::named("setExpandedInterfaceDelegate:");
    if responds(item, set) {
        // SAFETY: as in `attach`.
        unsafe {
            let _: () = send(item, set, (NIL,));
        }
        cancel(item);
    }
}

/// Ends the expanded session `item` is in; its delegate then hears that it ended. `false` if in none.
fn cancel(item: Id) -> bool {
    let Some(session) = session(item) else { return false };
    let cancel = Sel::named("cancel");
    // SAFETY: a no-argument method of a live session, on the main thread.
    responds(session.id(), cancel) && {
        let _: () = unsafe { send(session.id(), cancel, ()) };
        true
    }
}

/// How tall the menu bar is on `screen`, from the window server.
unsafe fn menu_bar_height(screen: Id) -> Option<f64> {
    let height_of = crate::sys::dyld::symbol(c"SLSGetDisplayMenubarHeight")?;
    // SAFETY: SkyLight's `CGError (CGDirectDisplayID, uint32_t *)`; the screen is live, on the main thread.
    unsafe {
        let height_of: extern "C" fn(u32, *mut u32) -> i32 = std::mem::transmute(height_of);
        let description: Id = send(screen, sel!("deviceDescription"), ());
        let number: Id = send(description, sel!("objectForKey:"), (nsstring("NSScreenNumber"),));
        if number == NIL {
            return None;
        }
        let mut height = 0;
        (height_of(send(number, sel!("unsignedIntValue"), ()), &mut height) == 0).then_some(height as f64)
    }
}

/// Where `item` is, or `None` while it is on no screen.
unsafe fn spot(item: Id) -> Option<Spot> {
    // SAFETY: live NSStatusItem, its button, window and screen, on the main thread.
    unsafe {
        let button: Id = send(item, sel!("button"), ());
        let window: Id = if button == NIL { NIL } else { send(button, sel!("window"), ()) };
        let screen: Id = if window == NIL { NIL } else { send(window, sel!("screen"), ()) };
        if screen == NIL {
            return None;
        }
        let on: CGRect = send(screen, sel!("frame"), ());
        let around: CGRect = send(window, sel!("frame"), ());
        let meets = |a: f64, a_len: f64, b: f64, b_len: f64| a < b + b_len && b < a + a_len;
        if !meets(around.origin.x, around.size.width, on.origin.x, on.size.width) || !meets(around.origin.y, around.size.height, on.origin.y, on.size.height) {
            return None;
        }
        if !has_sessions() {
            let (item, ..) = button_geometry(button)?;
            return Some(Spot { item, screen: on, top: item.origin.y + 1.0 });
        }
        let bounds: CGRect = send(button, sel!("bounds"), ());
        let (w, h) = (bounds.size.width + ITEM_PADDING * 2.0, bounds.size.height);
        let item = CGRect::new(around.origin.x + (around.size.width - w) / 2.0, around.origin.y + (around.size.height - h) / 2.0, w, h);
        let top = menu_bar_height(screen).map_or(item.origin.y, |bar| on.origin.y + on.size.height - bar);
        Some(Spot { item, screen: on, top })
    }
}

/// The frame of the screen with the menu bar, for content laid out before its item is anywhere.
fn main_screen() -> CGRect {
    // SAFETY: AppKit getters on the main thread; the first screen is the one with the menu bar.
    unsafe {
        let screens: Id = class!("NSScreen").send(sel!("screens"), ());
        let screen: Id = send(screens, sel!("firstObject"), ());
        if screen == NIL { CGRect::new(0.0, 0.0, 1512.0, 982.0) } else { send(screen, sel!("frame"), ()) }
    }
}

/// Whether item `id` was made with `.system_menu()`.
pub(super) fn is(id: StatusItemId) -> bool {
    STATUS_ITEMS.with_borrow(|items| items.get(id.0 as usize).and_then(Option::as_ref).is_some_and(|s| s.spec.system_menu))
}

/// Whether `window` is one a `.system_menu()` item's panel shows.
pub(crate) fn is_system_menu(window: WindowId) -> bool {
    STATUS_ITEMS.with_borrow(|items| items.iter().flatten().any(|s| s.kept.as_ref().is_some_and(|k| k.window == window)))
}

/// The window `s` kept, if its next opening would make the same one.
fn reusable(s: &State) -> Option<WindowId> {
    s.kept.as_ref().filter(|k| k.size == s.spec.size && k.own_chords == s.spec.own_chords).map(|k| k.window)
}

/// Opens `id`'s panel, its window kept from the last opening unless this is the first.
pub(super) fn open(cx: &mut Cx, id: StatusItemId) -> Option<WindowId> {
    let (open, kept, live) = STATUS_ITEMS.with_borrow(|items| {
        let s = items.get(id.0 as usize)?.as_ref()?;
        Some((s.open.as_ref().map(|o| (o.window, o.closing)), reusable(s), s.ns.is_some()))
    })?;
    if let Some((window, false)) = open {
        return Some(window);
    }
    if let Some((window, true)) = open {
        crate::popover::close_over(cx, window);
    }
    let window = match kept.filter(|w| cx.windows.get(w.0 as usize).is_some_and(|w| !w.closing)) {
        Some(window) => window,
        None => make(cx, id)?,
    };
    STATUS_ITEMS.with_borrow_mut(|items| {
        let s = items.get_mut(id.0 as usize)?.as_mut()?;
        s.open = Some(OpenPopover::new(window, &s.spec));
        Some(())
    })?;
    if live {
        crate::sys::run_loop_soon(move || crate::task::on_main(move |cx| present(cx, id)));
    } else {
        cx.set_asleep(window.0 as usize, false);
        tell(id, true);
    }
    Some(window)
}

/// Makes the window `id`'s openings share.
fn make(cx: &mut Cx, id: StatusItemId) -> Option<WindowId> {
    let old = STATUS_ITEMS.with_borrow_mut(|items| items.get_mut(id.0 as usize)?.as_mut()?.kept.take());
    if let Some(old) = old {
        forget(cx, old);
    }
    let (window, spec) = make_window(cx, id)?;
    set_room(cx, window, room(spec.size, main_screen()));
    STATUS_ITEMS.with_borrow_mut(|items| {
        items.get_mut(id.0 as usize)?.as_mut()?.kept = Some(Kept { window, size: spec.size, own_chords: spec.own_chords, panel: None });
        Some(window)
    })
}

/// The window `kept` keeps.
pub(super) fn window(kept: &Kept) -> WindowId {
    kept.window
}

/// Takes down a kept panel and closes its window.
pub(super) fn forget(cx: &mut Cx, kept: Kept) {
    if let Some(panel) = kept.panel {
        take_down(panel);
    }
    cx.close_window(kept.window);
}

/// Takes out `kept`'s panel, for [`take_down`] as its item leaves the menu bar with no `Cx` to close the
/// window by.
pub(super) fn take_panel(kept: &mut Kept) -> Option<Panel> {
    kept.panel.take()
}

/// Takes `panel` off the screen for good, its view handed back.
pub(super) fn take_down(panel: Panel) {
    release_keyboard(panel.capture);
    // SAFETY: the panel this module made and the views in it, on the main thread.
    unsafe {
        let _: () = send(panel.panel.id(), sel!("orderOut:"), (NIL,));
        set_appearance_active(panel.panel.id(), false);
        let _: () = send(panel.view.id(), sel!("removeFromSuperview"), ());
        let _: () = send(panel.panel.id(), sel!("setContentView:"), (NIL,));
    }
}

/// Lets `window`'s root be as big as `most`, and no bigger.
fn set_room(cx: &mut Cx, window: WindowId, most: CGSize) {
    let most = Some(crate::geom::Size { w: most.width as f32, h: most.height as f32 });
    let Some(w) = cx.windows.get_mut(window.0 as usize) else { return };
    if w.panel_room != most {
        w.panel_room = most;
        w.needs_layout = true;
        cx.request_frame(window.0 as usize);
    }
}

/// The glass a system menu lies on, or the menu material where there is none.
unsafe fn material(frame: CGRect) -> Id {
    // SAFETY: AppKit view construction on the main thread; every private setter is checked first, and
    // takes the NSInteger or object its method's type encoding says.
    unsafe {
        if !glass_available() {
            let effect: Id = send(class!("NSVisualEffectView").0, sel!("alloc"), ());
            let effect: Id = send(effect, sel!("initWithFrame:"), (frame,));
            let _: () = send(effect, sel!("setMaterial:"), (MATERIAL_MENU,));
            let _: () = send(effect, sel!("setBlendingMode:"), (BLENDING_BEHIND_WINDOW,));
            let _: () = send(effect, sel!("setState:"), (STATE_ACTIVE,));
            let _: () = send(effect, sel!("setWantsLayer:"), (true,));
            round(effect);
            return effect;
        }
        let glass: Id = send(class!("NSGlassEffectView").0, sel!("alloc"), ());
        let glass: Id = send(glass, sel!("initWithFrame:"), (frame,));
        let _: () = send(glass, sel!("setStyle:"), (0isize,));
        for (set, value) in [("set_variant:", GLASS_REGULAR), ("set_adaptiveAppearance:", GLASS_NOT_ADAPTIVE)] {
            if responds(glass, Sel::named(set)) {
                let _: () = send(glass, Sel::named(set), (value,));
            }
        }
        if responds(glass, Sel::named("set_subvariant:")) {
            let _: () = send(glass, Sel::named("set_subvariant:"), (nsstring("menu"),));
        }
        let _: () = send(glass, sel!("setCornerRadius:"), (PANEL_CORNER_RADIUS,));
        glass
    }
}

/// Clips `view` to the menu's continuous corners.
unsafe fn round(view: Id) {
    // SAFETY: a live, layer-backed view, on the main thread.
    unsafe {
        let layer: Id = send(view, sel!("layer"), ());
        if layer != NIL {
            let _: () = send(layer, sel!("setCornerRadius:"), (PANEL_CORNER_RADIUS,));
            let _: () = send(layer, sel!("setCornerCurve:"), (nsstring("continuous"),));
            let _: () = send(layer, sel!("setMasksToBounds:"), (true,));
        }
    }
}

/// Builds the panel around `view`, off screen, with room for content of up to `most`.
unsafe fn build(id: StatusItemId, view: Strong, most: CGSize, content: CGSize) -> Panel {
    // SAFETY: AppKit construction on the main thread around a live Coffee view.
    unsafe {
        let size = panel_size(most);
        let panel = new_panel(Some(id), (size.width, size.height));
        let _: () = send(panel.id(), sel!("setHasShadow:"), (!has_sessions(),));
        let container: Id = send(class!("NSView").0, sel!("alloc"), ());
        let container: Id = send(container, sel!("initWithFrame:"), (CGRect::new(0.0, 0.0, size.width, size.height),));
        let at = content_rect(size, content, true);
        let material = Strong::own(material(at));
        let _: () = send(container, sel!("addSubview:"), (material.id(),));
        let _: () = send(view.id(), sel!("removeFromSuperview"), ());
        let _: () = send(view.id(), sel!("setAutoresizingMask:"), (0usize,));
        let _: () = send(view.id(), sel!("setFrame:"), (at,));
        let _: () = send(container, sel!("addSubview:"), (view.id(),));
        round(view.id());
        let _: () = send(panel.id(), sel!("setContentView:"), (container,));
        let _: () = send(container, sel!("release"), ());
        Panel { panel, material, view, capture: None, lit: false }
    }
}

/// Makes `id`'s panel if it has none yet, around the view of its kept window.
fn built(cx: &mut Cx, id: StatusItemId, screen: CGRect) -> Option<Strong> {
    let (window, size, panel) = STATUS_ITEMS.with_borrow(|items| {
        let s = items.get(id.0 as usize)?.as_ref()?;
        let k = s.kept.as_ref()?;
        Some((k.window, k.size, k.panel.as_ref().map(|p| p.panel.clone())))
    })?;
    if panel.is_some() {
        return panel;
    }
    let w = cx.windows.get(window.0 as usize)?;
    // SAFETY: the live Coffee view of an open window, on the main thread.
    let made = unsafe { build(id, w.platform.view.clone(), room(size, screen), w.size) };
    let panel = made.panel.clone();
    STATUS_ITEMS.with_borrow_mut(|items| {
        items.get_mut(id.0 as usize)?.as_mut()?.kept.as_mut()?.panel = Some(made);
        Some(panel)
    })
}

/// Wakes and draws `window`, which `id`'s opening shows. `false` if the app, which draws it, closed the
/// panel or removed the item doing so: there is nothing left to show.
fn draw(cx: &mut Cx, id: StatusItemId, window: WindowId) -> bool {
    let opening = || {
        STATUS_ITEMS.with_borrow(|items| {
            let open = items.get(id.0 as usize)?.as_ref()?.open.as_ref()?;
            (!open.closing).then_some(open.generation)
        })
    };
    let before = opening();
    cx.set_asleep(window.0 as usize, false);
    cx.draw_now(window);
    before.is_some() && opening() == before
}

/// The panel of `id`'s open view, drawn but never put on screen: a retained NSPanel, or null
/// if it closed as it was drawn.
pub(super) fn hidden_panel(cx: &mut Cx, id: StatusItemId, window: WindowId) -> Id {
    if !draw(cx, id, window) {
        return NIL;
    }
    match built(cx, id, main_screen()) {
        // SAFETY: a live panel, on the main thread; the caller owns the reference.
        Some(panel) => unsafe { send(panel.id(), sel!("retain"), ()) },
        None => NIL,
    }
}

/// Puts `id`'s panel under its item with `content` in it. While the item is on no screen the panel
/// stays where it is.
fn place(id: StatusItemId, content: CGSize) {
    let found = STATUS_ITEMS.with_borrow(|items| {
        let s = items.get(id.0 as usize)?.as_ref()?;
        let k = s.kept.as_ref()?;
        let p = k.panel.as_ref()?;
        Some((s.ns.as_ref().map(|ns| ns.item.clone()), k.size, p.panel.clone(), p.material.clone(), p.view.clone()))
    });
    let Some((item, size, panel, material, view)) = found else { return };
    // SAFETY: live AppKit objects this module made, on the main thread.
    unsafe {
        let now: CGRect = send(panel.id(), sel!("frame"), ());
        let (frame, at) = match item.and_then(|item| spot(item.id())) {
            Some(spot) => {
                let app: Id = class!("NSApplication").send(sel!("sharedApplication"), ());
                let direction: isize = send(app, sel!("userInterfaceLayoutDirection"), ());
                arrange(&spot, room(size, spot.screen), content, direction == 1)
            }
            None => (now, content_rect(now.size, content, true)),
        };
        if frame != now {
            let _: () = send(panel.id(), sel!("setFrame:display:"), (frame, false));
        }
        for v in [material, view] {
            if send::<_, CGRect>(v.id(), sel!("frame"), ()) != at {
                let _: () = send(v.id(), sel!("setFrame:"), (at,));
            }
        }
        if send(panel.id(), sel!("hasShadow"), ()) {
            let _: () = send(panel.id(), sel!("invalidateShadow"), ());
        }
    }
}

/// `window`'s root laid out at `content`, in a frame about to be drawn: its panel takes that size with it.
pub(crate) fn content_sized(window: WindowId, content: CGSize) {
    let id = STATUS_ITEMS.with_borrow(|items| {
        items.iter().position(|s| s.as_ref().and_then(|s| s.kept.as_ref()).is_some_and(|k| k.window == window))
    });
    if let Some(i) = id {
        place(StatusItemId(i as u32), content);
    }
}

/// The item moved, its button changed size, or the screens changed: the panel follows it, and goes if the
/// item is on no screen any more.
pub(super) fn geometry_changed(cx: &mut Cx, id: StatusItemId, screens: bool) {
    let found = STATUS_ITEMS.with_borrow(|items| {
        let s = items.get(id.0 as usize)?.as_ref()?;
        let open = s.open.as_ref().filter(|o| !o.closing && o.ns.is_some())?;
        Some((open.window, s.kept.as_ref()?.size, s.ns.as_ref()?.item.clone()))
    });
    let Some((window, size, item)) = found else { return };
    // SAFETY: live NSStatusItem on the main thread.
    match unsafe { spot(item.id()) } {
        Some(spot) => {
            set_room(cx, window, room(size, spot.screen));
            if let Some(w) = cx.windows.get(window.0 as usize) {
                place(id, w.size);
            }
        }
        None if screens => close(cx, id),
        None => {}
    }
}

/// Shows `id`'s panel under its item, its content drawn first.
fn present(cx: &mut Cx, id: StatusItemId) {
    let found = STATUS_ITEMS.with_borrow(|items| {
        let s = items.get(id.0 as usize)?.as_ref()?;
        let open = s.open.as_ref().filter(|o| !o.closing && o.ns.is_none())?;
        let ns = s.ns.as_ref()?;
        Some((open.window, s.kept.as_ref()?.size, open.behavior, ns.item.clone(), ns.target.clone()))
    });
    let Some((window, size, behavior, item, target)) = found else { return };
    // SAFETY: live NSStatusItem on the main thread.
    let Some(spot) = (unsafe { spot(item.id()) }) else { return close(cx, id) };
    let Some(panel) = built(cx, id, spot.screen) else { return close(cx, id) };
    set_room(cx, window, room(size, spot.screen));
    if !draw(cx, id, window) {
        return;
    }
    let Some(w) = cx.windows.get(window.0 as usize) else { return };
    let view = w.platform.view.clone();
    place(id, w.size);

    let sessions = has_sessions();
    let p = panel.id();
    // SAFETY: live AppKit objects on the main thread.
    let (local_monitor, global_monitor, capture, lit) = unsafe {
        let _: () = class!("NSAnimationContext").send(sel!("beginGrouping"), ());
        let context: Id = class!("NSAnimationContext").send(sel!("currentContext"), ());
        let _: () = send(context, sel!("setDuration:"), (0.0f64,));
        let _: () = send(send::<_, Id>(p, sel!("animator"), ()), sel!("setAlphaValue:"), (1.0f64,));
        let _: () = class!("NSAnimationContext").send(sel!("endGrouping"), ());
        set_appearance_active(p, true);
        let capture = if sessions {
            let _: () = send(p, sel!("orderFront:"), (NIL,));
            let _: bool = send(p, sel!("makeFirstResponder:"), (view.id(),));
            crate::platform::focus_changed(view.id(), true);
            capture_keyboard(item.id())
        } else {
            observe_key(target.id(), p);
            let _: () = send(p, sel!("makeKeyAndOrderFront:"), (NIL,));
            let _: bool = send(p, sel!("makeFirstResponder:"), (view.id(),));
            None
        };
        let lit = session(item.id()).is_none();
        if lit {
            set_button_highlighted(item.id(), true);
        }
        let (local, global) = install_monitors(id, behavior);
        install_dismiss_observers(target.id());
        observe_geometry(target.id(), item.id());
        (local, global, capture, lit)
    };
    STATUS_ITEMS.with_borrow_mut(|items| {
        let s = items.get_mut(id.0 as usize)?.as_mut()?;
        s.open.as_mut()?.ns = Some(PanelNs { panel, view, local_monitor, global_monitor, shown: true });
        let kept = s.kept.as_mut()?.panel.as_mut()?;
        (kept.capture, kept.lit) = (capture, lit);
        Some(())
    });
    tell(id, true);
}

/// Has `target` told when `item`'s button or the window it is in moves, or the screens change.
unsafe fn observe_geometry(target: Id, item: Id) {
    // SAFETY: live objects and the default notification center, on the main thread; `stop_capture` ends it.
    unsafe {
        let center: Id = class!("NSNotificationCenter").send(sel!("defaultCenter"), ());
        let button: Id = send(item, sel!("button"), ());
        let _: () = send(button, sel!("setPostsFrameChangedNotifications:"), (true,));
        let window: Id = send(button, sel!("window"), ());
        for (name, object) in [
            ("NSViewFrameDidChangeNotification", button),
            ("NSWindowDidMoveNotification", window),
            ("NSWindowDidResizeNotification", window),
            ("NSWindowDidChangeScreenNotification", window),
            ("NSWindowDidChangeBackingPropertiesNotification", window),
            ("NSWindowDidChangeOcclusionStateNotification", window),
        ] {
            let _: () = send(center, sel!("addObserver:selector:name:object:"), (target, sel!("geometryChanged:"), nsstring(name), object));
        }
        let name = nsstring("NSApplicationDidChangeScreenParametersNotification");
        let _: () = send(center, sel!("addObserver:selector:name:object:"), (target, sel!("screensChanged:"), name, NIL));
    }
}

/// Gives `item` the keyboard, as a menu has it, until [`release_keyboard`].
unsafe fn capture_keyboard(item: Id) -> Option<Strong> {
    let class = objc::class_named(c"NSStatusItemNavigationController")?;
    let init = Sel::named("initWithStatusItem:observeEvents:");
    // SAFETY: a private class and initializer, both looked up first, with a live NSStatusItem, on the main thread.
    unsafe {
        if !send::<_, bool>(class, sel!("instancesRespondToSelector:"), (init,)) {
            return None;
        }
        let made: Id = send(class, sel!("alloc"), ());
        let made: Id = send(made, init, (item, false));
        (made != NIL).then(|| Strong::own(made))
    }
}

fn release_keyboard(capture: Option<Strong>) {
    let invalidate = Sel::named("invalidate");
    if let Some(capture) = capture
        && responds(capture.id(), invalidate)
    {
        // SAFETY: a no-argument method of the live controller, on the main thread.
        unsafe {
            let _: () = send(capture.id(), invalidate, ());
        }
    }
}

/// Closes `id`'s panel, through the session it is in if there is one: the system then says how it ends.
pub(super) fn close(cx: &mut Cx, id: StatusItemId) {
    let item = STATUS_ITEMS.with_borrow(|items| Some(items.get(id.0 as usize)?.as_ref()?.ns.as_ref()?.item.clone()));
    if !item.is_some_and(|item| cancel(item.id())) {
        end(cx, id, true);
    }
}

/// Lets go of the events, the keyboard and the button at once, then fades the panel out with its popovers and
/// puts it away.
pub(super) fn end(cx: &mut Cx, id: StatusItemId, animated: bool) {
    tell(id, false);
    let taken = STATUS_ITEMS.with_borrow_mut(|items| {
        let s = items.get_mut(id.0 as usize)?.as_mut()?;
        let open = s.open.as_mut().filter(|o| !o.closing)?;
        open.closing = true;
        let mut ns = open.ns.take();
        if let Some(ns) = &mut ns {
            stop_capture(ns, s.ns.as_ref().map(|ns| ns.target.id()));
        }
        let kept = s.kept.as_mut().and_then(|k| k.panel.as_mut());
        let held = kept.map(|p| (p.capture.take(), std::mem::take(&mut p.lit)));
        Some((open.generation, open.window, ns, held, s.ns.as_ref().map(|ns| ns.item.clone())))
    });
    let Some((generation, window, ns, held, item)) = taken else { return };
    let (capture, lit) = held.unwrap_or_default();
    release_keyboard(capture);
    // SAFETY: live NSStatusItem, panel and view, on the main thread.
    unsafe {
        if let Some(item) = item.filter(|_| lit) {
            set_button_highlighted(item.id(), false);
        }
        if let Some(ns) = ns {
            crate::platform::focus_changed(ns.view.id(), false);
            if animated && !crate::platform::reduce_motion() {
                let _: () = class!("NSAnimationContext").send(sel!("beginGrouping"), ());
                let context: Id = class!("NSAnimationContext").send(sel!("currentContext"), ());
                let _: () = send(context, sel!("setDuration:"), (FADE_SECS,));
                let linear: Id = class!("CAMediaTimingFunction").send(sel!("functionWithName:"), (nsstring("linear"),));
                let _: () = send(context, sel!("setTimingFunction:"), (linear,));
                let mut fading = crate::popover::leave(window);
                fading.push(ns.panel);
                for window in fading {
                    let _: () = send(send::<_, Id>(window.id(), sel!("animator"), ()), sel!("setAlphaValue:"), (0.0f64,));
                }
                let _: () = class!("NSAnimationContext").send(sel!("endGrouping"), ());
                crate::sys::run_loop_after(FADE_SECS + 0.03, move || {
                    crate::task::on_main(move |cx| finish_popover_if(cx, id, generation));
                });
                return;
            }
        }
    }
    put_away(cx, id);
}

/// Takes the panel and its popovers off the screen and puts its window to sleep until it opens again.
pub(super) fn put_away(cx: &mut Cx, id: StatusItemId) {
    let taken = STATUS_ITEMS.with_borrow_mut(|items| {
        let s = items.get_mut(id.0 as usize)?.as_mut()?;
        let open = s.open.take()?;
        Some((open.window, s.kept.as_ref().and_then(|k| k.panel.as_ref()).map(|p| p.panel.clone())))
    });
    let Some((window, panel)) = taken else { return };
    crate::popover::close_over(cx, window);
    if let Some(panel) = panel {
        // SAFETY: the panel this module made, on the main thread.
        unsafe {
            let _: () = send(panel.id(), sel!("orderOut:"), (NIL,));
            set_appearance_active(panel.id(), false);
        }
    }
    cx.set_asleep(window.0 as usize, true);
}

/// Whether a click on `id`'s own button closes its panel wherever it is heard: a session's button does
/// nothing by itself while the session lasts.
pub(super) fn button_closes(id: StatusItemId) -> bool {
    has_sessions() && is(id)
}

/// Which of the `popovers` over a system menu takes a key press, or `None` for the panel: the one editing
/// text, unless the panel is and was clicked last or has the key window, then one that handles the key while
/// the panel edits none.
fn key_taker(popovers: &[Takes], panel: Takes, panel_first: bool) -> Option<usize> {
    if panel.edits && panel_first {
        return None;
    }
    let editing = popovers.iter().position(|p| p.edits);
    if editing.is_some() || panel.edits { editing } else { popovers.iter().position(|p| p.handles) }
}

/// What `chord` does to text being edited in a panel or its popover, which the Edit menu may not reach: a
/// session's keys go to no key window, and an app that is only a menu bar item may have no such menu.
fn edit_action(chord: &str) -> Option<Sel> {
    Some(match chord {
        "cmd-a" => sel!("selectAll:"),
        "cmd-c" => sel!("copy:"),
        "cmd-v" => sel!("paste:"),
        "cmd-x" => sel!("cut:"),
        "cmd-z" => sel!("undo:"),
        _ => return None,
    })
}

thread_local! {
    /// Whether the last click went to the panel rather than a popover over it: no window of a session is key.
    static PANEL_CLICKED: Cell<bool> = const { Cell::new(false) };
}

/// An event this app receives while a system menu's panel is up, or `None` if none is: Escape and a click
/// outside the content and its popovers close it. In a session the panel isn't key, so each key press is
/// passed here to it or to the popover that takes it.
pub(super) fn local_event(event: Id, kind: isize, window: Id, code: u16) -> Option<Id> {
    let (id, content, panel, view, item, behavior) = STATUS_ITEMS.with(|c| {
        let items = c.try_borrow().ok()?;
        items.iter().enumerate().find_map(|(i, s)| {
            let s = s.as_ref().filter(|s| s.spec.system_menu)?;
            let open = s.open.as_ref().filter(|o| !o.closing)?;
            let ns = open.ns.as_ref()?;
            Some((StatusItemId(i as u32), open.window, ns.panel.clone(), ns.view.clone(), s.ns.as_ref()?.item.clone(), open.behavior))
        })
    })?;
    let close = || crate::task::on_main(move |cx| cx.close_status_item_popover(id));
    let p = panel.id();
    let popovers = crate::popover::shown_over(content);
    let in_popover = popovers.iter().any(|(_, w, _)| w.id() == window);
    // SAFETY: the live event AppKit is delivering and live objects, on the main thread.
    unsafe {
        if kind == EVENT_KEY_DOWN {
            if code == KEY_ESCAPE {
                let held: usize = class!("NSEvent").send(sel!("pressedMouseButtons"), ());
                if held & 1 == 0 {
                    close();
                }
                return Some(NIL);
            }
            let sessions = has_sessions();
            if !sessions && window != p && !in_popover {
                return Some(event);
            }
            let chord = crate::input::chord_string(&crate::platform::key_name(event), crate::platform::mods_of(event));
            let in_popovers: Vec<Takes> = popovers.iter().map(|(id, window, view)| takes(window.id(), view.id(), *id, &chord)).collect();
            let in_panel = takes(p, view.id(), content, &chord);
            let popover = key_taker(&in_popovers, in_panel, window == p || sessions && PANEL_CLICKED.get());
            let (to, view, edits) = match popover {
                Some(i) => (popovers[i].1.id(), popovers[i].2.id(), in_popovers[i].edits),
                None => (p, view.id(), in_panel.edits),
            };
            if edits
                && let Some(action) = edit_action(&chord)
                && !crate::platform::keeps_chord(to, &chord, false)
            {
                let editor = native_editor(to).unwrap_or(view);
                let _: bool = send(editor, sel!("tryToPerform:with:"), (action, NIL));
                return Some(NIL);
            }
            crate::platform::native::hand_back_first_responder(view);
            if popover.is_none() && (code == KEY_LEFT || code == KEY_RIGHT) && (window == p || sessions) && step_to_neighbor(p, code == KEY_RIGHT) {
                return Some(NIL);
            }
            let delivered = if popover.is_some() { window == to } else { !sessions };
            if delivered {
                return Some(event);
            }
            if !send::<_, bool>(to, sel!("performKeyEquivalent:"), (event,)) {
                let _: () = send(to, sel!("sendEvent:"), (event,));
            }
            return Some(NIL);
        }
        PANEL_CLICKED.set(window == p);
        if in_popover {
            return Some(event);
        }
        if behavior == PopoverBehavior::ApplicationDefined {
            return Some(event);
        }
        let button: Id = send(item.id(), sel!("button"), ());
        let button_window: Id = if button == NIL { NIL } else { send(button, sel!("window"), ()) };
        if window == p {
            let at: CGPoint = send(event, sel!("locationInWindow"), ());
            if !rect_contains(send(view.id(), sel!("frame"), ()), at) {
                close();
            }
        } else if window != NIL && window == button_window {
            if has_sessions() {
                close();
                return Some(NIL);
            }
        } else {
            close();
        }
        Some(event)
    }
}
