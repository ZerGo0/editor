//! Native UIKit views hosted in a Coffee window, placed where layout put their nodes.
//!
//! The same containment, placement and diffing as the AppKit side in `native.rs`: each view sits in
//! its own `CoffeeClip` container, sized to the part of the node its clips let show plus `BLEED`,
//! so a control half scrolled out is cut exactly where Coffee cuts its own drawing and can't be
//! touched outside that part, while a focus ring, a switch's shadow or a glass view's edge still
//! shows wherever Coffee's clips would let it. Containers live in one view over the Metal view, or
//! for `.below()` nodes one under it. Everything written to UIKit is compared with the last write,
//! never read back, so an unchanged frame touches nothing.
//!
//! UIKit's views take their own touches, menus and text input, so a `UISwitch` or `UITextField` here
//! behaves exactly as it does in a UIKit app; what Coffee does is place them, keep their value in
//! step with the app, and turn their changes into `on_change`.

use super::*;
use crate::app::Cx;
use crate::event::Phase;
use crate::sys::objc::{self, send, Class, ClassBuilder, Id, Sel, Strong, NIL};
use crate::sys::{nsstring, string_from, CGPoint, CGRect, CGSize};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::OnceLock;

#[link(name = "UIKit", kind = "framework")]
unsafe extern "C" {
    fn UIGraphicsBeginImageContextWithOptions(size: CGSize, opaque: bool, scale: f64);
    fn UIGraphicsGetImageFromCurrentImageContext() -> Id;
    fn UIGraphicsEndImageContext();
}

/// `UIControlEvent`s, `UIControlState`s, `UIActivityIndicatorViewStyle`, `UITextBorderStyle` and
/// `UIButtonType` values this file sends.
const VALUE_CHANGED: usize = 1 << 12;
const TOUCH_UP_INSIDE: usize = 1 << 6;
const TOUCH_UP_OUTSIDE: usize = 1 << 7;
const TOUCH_CANCEL: usize = 1 << 8;
const EDITING_CHANGED: usize = 1 << 17;
const EDITING_DID_END: usize = 1 << 18;
const EDITING_DID_END_ON_EXIT: usize = 1 << 19;
const STATE_NORMAL: usize = 0;
const BUTTON_TYPE_SYSTEM: usize = 1;
const BORDER_ROUNDED: usize = 3;
const INDICATOR_MEDIUM: usize = 100;
/// `UIProgressViewStyleDefault`, `UIDatePickerModeDate` and `UIDatePickerStyleCompact`.
const PROGRESS_BAR: usize = 0;
const DATE_MODE_DAY: usize = 1;
const DATE_STYLE_COMPACT: usize = 2;
/// `UIBlurEffectStyleSystemThinMaterial`, the fallback where the system has no `UIGlassEffect`.
const BLUR_THIN_MATERIAL: isize = 7;
/// `UIGlassEffectStyleRegular`: the standard Liquid Glass material.
const GLASS_STYLE_REGULAR: isize = 0;
/// `UIMenuElementStateOn` and `UIMenuElementAttributesDisabled`.
const MENU_STATE_ON: isize = 1;
const MENU_ATTRIBUTES_DISABLED: usize = 1;
/// `UIMenuOptionsDisplayInline`: a menu whose rows sit in its parent's row list.
const MENU_INLINE: usize = 1;

/// What a hosted view is, its value, and the container that cuts it.
struct Hosted {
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
    /// The pass that last placed it.
    pass: u64,
    /// Not yet positioned among its siblings.
    fresh: bool,
    /// The user changed what it shows since the last frame: the app's value is written again, even when it kept the old one.
    stale: bool,
    /// Only while an embedded node overrides a UIKit label or identifier.
    names: [Option<Box<Name>>; 2],
}

struct Name {
    original: Option<Strong>,
    shown: String,
}

impl Hosted {
    fn set_names(&mut self, label: &str, identifier: &str) {
        let view = self.view.id();
        let attrs = [
            (label, sel!("accessibilityLabel"), sel!("setAccessibilityLabel:")),
            (identifier, sel!("accessibilityIdentifier"), sel!("setAccessibilityIdentifier:")),
        ];
        for (saved, (value, getter, setter)) in self.names.iter_mut().zip(attrs) {
            // SAFETY: the hosted view lives through this call. Retain its original NSString,
            // including the distinction between nil and empty, until the override is removed.
            unsafe {
                if value.is_empty() {
                    if let Some(old) = saved.take() {
                        let _: () = send(view, setter, (old.original.as_ref().map_or(NIL, Strong::id),));
                    }
                    continue;
                }
                let name = saved.get_or_insert_with(|| {
                    let old: Id = send(view, getter, ());
                    Box::new(Name { original: (old != NIL).then(|| Strong::retain(old)), shown: String::new() })
                });
                if name.shown != value {
                    value.clone_into(&mut name.shown);
                    let _: () = send(view, setter, (nsstring(value),));
                }
            }
        }
    }

    fn new(view: Strong, control: Control, key: u64) -> Hosted {
        // SAFETY: a new view gets a new superview, on the main thread.
        let clip = unsafe {
            let clip: Id = send(clip_class().0, sel!("alloc"), ());
            let clip: Id = send(clip, sel!("initWithFrame:"), (CGRect::default(),));
            let _: () = send(clip, sel!("setClipsToBounds:"), (true,));
            let _: () = send(clip, sel!("addSubview:"), (view.id(),));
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
            pass: 0,
            fresh: true,
            stale: false,
            names: [None, None],
        }
    }
}

/// The view over the Metal view that holds containers.
struct Above {
    view: Strong,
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
    keyed: HashMap<u64, usize>,
    /// The container of each placed node's view, for telling which container Coffee drew over.
    by_node: HashMap<u64, usize>,
    /// Views that asked to run something as they're placed.
    hooks: Vec<(usize, PlacedFn)>,
    /// This pass's views in paint order.
    order: Vec<usize>,
    /// The last finished pass's.
    last_order: Vec<usize>,
    /// The order the subviews were actually stacked in: what `restack` moves is the difference
    /// between this and `order`, so a scroll that brings one row's control in moves one view.
    stacked: Vec<usize>,
    /// Coffee's own chrome painted over a hosted view, by the node hosting it: a touch there is
    /// Coffee's even though the system's view is what lies on top.
    overlays: Vec<Overlay>,
    /// The overlays the touch registry was last built from: a frame that covers nothing new leaves
    /// it alone.
    last_overlays: Vec<Overlay>,
    pass: u64,
    any_fresh: bool,
    /// UIKit writes so far, for `coffee natives`.
    writes: u64,
}

/// What runs as a view is placed.
type PlacedFn = fn(*mut c_void, &Cx);

/// The native views living in one window.
#[derive(Clone, Default)]
pub struct NativeHost(Rc<RefCell<Host>>);

thread_local! {
    /// A caller can reuse one live view in two successive mounts. A pointer alone does not
    /// identify which one sent a queued edit. Window indices, unlike pointers, never repeat.
    static MOUNTED: RefCell<HashMap<usize, usize>> = RefCell::default();
    /// The slider a drag started on, so the steps that follow move the same one: UIKit has no way to
    /// hand a view a touch it didn't get from the window server.
    static DRAG_CONTROL: Cell<usize> = const { Cell::new(0) };
    /// The fields ↑ and ↓ step, by view: `native::stepping_field`'s.
    static STEPPING: RefCell<HashSet<usize>> = RefCell::default();
    /// The pop-up buttons whose `UIMenu` is still hanging from them, by view. A menu outlives the row
    /// that made it — UIKit keeps it while it is open, and an action's block runs before UIKit lets
    /// go — so a row whose button has gone must not answer for it: its payload is the button's
    /// address, which is a use-after-free once the control is out of the window.
    static LIVE_POPUPS: RefCell<HashSet<usize>> = RefCell::default();
    /// The step of each stepped slider, by view: `fire` rounds the value it reports.
    static SLIDER_STEP: RefCell<HashMap<usize, f32>> = RefCell::default();
}

/// The view hosted under this key's hash in the window being built, made on first sight. Coffee
/// takes the +1 reference `make` returns.
pub(crate) fn keyed(key: u64, make: impl FnOnce() -> *mut c_void) -> *mut c_void {
    let host = building_host("keyed");
    if let Some(&view) = host.0.borrow().keyed.get(&key) {
        return view as *mut c_void;
    }
    let view = make();
    assert!(!view.is_null(), "native::keyed's closure returned null\n  help: return a view you own, as `[[UIButton alloc] init]` does");
    let mut h = host.0.borrow_mut();
    h.keyed.insert(key, view as usize);
    h.hosted.insert(view as usize, Hosted::new(Strong::own(view), Native::View(view as usize), key));
    view
}

/// A hosted view's frame in its superview, for telling whether an `on_placed` hook moved it.
pub(crate) fn frame_of(view: Id) -> CGRect {
    // SAFETY: a live view the host holds, on the main thread.
    unsafe { send(view, sel!("frame"), ()) }
}

/// Runs `f(view, cx)` each frame `view` is placed, with `cx.this_window()` its window, for a view
/// that follows a scroller with nothing rendering. Call it while building; removing the view drops it.
pub fn on_placed(view: *mut c_void, f: fn(*mut c_void, &Cx)) {
    let host = building_host("on_placed");
    let mut h = host.0.borrow_mut();
    h.hosted.entry(view as usize).or_insert_with(|| Hosted::new(Strong::retain(view), Native::View(view as usize), 0));
    h.hooks.retain(|(v, _)| *v != view as usize);
    h.hooks.push((view as usize, f));
}

/// Fires the `on_change` of the node hosting `view`, with `e.value`, `e.text`, and `e.phase` Ended:
/// the touch that changed it has lifted by the time a UIKit control sends its action.
#[track_caller]
pub fn send_change(view: *mut c_void, value: f32, text: &str) {
    send_change_phase(view, value, text, true);
}

/// `send_change` with the phase said: a slider dragged says Changed until its touch lifts.
#[track_caller]
fn send_change_phase(view: *mut c_void, value: f32, text: &str, ended: bool) {
    assert!(
        crate::sys::is_main_thread(),
        "native::send ran off the main thread\n  help: UIKit actions run on the main thread; from another thread, use coffee::post(|cx| ..)"
    );
    let origin = if crate::platform::embedded() {
        let Some(index) = MOUNTED.with_borrow(|m| m.get(&(view as usize)).copied()) else { return };
        Some(index)
    } else {
        None
    };
    let phase = if ended { Phase::Ended } else { Phase::Changed };
    let kept = CHANGES.with(|c| c.borrow().get(&(view as usize)).cloned()).unwrap_or_default();
    let view = Strong::retain(view);
    let text = text.to_string();
    crate::task::with_cx(move |cx| {
        let id = view.id() as usize;
        if let Some(index) = origin && (!crate::platform::mounted(index)
            || MOUNTED.with_borrow(|m| m.get(&id).is_some_and(|&current| current != index))) {
            return;
        }
        cx.native_sent(id, value, text, phase, kept);
    });
}

impl NativeHost {
    /// Stable identity of this window's host, for scoping keyed change handlers per window.
    pub(crate) fn id(&self) -> usize {
        Rc::as_ptr(&self.0) as usize
    }

    /// A supplied view is the placement's pointer, even when `native::keyed` made it under
    /// a different key. Coffee's own controls use the node id as their creation key.
    pub(crate) fn name_control(&self, id: u64, view: Option<usize>, label: &str, identifier: &str) {
        let mut host = self.0.borrow_mut();
        let Some(view) = view.or_else(|| host.keyed.get(&id).copied()) else { return };
        if let Some(h) = host.hosted.get_mut(&view).filter(|h| h.node == id) {
            h.set_names(label, identifier);
        }
    }

    /// Gives the text field of node `id` the keyboard, its text selected. False if no such field is hosted.
    pub(crate) fn focus_field(&self, id: u64) -> bool {
        let field = {
            let h = self.0.borrow();
            let Some(hosted) = h.keyed.get(&id).and_then(|v| h.hosted.get(v)) else { return false };
            if !matches!(hosted.control, Native::Field { .. } | Native::Search { .. } | Native::SecureField { .. }) {
                return false;
            }
            hosted.view.clone()
        };
        // SAFETY: `becomeFirstResponder` and `selectAll:` on the live field this host holds, on the main thread.
        unsafe {
            let field = field.id();
            let keyboard: bool = send(field, sel!("becomeFirstResponder"), ());
            if keyboard {
                let _: () = send(field, sel!("selectAll:"), (NIL,));
            }
            keyboard
        }
    }

    /// Whether it hosts no views at all.
    pub fn is_empty(&self) -> bool {
        self.0.borrow().hosted.is_empty()
    }

    /// How many views it hosts: what assistive tech is handed along with Coffee's own elements.
    pub(crate) fn hosted_views(&self) -> usize {
        self.0.borrow().hosted.len()
    }

    /// Presses the window's default button, as Return does: false if it has none showing, hidden, or
    /// disabled.
    pub(crate) fn press_default(&self) -> bool {
        let button = self
            .0
            .borrow()
            .hosted
            .values()
            .filter(|h| !h.hidden && matches!(h.control, Native::Button { kind: ButtonKind::Default, .. }))
            .min_by_key(|h| h.node)
            .map(|h| h.view.id());
        let Some(button) = button else { return false };
        // SAFETY: `isHidden`, `isEnabled` and `window` on a live button of ours, on the main thread,
        // with the host's borrow let go: firing its action runs the app.
        let showing = unsafe {
            !send::<_, bool>(button, sel!("isHidden"), ())
                && send::<_, bool>(button, sel!("isEnabled"), ())
                && send::<_, Id>(button, sel!("window"), ()) != NIL
        };
        if !showing {
            return false;
        }
        fire(button, true);
        true
    }

    /// The user changed what node `id`'s control shows: the next frame writes the app's value to it again. A slider waits for its release.
    pub(crate) fn user_changed(&self, id: u64, finished: bool) {
        let mut h = self.0.borrow_mut();
        let Some(&view) = h.keyed.get(&id) else { return };
        if let Some(hosted) = h.hosted.get_mut(&view) {
            hosted.stale = finished || !matches!(hosted.control, Native::Slider { .. });
        }
    }

    /// The id of the node hosting `view`, if it's been placed here.
    pub(crate) fn node_of(&self, view: usize) -> Option<u64> {
        self.0.borrow().hosted.get(&view).filter(|h| h.pass != 0).map(|h| h.node)
    }

    /// Places this frame's native nodes over `metal` and reconciles what's hosted with them.
    /// `texts` is the arena paint interned the placements' text in, so a control whose text didn't
    /// change is copied nowhere. `overlays` are Coffee's own rects drawn over a hosted view: a touch
    /// there is Coffee's, not the system view's that is stacked over it. `complete` is false when
    /// paint had to skip a view, so absence means nothing this time. True if it changed anything in
    /// UIKit (a view added, moved, shown, hidden, faded, set, restacked, relinked or removed).
    pub(crate) fn sync(&self, metal: Id, scale: f32, natives: &[Placement], texts: &str, overlays: &[Overlay], complete: bool) -> bool {
        let _actions = NoActions::new();
        let mut h = self.0.borrow_mut();
        let before = h.writes;
        h.pass += 1;
        h.order.clear();
        h.overlays.clear();
        h.overlays.extend_from_slice(overlays);
        for p in natives {
            h.place(metal, scale as f64, p, texts);
        }
        let added = h.any_fresh;
        if !complete {
            return added || h.writes != before;
        }
        let retired = h.retire();
        drop(h);
        let removed = !retired.is_empty();
        let host_id = self.id();
        for gone in retired {
            forget(host_id, gone);
        }
        if removed {
            hand_back_first_responder(metal);
        }
        let mut h = self.0.borrow_mut();
        h.home_below(metal);
        if h.any_fresh || h.order != h.last_order {
            h.restack();
        }
        if h.overlays != h.last_overlays {
            h.mark_covered(metal);
            let Host { overlays, last_overlays, .. } = &mut *h;
            std::mem::swap(overlays, last_overlays);
        }
        let Host { order, last_order, .. } = &mut *h;
        std::mem::swap(order, last_order);
        added || removed || h.writes != before
    }

    /// The `i`th view placed this pass that asked to hear about it, for `Cx` to call.
    pub(crate) fn hook(&self, mut i: usize) -> Option<(Id, PlacedFn)> {
        let h = self.0.borrow();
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

    /// Each visible container drawn by UIKit, in paint order, for `coffee shot` to composite over
    /// or under the Metal content.
    pub fn snapshots(&self) -> Vec<Snapshot> {
        let h = self.0.borrow();
        let mut out = Vec::new();
        for v in &h.last_order {
            let Some(hosted) = h.hosted.get(v).filter(|p| !p.hidden && p.clip_frame.size.width > 0.0 && p.clip_frame.size.height > 0.0) else { continue };
            let clip = hosted.clip.id();
            // SAFETY: the host keeps the container alive, on the main thread; the image comes back
            // autoreleased, inside the caller's pool.
            unsafe {
                let bounds: CGRect = send(clip, sel!("bounds"), ());
                let scale: f64 = send(clip, sel!("contentScaleFactor"), ());
                UIGraphicsBeginImageContextWithOptions(bounds.size, false, scale);
                let _: bool = send(clip, sel!("drawViewHierarchyInRect:afterScreenUpdates:"), (bounds, false));
                let image: Id = UIGraphicsGetImageFromCurrentImageContext();
                let cg: Id = if image == NIL { NIL } else { send(image, sel!("CGImage"), ()) };
                UIGraphicsEndImageContext();
                if cg != NIL {
                    out.push(Snapshot { image: cg, frame: hosted.clip_frame, below: hosted.below, alpha: hosted.alpha });
                }
            }
        }
        out
    }

    /// Removes every view: the window is closing. An app-made view can be hosted again elsewhere.
    pub fn clear(&self) {
        let (hosted, above, below) = {
            let mut h = self.0.borrow_mut();
            h.keyed.clear();
            h.hooks.clear();
            h.order.clear();
            h.last_order.clear();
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

    /// Adds the views the hosted controls live in, so VoiceOver reaches them: the elements Coffee sets
    /// on its view are its own drawing's, and a view handed as one of them has its subviews read
    /// normally, which is where a `UISwitch`, a `UISlider` and a search field are found.
    pub(crate) fn add_accessibility(&self, array: Id) {
        let h = self.0.borrow();
        if h.hosted.is_empty() {
            return;
        }
        // SAFETY: the containers are live views, on the main thread, and `array` holds objects.
        unsafe {
            if let Some(above) = &h.above {
                let _: () = send(array, sel!("addObject:"), (above.view.id(),));
            }
            if let Some(below) = &h.below {
                let _: () = send(array, sel!("addObject:"), (below.id(),));
            }
        }
    }

    /// `coffee natives`: what UIKit has now, in its own stacking order, read back to be believed.
    pub(crate) fn inspect(&self, metal: Id) -> String {
        let h = self.0.borrow();
        // SAFETY: instance messages on live views, on the main thread.
        unsafe {
            let window: Id = send(metal, sel!("window"), ());
            let mut out = format!("{} hosted, {} UIKit writes, first responder {}\n", h.hosted.len(), h.writes, responder_name(metal, window));
            let stacks = [("above", h.above.as_ref().map(|a| a.view.id())), ("below", h.below.as_ref().map(|b| b.id()))];
            for (name, container) in stacks {
                let Some(container) = container else { continue };
                let subviews: Id = send(container, sel!("subviews"), ());
                let count: usize = send(subviews, sel!("count"), ());
                for i in 0..count {
                    let sub: Id = send(subviews, sel!("objectAtIndex:"), (i,));
                    let Some(p) = h.hosted.values().find(|p| p.clip.id() == sub) else { continue };
                    let view = p.view.id();
                    let clip: CGRect = send(sub, sel!("frame"), ());
                    let frame: CGRect = send(view, sel!("frame"), ());
                    let hidden: bool = send(sub, sel!("isHidden"), ());
                    let alpha: f64 = send(sub, sel!("alpha"), ());
                    let retains: usize = send(view, sel!("retainCount"), ());
                    out += &format!("{name} {i} {} clip {} frame {} hidden={hidden} alpha={alpha} retains={retains}\n", class_name(view), rect_text(clip), rect_text(frame));
                }
            }
            out
        }
    }

    /// `coffee tabbar`: the hosted tab bar as UIKit has it now — its rect and its capsule's, where the
    /// Liquid Glass lens is sitting, which tab it has chosen, and whether anything of Coffee's is drawn
    /// over it. The lens is UIKit's own view, so a lens frame at the chosen tab's slot is proof the
    /// finger moved it, and `covered=yes` means Coffee's drawing lies over the bar, which hides it from the system: `CoffeeClip`
    /// hands Coffee every touch on its own chrome, so a bar covered by it never sees a finger.
    pub(crate) fn inspect_tab_bar(&self, metal: Id) -> String {
        let h = self.0.borrow();
        let Some(p) = h.hosted.values().find(|p| matches!(p.control, Native::TabBar { .. })) else {
            return "no tab bar\n".into();
        };
        let bar = p.view.id();
        // SAFETY: live views and the bar's own controllers, on the main thread.
        unsafe {
            let bounds: CGRect = send(bar, sel!("bounds"), ());
            let at: CGPoint = send(bar, sel!("convertPoint:toView:"), (CGPoint::default(), metal));
            let place = crate::geom::Rect { x: at.x as f32, y: at.y as f32, w: bounds.size.width as f32, h: bounds.size.height as f32 };
            let (cap_x, cap_w) = tab_platter(bar, bounds);
            let platter = platter_of(bar);
            let capsule = match platter {
                Some(f) => rect_text(f),
                None => format!("{cap_w:.0}x44+{cap_x:.0}+0 (measured)"),
            };
            let cap_rect = match platter {
                Some(f) => crate::geom::Rect {
                    x: at.x as f32 + f.origin.x as f32,
                    y: at.y as f32 + f.origin.y as f32,
                    w: f.size.width as f32,
                    h: f.size.height as f32,
                },
                None => crate::geom::Rect { x: at.x as f32 + cap_x as f32, y: at.y as f32, w: cap_w as f32, h: 44.0 },
            };
            let mut hits: Vec<crate::geom::Rect> =
                h.overlays.iter().filter(|o| o.node == p.node).map(|o| o.rect.intersect(&cap_rect)).filter(|r| !r.is_empty()).collect();
            let covered = !hits.is_empty();
            hits.truncate(4);
            let over: Vec<String> = hits.iter().map(|r| format!("{}x{}+{:.0}+{:.0}", r.w, r.h, r.x, r.y)).collect();
            let bar_covered = h.overlays.iter().any(|o| o.node == p.node && !o.rect.intersect(&place).is_empty());
            let items: Id = send(bar, sel!("items"), ());
            let count: usize = if items == NIL { 0 } else { send(items, sel!("count"), ()) };
            let lens = liquid_lens(bar).map_or("none".to_string(), |lens| {
                let origin: CGPoint = send(lens, sel!("convertPoint:toView:"), (CGPoint::default(), metal));
                let size: CGRect = send(lens, sel!("bounds"), ());
                format!("{{{}x{}+{}+{}}}", size.size.width, size.size.height, origin.x, origin.y)
            });
            let lens_slot = liquid_lens(bar).map_or(-1isize, |lens| {
                let origin: CGPoint = send(lens, sel!("convertPoint:toView:"), (CGPoint::default(), bar));
                let size: CGRect = send(lens, sel!("bounds"), ());
                let mid = origin.x + size.size.width * 0.5;
                let width = if cap_w > 0.0 { cap_w } else { 1.0 };
                let slot = ((mid - cap_x) / width * count as f64).floor();
                slot.clamp(-1.0, (count as f64) - 1.0) as isize
            });
            let provider = crate::sys::objc::ivar_get(bar, c"_visualProvider") as Id;
            let hidden = provider != NIL
                && send::<_, bool>(provider, sel!("respondsToSelector:"), (sel!("isLensViewHidden"),))
                && send::<_, bool>(provider, sel!("isLensViewHidden"), ());
            let chosen: Id = send(bar, sel!("selectedItem"), ());
            let selected = if chosen == NIL { -1 } else { send::<_, isize>(chosen, sel!("tag"), ()) };
            let gestures: Id = send(bar, sel!("gestureRecognizers"), ());
            let mut gesture = String::from("none=0");
            for i in 0..if gestures == NIL { 0 } else { send::<_, usize>(gestures, sel!("count"), ()) } {
                let g: Id = send(gestures, sel!("objectAtIndex:"), (i,));
                if class_name(g).contains("Selection") {
                    gesture = format!("{}={}", class_name(g), send::<_, isize>(g, sel!("state"), ()));
                }
            }
            format!(
                "UITabBar at {}x{}+{:.0}+{:.0} capsule {capsule} lens {lens} lens_slot={lens_slot} lens_hidden={hidden} selected={selected} items={count} covered={} over=[{}] bar_covered={} gestures={gesture} bar_hidden={}\n",
                bounds.size.width,
                bounds.size.height,
                at.x,
                at.y,
                if covered { "yes" } else { "no" },
                over.join(" "),
                if bar_covered { "yes" } else { "no" },
                p.hidden,
            )
        }
    }
}

/// The `_UILiquidLensView` UIKit floats under the chosen tab, by the class name it can only be found
/// by: a Swift class in a framework Coffee doesn't link against.
fn liquid_lens(root: Id) -> Option<Id> {
    // SAFETY: `subviews` and `className` on live views, on the main thread.
    unsafe {
        let subs: Id = send(root, sel!("subviews"), ());
        for i in 0..send::<_, usize>(subs, sel!("count"), ()) {
            let sub: Id = send(subs, sel!("objectAtIndex:"), (i,));
            if class_name(sub).contains("LiquidLensView") {
                return Some(sub);
            }
            if let Some(found) = liquid_lens(sub) {
                return Some(found);
            }
        }
    }
    None
}

/// The platter a floating tab bar lays its items out in, if UIKit has one: its frame in the bar's own
/// bounds.
fn platter_of(bar: Id) -> Option<CGRect> {
    // SAFETY: `subviews`, `count`, `objectAtIndex:` and `frame` on live views, on the main thread.
    unsafe {
        let subs: Id = send(bar, sel!("subviews"), ());
        for i in 0..send::<_, usize>(subs, sel!("count"), ()) {
            let sub: Id = send(subs, sel!("objectAtIndex:"), (i,));
            if class_name(sub).contains("Platter") {
                let frame: CGRect = send(sub, sel!("frame"), ());
                if frame.size.width > 0.0 {
                    return Some(frame);
                }
            }
        }
    }
    None
}

/// One container as `coffee shot` composites it.
pub struct Snapshot {
    /// A CGImage in the view's own scale.
    pub image: Id,
    /// In view points.
    pub frame: CGRect,
    pub below: bool,
    pub alpha: f32,
}

impl Host {
    fn place(&mut self, metal: Id, scale: f64, p: &Placement, texts: &str) {
        let spec = p.control.resolve(texts);
        let view = match p.control {
            Native::View(v) => v,
            _ => self.made_control(p.id, &spec),
        };
        let pass = self.pass;
        let h = self.hosted.entry(view).or_insert_with(|| Hosted::new(Strong::retain(view as Id), spec.into(), 0));
        if h.pass == pass {
            #[cfg(debug_assertions)]
            panic!("two nodes in this window show one native view\n  help: give each its own `native::keyed` key");
            #[cfg(not(debug_assertions))]
            return;
        }
        if h.pass == 0 && crate::platform::embedded() && let Some(state) = crate::platform::state(metal) {
            MOUNTED.with_borrow_mut(|m| m.insert(view, state.index));
        }
        h.pass = pass;
        h.node = p.id;
        let clip = h.clip.id() as usize;
        self.by_node.insert(p.id, clip);
        self.order.push(view);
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
                if h.clip_frame != CGRect::default() {
                    h.clip_frame = CGRect::default();
                    let _: () = send(h.clip.id(), sel!("setFrame:"), (CGRect::default(),));
                    *writes += 1;
                }
                if !h.hidden && !holds_first_responder(h.view.id()) {
                    h.hidden = true;
                    let _: () = send(h.clip.id(), sel!("setHidden:"), (true,));
                    *writes += 1;
                }
            } else {
                let clip_frame = CGRect::new(v[0], v[1], v[2] - v[0], v[3] - v[1]);
                let view_frame = CGRect::new(r[0] - v[0], r[1] - v[1], r[2] - r[0], r[3] - r[1]);
                if h.clip_frame != clip_frame {
                    h.clip_frame = clip_frame;
                    let _: () = send(h.clip.id(), sel!("setFrame:"), (clip_frame,));
                    *writes += 1;
                }
                if h.view_frame != view_frame {
                    h.view_frame = view_frame;
                    let _: () = send(h.view.id(), sel!("setFrame:"), (view_frame,));
                    *writes += 1;
                }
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
                let _: () = send(h.clip.id(), sel!("setAlpha:"), (p.opacity as f64,));
                *writes += 1;
            }
            if h.control != spec || h.stale {
                set_value(h.view.id(), &spec);
                if h.control != spec {
                    h.control = spec.into();
                }
                h.stale = false;
                *writes += 1;
            }
        }
    }

    /// The control this node shows, made if it's new or the node changed kind.
    fn made_control(&mut self, id: u64, spec: &Native<&str>) -> usize {
        if let Some(&v) = self.keyed.get(&id)
            && let Some(h) = self.hosted.get_mut(&v)
        {
            if same_kind(&h.control, spec) {
                return v;
            }
            h.key = 0;
        }
        let view = create(spec);
        let v = view.id() as usize;
        self.keyed.insert(id, v);
        self.hosted.insert(v, Hosted::new(view, (*spec).into(), id));
        v
    }

    /// Takes out what this pass didn't place.
    fn retire(&mut self) -> Vec<Hosted> {
        if self.hosted.len() == self.order.len() {
            return Vec::new();
        }
        let pass = self.pass;
        let gone: Vec<usize> = self.hosted.iter().filter(|(_, h)| h.pass != pass).map(|(v, _)| *v).collect();
        let mut out = Vec::with_capacity(gone.len());
        for v in gone {
            let Some(h) = self.hosted.remove(&v) else { continue };
            if self.by_node.get(&h.node) == Some(&(h.clip.id() as usize)) {
                self.by_node.remove(&h.node);
            }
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
            let parent: Id = send(metal, sel!("superview"), ());
            if parent == NIL {
                return;
            }
            let have: Id = send(below, sel!("superview"), ());
            if have != parent {
                let _: () = send(parent, sel!("insertSubview:belowSubview:"), (below, metal));
                self.writes += 1;
            }
            let frame: CGRect = send(metal, sel!("frame"), ());
            if frame != self.below_frame {
                self.below_frame = frame;
                let _: () = send(below, sel!("setFrame:"), (frame,));
                self.writes += 1;
            }
        }
    }

    /// Records, for each container Coffee drew over this frame, the rects the pointer must not give
    /// its view: the app's own chrome is answerable where it lies over a control. One pass over the
    /// overlays paint found, so a frame costs what it drew, not what it hosts.
    fn mark_covered(&self, metal: Id) {
        if self.overlays.is_empty() {
            OVERLAYS.with_borrow_mut(|c| {
                for clip in c.used.drain(..) {
                    if let Some(rects) = c.by_clip.get_mut(&clip) {
                        rects.clear();
                    }
                }
            });
            return;
        }
        OVERLAYS.with_borrow_mut(|c| {
            let Covered { by_clip, used, metal: at } = c;
            for clip in used.drain(..) {
                if let Some(rects) = by_clip.get_mut(&clip) {
                    rects.clear();
                }
            }
            *at = metal as usize;
            for o in &self.overlays {
                let Some(&clip) = self.by_node.get(&o.node) else { continue };
                let entry = by_clip.entry(clip).or_default();
                if entry.is_empty() {
                    used.push(clip);
                }
                entry.push(o.rect);
            }
        });
    }

    /// Makes subviews stack in paint order, moving only what isn't where `stacked` says it is: a
    /// scroll brings one row's control in, and that one view moves, not the fifty above it.
    fn restack(&mut self) {
        let Host { hosted, order, stacked, above, below, writes, .. } = self;
        let home = |v: &usize| -> Id {
            if hosted[v].below { below.as_ref().map_or(NIL, Strong::id) } else { above.as_ref().map_or(NIL, |a| a.view.id()) }
        };
        let kept = stacked.iter().filter(|v| hosted.contains_key(v) && !hosted[*v].fresh);
        let past = |v: &usize| stacked.iter().any(|s| s == v);
        // SAFETY: instance messages on live views, on the main thread.
        unsafe {
            if kept.eq(order.iter().filter(|v| !hosted[*v].fresh)) {
                for (at, v) in order.iter().enumerate().filter(|(_, v)| hosted[*v].fresh || !past(v)) {
                    let same = |o: &&usize| hosted[*o].below == hosted[v].below;
                    if let Some((_, next)) = order[at + 1..].iter().enumerate().find(|(_, o)| same(o)) {
                        let _: () = send(home(v), sel!("insertSubview:belowSubview:"), (hosted[v].clip.id(), hosted[next].clip.id()));
                    } else {
                        let _: () = send(home(v), sel!("addSubview:"), (hosted[v].clip.id(),));
                    }
                    *writes += 1;
                }
            } else {
                for v in order.iter() {
                    let _: () = send(home(v), sel!("bringSubviewToFront:"), (hosted[v].clip.id(),));
                    *writes += 1;
                }
            }
        }
        for v in order.iter() {
            if let Some(h) = hosted.get_mut(v) {
                h.fresh = false;
            }
        }
        stacked.clear();
        stacked.extend_from_slice(order);
        self.any_fresh = false;
    }
}

/// Takes a view out of the window, tells the app what it last held, and lets go of it. A field the
/// keyboard is in ends its edit as it goes: what the user last typed is a change like any other, and
/// UIKit would otherwise resign it silently once its window is gone.
fn forget(host_id: usize, mut gone: Hosted) {
    if gone.names.iter().any(Option::is_some) {
        gone.set_names("", "");
    }
    let view = gone.view.id();
    promote_keyed_change(host_id, gone.key, view as usize);
    SLIDER_STEP.with_borrow_mut(|s| s.remove(&(view as usize)));
    if LIVE_POPUPS.with_borrow_mut(|live| live.remove(&(view as usize))) {
        // SAFETY: a live button of ours that has not been removed from its window yet.
        unsafe {
            let _: () = send(view, sel!("setMenu:"), (NIL,));
        }
    }
    // SAFETY: a live field of ours, on the main thread; it is still in the window here, so its edit is
    // still its own to end.
    unsafe {
        let field = send::<_, bool>(view, sel!("isKindOfClass:"), (class!("UITextField").0,)) && send::<_, bool>(view, sel!("isFirstResponder"), ());
        if field {
            let shown = string_from(send(view, sel!("text"), ()));
            if SENT.with_borrow(|sent| sent.get(&(view as usize)) != Some(&shown)) {
                fire(view, true);
            }
            let _: bool = send(view, sel!("resignFirstResponder"), ());
        }
    }
    if crate::platform::embedded() {
        MOUNTED.with_borrow_mut(|m| m.remove(&(view as usize)));
    }
    remove(&gone.clip);
    if let (Native::View(_), Some(f)) = (gone.control, ON_REMOVED.with(|r| r.get())) {
        f(view);
    }
    clear_change(view as usize);
    SENT.with_borrow_mut(|sent| {
        sent.remove(&(view as usize));
    });
    STEPPING.with_borrow_mut(|s| {
        s.remove(&(view as usize));
    });
    CHECK_KIND.with_borrow_mut(|k| {
        k.remove(&(view as usize));
    });
    TAB_ITEMS.with_borrow_mut(|t| {
        t.remove(&(view as usize));
    });
    if DRAG_CONTROL.get() == view as usize {
        DRAG_CONTROL.set(0);
    }
}

fn remove(view: &Strong) {
    // SAFETY: `view` is live, on the main thread.
    unsafe {
        let _: () = send(view.id(), sel!("removeFromSuperview"), ());
    }
}

/// Whether one view serves both: the same control, the same kind of button.
fn same_kind(a: &Control, b: &Native<&str>) -> bool {
    match (a, b) {
        (Native::Button { kind: a, .. }, Native::Button { kind: b, .. }) => a == b,
        _ => kind_of(a) == kind_of(b),
    }
}

fn above_view(above: &mut Option<Above>, metal: Id) -> Id {
    above
        .get_or_insert_with(|| {
            // SAFETY: instance messages with the documented types on live views, on the main thread.
            unsafe {
                let bounds: CGRect = send(metal, sel!("bounds"), ());
                let view: Id = send(clip_class().0, sel!("alloc"), ());
                let view: Id = send(view, sel!("initWithFrame:"), (bounds,));
                let _: () = send(view, sel!("setAutoresizingMask:"), (18usize,));
                let _: () = send(metal, sel!("addSubview:"), (view,));
                Above { view: Strong::own(view) }
            }
        })
        .view
        .id()
}

fn below_view(below: &mut Option<Strong>, metal: Id) -> Id {
    below
        .get_or_insert_with(|| {
            // SAFETY: instance messages on live views, on the main thread.
            unsafe {
                let window: Id = send(metal, sel!("window"), ());
                let clear: bool = if window == NIL { true } else { !send::<_, bool>(window, sel!("isOpaque"), ()) };
                assert!(clear, "`.below()` shows under the Metal view, so its window has to be see-through\n  help: add `.transparent()` to the Window");
                let view: Id = send(below_class().0, sel!("alloc"), ());
                let view: Id = send(view, sel!("initWithFrame:"), (CGRect::default(),));
                let _: () = send(view, sel!("setAutoresizingMask:"), (18usize,));
                Strong::own(view)
            }
        })
        .id()
}

/// Core Animation actions are off while it lives: a hosted view's frame is what the app's layout
/// put there, not something to animate from where it was. Without it a scroll that moves 50 controls
/// makes a `CABasicAnimation` per property per view, all of them for the same frame.
struct NoActions;

impl NoActions {
    fn new() -> NoActions {
        // SAFETY: `CATransaction`'s own class methods, on the main thread.
        unsafe {
            let _: () = send(class!("CATransaction").0, sel!("begin"), ());
            let _: () = send(class!("CATransaction").0, sel!("setDisableActions:"), (true,));
        }
        NoActions
    }
}

impl Drop for NoActions {
    fn drop(&mut self) {
        // SAFETY: the transaction `new` began, ended on the same thread.
        unsafe {
            let _: () = send(class!("CATransaction").0, sel!("commit"), ());
        }
    }
}

static UPPER: u8 = 0;

pub(crate) fn forget_upper(metal: Id) {
    objc::set_associated(metal, &UPPER, NIL);
}

/// The transparent second Metal view above the hosted views: what `.above_native()` nodes draw in.
/// It takes no touch, isn't an accessibility element, and passes hits through to the hosted views
/// and the Metal view under it.
fn upper_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    Class(*CLASS.get_or_init(|| {
        extern "C" fn make_layer(_: Id, _: Sel) -> Id {
            class!("CAMetalLayer").0
        }
        extern "C" fn no(_: Id, _: Sel) -> bool {
            false
        }
        extern "C" fn pass(_: Id, _: Sel, _p: CGPoint, _e: Id) -> Id {
            NIL
        }
        let cls = ClassBuilder::new(c"CoffeeUpper", class!("UIView"))
            .method(sel!("isUserInteractionEnabled"), no as *const c_void, c"B@:")
            .method(sel!("isAccessibilityElement"), no as *const c_void, c"B@:")
            .method(sel!("hitTest:withEvent:"), pass as *const c_void, c"@@:{CGPoint=dd}@")
            .register();
        // SAFETY: a class this just registered, and an IMP whose signature `types` gives.
        let added = unsafe { objc::class_addMethod(objc::metaclass(cls.0), sel!("layerClass"), make_layer as *const c_void, c"#@:".as_ptr()) };
        assert!(added, "class_addMethod failed for CoffeeUpper's layerClass");
        cls.0 as usize
    }) as Id)
}

/// The upper view of `metal`, or NIL before the first frame that needed it. Kept from call to call:
/// a frame that draws `.above_native()` asks twice, and each scan made an `NSArray`.
fn upper_of(metal: Id) -> Id {
    let view = objc::associated(metal, &UPPER);
    if view != NIL {
        // SAFETY: the association keeps the view alive even if a caller reparented it.
        let still_ours: Id = unsafe { send(view, sel!("superview"), ()) };
        if still_ours == metal {
            return view;
        }
        forget_upper(metal);
    }
    // SAFETY: instance messages on live views, on the main thread.
    unsafe {
        let subviews: Id = send(metal, sel!("subviews"), ());
        let count: usize = send(subviews, sel!("count"), ());
        for i in (0..count).rev() {
            let v: Id = send(subviews, sel!("objectAtIndex:"), (i,));
            let is_upper: bool = send(v, sel!("isKindOfClass:"), (upper_class().0,));
            if is_upper {
                objc::set_associated(metal, &UPPER, v);
                return v;
            }
        }
        NIL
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
        let _: () = send(metal, sel!("bringSubviewToFront:"), (upper,));
    }
}

/// Makes the upper view's size and scale those of `metal`'s own layer.
pub(crate) fn sync_upper(metal: Id) {
    let upper = upper_of(metal);
    // SAFETY: instance messages on live views and layers, on the main thread.
    unsafe {
        if upper == NIL {
            return;
        }
        let _actions = NoActions::new();
        if send::<_, bool>(upper, sel!("isHidden"), ()) {
            return;
        }
        let bounds: CGRect = send(metal, sel!("bounds"), ());
        let frame: CGRect = send(upper, sel!("frame"), ());
        if frame != bounds {
            let _: () = send(upper, sel!("setFrame:"), (bounds,));
        }
        let layer: Id = send(upper, sel!("layer"), ());
        let own: Id = send(metal, sel!("layer"), ());
        let scale: f64 = send(own, sel!("contentsScale"), ());
        if send::<_, f64>(layer, sel!("contentsScale"), ()) != scale {
            let _: () = send(layer, sel!("setContentsScale:"), (scale,));
        }
        let size = CGSize { width: bounds.size.width * scale, height: bounds.size.height * scale };
        if send::<_, CGSize>(layer, sel!("drawableSize"), ()) != size {
            let _: () = send(layer, sel!("setDrawableSize:"), (size,));
        }
    }
}

/// The upper view's layer, ready to draw into: made on the first call (a transparent CAMetalLayer on
/// `device`, the Metal view's size and scale, over everything in `metal`), shown again if it was hidden.
pub(crate) fn show_upper(metal: Id, device: Id) -> Id {
    // SAFETY: instance messages with the documented types on live views and layers, on the main thread.
    unsafe {
        let mut upper = upper_of(metal);
        if upper == NIL {
            let bounds: CGRect = send(metal, sel!("bounds"), ());
            upper = send(upper_class().0, sel!("alloc"), ());
            upper = send(upper, sel!("initWithFrame:"), (bounds,));
            let _: () = send(upper, sel!("setAutoresizingMask:"), (18usize,));
            let _: () = send(upper, sel!("setUserInteractionEnabled:"), (false,));
            let layer: Id = send(upper, sel!("layer"), ());
            let _: () = send(layer, sel!("setDevice:"), (device,));
            let _: () = send(layer, sel!("setPixelFormat:"), (80usize,));
            let _: () = send(layer, sel!("setFramebufferOnly:"), (true,));
            let _: () = send(layer, sel!("setOpaque:"), (false,));
            let own: Id = send(metal, sel!("layer"), ());
            let count: usize = send(own, sel!("maximumDrawableCount"), ());
            let _: () = send(layer, sel!("setMaximumDrawableCount:"), (count,));
            let _: () = send(metal, sel!("addSubview:"), (upper,));
            objc::set_associated(metal, &UPPER, upper);
            let _: () = send(upper, sel!("release"), ());
        } else {
            let hidden: bool = send(upper, sel!("isHidden"), ());
            if hidden {
                let _: () = send(upper, sel!("setHidden:"), (false,));
            }
            raise_upper(metal);
        }
        sync_upper(metal);
        send(upper, sel!("layer"), ())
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
        let layer: Id = send(upper, sel!("layer"), ());
        let _: () = send(layer, sel!("setDrawableSize:"), (CGSize { width: 1.0, height: 1.0 },));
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

/// Gives a `native::default_button(..)` its Return again: iOS has no key equivalents to restore.
pub(crate) unsafe fn restore_default_buttons(_root: Id) {}

/// Whether the keyboard is in `view`.
unsafe fn holds_first_responder(view: Id) -> bool {
    // SAFETY: `isFirstResponder` on a live view, on the main thread.
    unsafe { send(view, sel!("isFirstResponder"), ()) }
}

/// The hosted text field of `metal` the keyboard is in, if any: on iOS the field itself is the input.
/// A `CoffeeView` is first responder only while a Coffee `input` is being edited, and the window's
/// controller takes the keys with no keyboard at all, so neither is a hosted field.
pub(crate) fn editing_field(metal: Id) -> Option<Id> {
    let field = focused_field()?;
    if field == metal {
        return None;
    }
    // SAFETY: `isDescendantOfView:` on two live views, on the main thread.
    unsafe { send::<_, bool>(field, sel!("isDescendantOfView:"), (metal,)).then_some(field) }
}

/// The first responder anywhere in the app, if something has it: a hosted field, a CoffeeView
/// editing an input, a window controller.
pub(crate) fn any_first_responder() -> Option<Id> {
    focused_field()
}

/// After a view left the window the keyboard can be nobody's: UIKit resigns a removed first responder
/// itself, and Coffee takes it back on the next touch it handles (`take_first_responder`), so nothing
/// here may take it from a field the user is still typing in.
fn hand_back_first_responder(_metal: Id) {}

/// What assistive tech finds at a screen point: UIKit answers for its own views, so nothing to hand over.
pub(crate) fn accessibility_hit(_metal: Id, _screen: CGPoint) -> Id {
    NIL
}

/// A touch Coffee handles takes the keyboard back from a hosted control, which ends its edit as
/// tapping outside a field does. It never takes the keyboard itself: `CoffeeView` conforms to
/// `UITextInput`, and a view like that becoming first responder brings the software keyboard up on
/// a real phone — the one thing a tap on a list must not do.
pub(crate) fn take_first_responder(metal: Id) {
    if editing_field(metal).is_none() {
        return;
    }
    // SAFETY: `endEditing:` on the live view's window, on the main thread; nil takes any message.
    unsafe {
        let window: Id = send(metal, sel!("window"), ());
        let _: bool = send(window, sel!("endEditing:"), (true,));
    }
}

/// Whether keys are the Metal view's: a hosted field's that it passes up aren't the app's.
pub(crate) fn holds_keys(metal: Id) -> bool {
    editing_field(metal).is_none()
}

/// The deepest view UIKit's own hit test finds at `p` (Metal view points) among the hosted ones: nil
/// for the Metal view itself, or for a container of ours that passes the hit through.
fn hosted_hit(metal: Id, p: crate::geom::Point) -> Id {
    // SAFETY: `hitTest:withEvent:` on live views, on the main thread, taking the view's own coordinates.
    unsafe {
        let window: Id = send(metal, sel!("window"), ());
        if window == NIL {
            return NIL;
        }
        let probe = CGPoint { x: p.x as f64, y: p.y as f64 };
        let hit: Id = send(metal, sel!("hitTest:withEvent:"), (probe, NIL));
        if hit == NIL || hit == metal { NIL } else { hit }
    }
}

/// Whether a touch at `p` (Metal view points) would go to a UIKit view of ours rather than to Coffee.
pub(crate) fn hosted_at(metal: Id, p: crate::geom::Point) -> bool {
    hosted_hit(metal, p) != NIL
}

/// A touch at `p` on a control of a window no one can reach, where a real touch has no gesture to
/// run in: the control's own action, as its touch-up would send. False if there's no such control.
pub(crate) fn click_unseen(metal: Id, p: crate::geom::Point) -> bool {
    // SAFETY: `window` and `isHidden` on live views, on the main thread.
    unsafe {
        let window: Id = send(metal, sel!("window"), ());
        if window == NIL || !send::<_, bool>(window, sel!("isHidden"), ()) {
            return false;
        }
    }
    if control_at(metal, p) == NIL {
        return false;
    }
    real_click(NIL, metal, p, 1);
    true
}

/// The outermost `UIControl` at `p` (Metal view points), or NIL: a compound control like `UIStepper`
/// or `UIColorWell` contains internal `UIButton`s that are themselves `UIControl`s, and the hosted
/// control is the one that owns the action.
fn control_at(metal: Id, p: crate::geom::Point) -> Id {
    // SAFETY: `isKindOfClass:` and `superview` on live views, on the main thread.
    unsafe {
        let mut view = hosted_hit(metal, p);
        let mut control = NIL;
        while view != NIL && view != metal {
            if send::<_, bool>(view, sel!("isKindOfClass:"), (class!("UIControl").0,)) {
                control = view;
            }
            view = send(view, sel!("superview"), ());
        }
        control
    }
}

/// A touch at `p` (Metal view points) on a control: the events a finger's tap sends it, so `coffee
/// click` reaches a switch, a segment, a slider, a stepper or a button the way it reaches a drawn one.
pub(crate) fn real_click(_window: Id, metal: Id, p: crate::geom::Point, _clicks: u32) {
    if click_tab_bar(metal, p) {
        return;
    }
    let control = control_at(metal, p);
    if control == NIL {
        return;
    }
    // SAFETY: a live UIControl of ours, on the main thread; each message is one UIKit sends a control
    // itself, with the types its header gives.
    unsafe {
        if !send::<_, bool>(control, sel!("isEnabled"), ()) {
            return;
        }
        let is = |class: Class| -> bool { send(control, sel!("isKindOfClass:"), (class.0,)) };
        let local: CGPoint = send(metal, sel!("convertPoint:toView:"), (CGPoint { x: p.x as f64, y: p.y as f64 }, control));
        let bounds: CGRect = send(control, sel!("bounds"), ());
        if is(class!("UISegmentedControl")) {
            let count: usize = send(control, sel!("numberOfSegments"), ());
            if count > 0 && bounds.size.width > 0.0 {
                let at = segment_at(control, local.x, bounds, count);
                let _: () = send(control, sel!("setSelectedSegmentIndex:"), (at,));
            }
            let _: () = send(control, sel!("sendActionsForControlEvents:"), (VALUE_CHANGED,));
        } else if is(class!("UISlider")) {
            let value = slider_at(control, local, bounds);
            let _: () = send(control, sel!("setValue:animated:"), (value, false));
            send_change_phase(control, value, "", true);
        } else if is(class!("UIStepper")) {
            let (min, max): (f64, f64) = (send(control, sel!("minimumValue"), ()), send(control, sel!("maximumValue"), ()));
            let step: f64 = send(control, sel!("stepValue"), ());
            let now: f64 = send(control, sel!("value"), ());
            let next = if local.x < bounds.size.width * 0.5 { (now - step).max(min) } else { (now + step).min(max) };
            let _: () = send(control, sel!("setValue:"), (next,));
            let _: () = send(control, sel!("sendActionsForControlEvents:"), (VALUE_CHANGED,));
        } else if is(class!("UITextField")) {
            let _: bool = send(control, sel!("becomeFirstResponder"), ());
        } else if is(class!("UISwitch")) {
            let on: bool = send(control, sel!("isOn"), ());
            let _: () = send(control, sel!("setOn:animated:"), (!on, false));
            let _: () = send(control, sel!("sendActionsForControlEvents:"), (TOUCH_UP_INSIDE | VALUE_CHANGED,));
        } else {
            let _: () = send(control, sel!("sendActionsForControlEvents:"), (TOUCH_UP_INSIDE | VALUE_CHANGED,));
        }
    }
}

/// Where a touch at `local`, a point in a slider's own bounds, puts its value. A slider's value and ends
/// are `float`s, so `setValue:animated:` takes an `f32`: a `double` would land in the wrong register.
unsafe fn slider_at(control: Id, local: CGPoint, bounds: CGRect) -> f32 {
    // SAFETY: a live UISlider of ours with the properties its header gives, on the main thread.
    unsafe {
        let width = bounds.size.width;
        let frac = if width > 0.0 && width.is_finite() && local.x.is_finite() { (local.x / width).clamp(0.0, 1.0) } else { 0.0 };
        let min: f32 = send(control, sel!("minimumValue"), ());
        let max: f32 = send(control, sel!("maximumValue"), ());
        let (_, low, high) = slider_range(0.0, min, max);
        low + (high - low) * frac as f32
    }
}

/// The segment of a segmented control that a touch at `x` (a point in its own bounds) would choose.
/// Segments are equal widths unless the control was told to size them by their titles, so what each
/// one is worth is asked of UIKit first, then read from the segment views, and only a control that
/// answers neither is divided evenly.
unsafe fn segment_at(control: Id, x: f64, bounds: CGRect, count: usize) -> isize {
    // SAFETY: `widthForSegmentAtIndex:`, `subviews`, `frame`, `count` and `objectAtIndex:` on a live
    // segmented control and its own views, on the main thread.
    unsafe {
        let mut widths = Vec::with_capacity(count);
        for i in 0..count {
            let w: f64 = send(control, sel!("widthForSegmentAtIndex:"), (i,));
            widths.push(w);
        }
        if widths.iter().all(|w| *w > 0.0) {
            let mut left = 0.0;
            for (i, w) in widths.iter().enumerate() {
                if x < left + w {
                    return i as isize;
                }
                left += w;
            }
            return count as isize - 1;
        }
        let subs: Id = send(control, sel!("subviews"), ());
        let mut spans: Vec<(f64, f64)> = (0..send::<_, usize>(subs, sel!("count"), ()))
            .map(|i| send::<_, Id>(subs, sel!("objectAtIndex:"), (i,)))
            .filter(|sub| class_name(*sub).contains("Segment"))
            .map(|sub| {
                let frame: CGRect = send(sub, sel!("frame"), ());
                (frame.origin.x, frame.size.width)
            })
            .filter(|(_, w)| *w > 0.0)
            .collect();
        if spans.len() == count {
            spans.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (i, (start, w)) in spans.iter().enumerate() {
                if x < start + w {
                    return i as isize;
                }
            }
            return count as isize - 1;
        }
        let at = ((x / bounds.size.width) * count as f64).floor() as isize;
        at.clamp(0, count as isize - 1)
    }
}

/// A touch at `p` on a tab bar: the tab whose slot in the floating capsule holds the point is chosen
/// and the app hears it, as the bar's own selection gesture makes it hear a finger. The item views
/// overlap, so the slot, not a button frame, decides; the
/// capsule the slots are spread across is read from the platter UIKit floats them in.
fn click_tab_bar(metal: Id, p: crate::geom::Point) -> bool {
    let bar = tab_bar_at(metal, p);
    if bar == NIL {
        return false;
    }
    // SAFETY: instance messages on the live bar and the items it holds, on the main thread.
    unsafe {
        let items: Id = send(bar, sel!("items"), ());
        let count: usize = send(items, sel!("count"), ());
        if count == 0 {
            return false;
        }
        let bounds: CGRect = send(bar, sel!("bounds"), ());
        let local: CGPoint = send(metal, sel!("convertPoint:toView:"), (CGPoint { x: p.x as f64, y: p.y as f64 }, bar));
        let (left, width) = tab_platter(bar, bounds);
        let slot = ((((local.x - left) / width) * count as f64).floor() as isize).clamp(0, count as isize - 1) as usize;
        let item: Id = send(items, sel!("objectAtIndex:"), (slot,));
        let _: () = send(bar, sel!("setSelectedItem:"), (item,));
        let title = string_from(send(item, sel!("title"), ()));
        send_change_phase(bar, slot as f32, &title, true);
    }
    true
}

/// There are no sheets of the system's in windows of their own on iOS: the presented controller takes
/// the touch itself, so there is never a sheet to send one to.
pub(crate) fn real_click_sheet(_metal: Id, _p: crate::geom::Point, _clicks: u32) -> bool {
    false
}

/// A step of a real drag: what the hand on the glass does.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Press {
    Down,
    Drag,
    Up,
}

/// One step of a real drag at `p` (Metal view points). UIKit has no way to hand a view a touch it
/// didn't get from the window server, so what a slider's own tracking would do is done here: the press
/// takes the slider, each move writes the value under it as `Phase::Changed`, and the lift writes the
/// last one as `Phase::Ended`. Any other control hears the whole drag as its tap, on the lift.
pub(crate) fn real_press(_window: Id, metal: Id, p: crate::geom::Point, press: Press) {
    // SAFETY: a live UIControl of ours, on the main thread, converted between two live views.
    unsafe {
        let at = |control: Id| -> (CGPoint, CGRect) {
            let local: CGPoint = send(metal, sel!("convertPoint:toView:"), (CGPoint { x: p.x as f64, y: p.y as f64 }, control));
            (local, send(control, sel!("bounds"), ()))
        };
        match press {
            Press::Down => {
                DRAG_CONTROL.set(0);
                let control = control_at(metal, p);
                if control == NIL || !send::<_, bool>(control, sel!("isKindOfClass:"), (class!("UISlider").0,)) {
                    return;
                }
                DRAG_CONTROL.set(control as usize);
                let (local, bounds) = at(control);
                let value = slider_at(control, local, bounds);
                let _: () = send(control, sel!("setValue:animated:"), (value, false));
                send_change_phase(control, value, "", false);
            }
            Press::Drag | Press::Up => {
                let held = match press {
                    Press::Up => DRAG_CONTROL.replace(0),
                    _ => DRAG_CONTROL.get(),
                };
                if held == 0 {
                    if press == Press::Up {
                        real_click(NIL, metal, p, 1);
                    }
                    return;
                }
                let control = held as Id;
                let (local, bounds) = at(control);
                let value = slider_at(control, local, bounds);
                let _: () = send(control, sel!("setValue:animated:"), (value, false));
                send_change_phase(control, value, "", press == Press::Up);
            }
        }
    }
}

/// A mouse event for a view to track: iOS has none to make, so nil.
#[allow(dead_code)]
pub(crate) fn mouse_event(_window: Id, _at: CGPoint, _press: Press) -> Id {
    NIL
}

/// Puts an event at the back of the app's queue: UIKit's touches come from the window server, so
/// there is none to post.
#[allow(dead_code)]
pub(crate) fn post_event(_event: Id) {}

/// Where the pointer is: there is none on a touch screen.
pub(crate) fn pointer() -> CGPoint {
    CGPoint::default()
}

/// Where to put the pointer back after a drag: nothing to move, so nothing to follow.
pub(crate) fn restore_pointer(_window: Id, _metal: Id, _global: CGPoint) -> Option<crate::geom::Point> {
    None
}

/// Sends a key press to the window's first responder: the text goes into a hosted field's own text,
/// which is how `coffee type` drives one. Return commits a field and Escape leaves it, as both do in a
/// UIKit app; ↑ and ↓ step a `native::stepping_field` by ±1, ±10 with ⇧, as they do on macOS.
pub(crate) fn real_key(_window: Id, key: &str, text: &str, mods: crate::event::Mods) {
    let Some(field) = focused_field() else { return };
    // SAFETY: `insertText:`, `deleteBackward`, `text`, `resignFirstResponder` and
    // `sendActionsForControlEvents:` on the live field the keyboard is in, on the main thread.
    unsafe {
        let is = |class: Class| -> bool { send(field, sel!("isKindOfClass:"), (class.0,)) };
        match key {
            "enter" => {
                if is(class!("UITextField")) {
                    let _: () = send(field, sel!("sendActionsForControlEvents:"), (EDITING_DID_END_ON_EXIT,));
                    let _: bool = send(field, sel!("resignFirstResponder"), ());
                } else {
                    let _: () = send(field, sel!("insertText:"), (nsstring("\n"),));
                }
            }
            "escape" => {
                let _: bool = send(field, sel!("resignFirstResponder"), ());
            }
            "up" | "down" if STEPPING.with_borrow(|s| s.contains(&(field as usize))) => {
                let shown = string_from(send(field, sel!("text"), ()));
                let step = if key == "up" { 1.0 } else { -1.0 } * if mods.shift { 10.0 } else { 1.0 };
                send_change_phase(field, step, &shown, true);
            }
            "backspace" | "delete" => {
                let _: () = send(field, sel!("deleteBackward"), ());
                typed_into(field);
            }
            "tab" => {
                let _: () = send(field, sel!("insertText:"), (nsstring("\t"),));
            }
            "space" => {
                let _: () = send(field, sel!("insertText:"), (nsstring(" "),));
                typed_into(field);
            }
            "left" | "right" | "up" | "down" | "home" | "end" | "pageup" | "pagedown" => {}
            _ => {
                let typed = if text.is_empty() { key } else { text };
                let _: () = send(field, sel!("insertText:"), (nsstring(typed),));
                typed_into(field);
            }
        }
    }
}

/// Says a search or password field's text changed after it was typed into: `insertText:` and
/// `deleteBackward` post UIKit's text-changed notification, which a `UISearchTextField` doesn't
/// always turn into its `EDITING_CHANGED` action, and an app filtering or watching as it types
/// hears that action.
unsafe fn typed_into(field: Id) {
    // SAFETY: a live text field, on the main thread.
    unsafe {
        let is = |class: Class| -> bool { send(field, sel!("isKindOfClass:"), (class.0,)) };
        if is(class!("UISearchTextField"))
            || (is(class!("UITextField")) && send::<_, bool>(field, sel!("isSecureTextEntry"), ()))
        {
            let _: () = send(field, sel!("sendActionsForControlEvents:"), (EDITING_CHANGED,));
        }
    }
}

/// A key press put at the back of the app's queue: UIKit delivers keys through the responder chain,
/// so there is nothing to post.
#[allow(dead_code)]
pub(crate) fn post_key(_key: &str, _text: &str) {}

/// The field the keyboard is in, or any other first responder that takes keys, found in UIKit's own
/// windows: `coffee type` runs while the app borrows its `Cx`, so the host can't be asked.
fn focused_field() -> Option<Id> {
    if crate::platform::embedded() {
        return crate::platform::ordered_windows().into_iter().find_map(first_responder);
    }
    // SAFETY: the app's windows and their views, on the main thread.
    unsafe {
        let app: Id = send(class!("UIApplication").0, sel!("sharedApplication"), ());
        let windows: Id = send(app, sel!("windows"), ());
        let count: usize = send(windows, sel!("count"), ());
        for i in 0..count {
            let window: Id = send(windows, sel!("objectAtIndex:"), (i,));
            if let Some(field) = first_responder(window) {
                return Some(field);
            }
        }
        None
    }
}

/// The first responder among `view` and what's under it: the hosted field that has the keyboard.
fn first_responder(view: Id) -> Option<Id> {
    // SAFETY: `isFirstResponder` and `subviews` on live views, on the main thread.
    unsafe {
        if view != NIL && send::<_, bool>(view, sel!("isFirstResponder"), ()) {
            return Some(view);
        }
        let subs: Id = send(view, sel!("subviews"), ());
        let count: usize = if subs == NIL { 0 } else { send(subs, sel!("count"), ()) };
        (0..count).find_map(|i| first_responder(send(subs, sel!("objectAtIndex:"), (i,))))
    }
}

fn class_name(obj: Id) -> String {
    // SAFETY: `className` on a live object, on the main thread.
    crate::sys::string_from(unsafe { send(obj, sel!("className"), ()) })
}

/// A bare tab bar this file keeps to measure one: a bar laid out without a window of its own still
/// reports the height the system gives a bar, and no frame makes a view for it.
fn measure_bar() -> Id {
    static BAR: OnceLock<usize> = OnceLock::new();
    *BAR.get_or_init(|| {
        // SAFETY: a class and an initializer on the main thread; the reference is kept for the run.
        unsafe {
            let bar: Id = send(class!("UITabBar").0, sel!("alloc"), ());
            let bar: Id = send(bar, sel!("initWithFrame:"), (CGRect::default(),));
            bar as usize
        }
    }) as Id
}

/// The one `UITabBarDelegate` every hosted tab bar reports through, like `target()`: UIKit tells it
/// the item a touch chose. A press-and-hold and a scrub along the capsule arrive here as
/// `tabBar:didSelectItem:` — `tabBar:shouldSelectItem:` is never asked — so the item's tag, the slot
/// the app's `selected` counts, is what a change says.
fn tab_delegate() -> Id {
    static DELEGATE: OnceLock<usize> = OnceLock::new();
    *DELEGATE.get_or_init(|| {
        extern "C" fn did_select(_: Id, _: Sel, bar: Id, item: Id) {
            // SAFETY: UIKit hands us the live bar and the item it chose, on the main thread.
            let (chosen, title) = unsafe { (send::<_, isize>(item, sel!("tag"), ()), string_from(send(item, sel!("title"), ()))) };
            if chosen < 0 {
                return;
            }
            send_change_phase(bar, chosen as f32, &title, true);
        }
        let cls: Class = ClassBuilder::new(c"CoffeeTabBarDelegate", class!("NSObject"))
            .protocol(c"UITabBarDelegate")
            .method(sel!("tabBar:didSelectItem:"), did_select as *const c_void, c"v@:@@")
            .register();
        cls.alloc_init() as usize
    }) as Id
}

/// The tab bar under `p`, if the point is on one: the deepest view UIKit's hit test finds, walked up
/// to the bar that holds it.
fn tab_bar_at(metal: Id, p: crate::geom::Point) -> Id {
    // SAFETY: `superview` and `isKindOfClass:` on live views, on the main thread.
    unsafe {
        let mut view = hosted_hit(metal, p);
        while view != NIL && view != metal {
            if send::<_, bool>(view, sel!("isKindOfClass:"), (class!("UITabBar").0,)) {
                return view;
            }
            view = send(view, sel!("superview"), ());
        }
        NIL
    }
}

/// Where a tab bar's floating capsule lies across its own bounds: the `_UITabBarPlatterView` UIKit
/// puts the item views and the lens in, whose class is a Swift name this can only match by substring.
/// UIKit insets it 21 points on a phone and centres a fixed 367-point capsule on a tablet, which is
/// the fallback when the platter isn't there to ask.
fn tab_platter(bar: Id, bounds: CGRect) -> (f64, f64) {
    // SAFETY: `subviews`, `count`, `objectAtIndex:`, `className` and `frame` on live views, on the main thread.
    unsafe {
        let subs: Id = send(bar, sel!("subviews"), ());
        for i in 0..send::<_, usize>(subs, sel!("count"), ()) {
            let sub: Id = send(subs, sel!("objectAtIndex:"), (i,));
            if class_name(sub).contains("Platter") {
                let frame: CGRect = send(sub, sel!("frame"), ());
                if frame.size.width > 0.0 {
                    return (frame.origin.x, frame.size.width);
                }
            }
        }
    }
    let width = bounds.size.width;
    if width >= 600.0 {
        let w = 367.0f64.min(width);
        ((width - w) * 0.5, w)
    } else {
        (21.0, (width - 42.0).max(1.0))
    }
}

fn responder_name(metal: Id, window: Id) -> String {
    // SAFETY: `isFirstResponder` on a live view, on the main thread.
    unsafe {
        if send::<_, bool>(metal, sel!("isFirstResponder"), ()) {
            return "metal".into();
        }
        if window == NIL {
            return "none".into();
        }
    }
    match focused_field() {
        Some(field) => class_name(field),
        None => "none".into(),
    }
}

fn rect_text(r: CGRect) -> String {
    format!("{}x{}+{}+{}", r.size.width, r.size.height, r.origin.x, r.origin.y)
}

/// Each look's wanted size, under the key that names it.
type Sizes = HashMap<(u8, u8, u64), (Control, CGSize)>;

/// The size a control wants, in points.
pub(crate) fn fitting_size(control: NativeControl, tree: &crate::node::Tree) -> CGSize {
    let spec = control.borrow(tree);
    match spec {
        Native::Switch { .. } => CGSize { width: 51.0, height: 31.0 },
        Native::Slider { .. } => CGSize { width: 150.0, height: 31.0 },
        Native::Spinner => CGSize { width: 20.0, height: 20.0 },
        Native::Progress { .. } => CGSize { width: 150.0, height: 4.0 },
        Native::Stepper { .. } => CGSize { width: 94.0, height: 32.0 },
        Native::Glass { .. } => CGSize::default(),
        Native::TabBar { .. } => {
            let bar = measure_bar();
            // SAFETY: `sizeThatFits:` on a bar this file made and keeps, on the main thread.
            let size: CGSize = unsafe { send(bar, sel!("sizeThatFits:"), (CGSize { width: 320.0, height: f64::MAX },)) };
            CGSize { width: 320.0, height: size.height.max(49.0) }
        }
        // SAFETY: the tree that holds this node keeps the view alive.
        Native::View(v) => unsafe { send(v as Id, sel!("intrinsicContentSize"), ()) },
        _ => {
            thread_local! {
                /// Each look's size, with the control it was measured with: the key hashes the text,
                /// so a hit makes no `String`.
                static SIZES: RefCell<Sizes> = RefCell::new(Sizes::default());
            }
            let probe = match spec {
                Native::ColorWell { .. } => Native::ColorWell { color: crate::style::Color::BLACK },
                other => other,
            };
            let key = size_key(&probe);
            let measure = |control: &Native<&str>| {
                let view = create(control);
                let id = view.id() as usize;
                // SAFETY: `intrinsicContentSize` on a view made here and let go, on the main thread.
                let size: CGSize = unsafe { send(view.id(), sel!("intrinsicContentSize"), ()) };
                SENT.with_borrow_mut(|s| {
                    s.remove(&id);
                });
                STEPPING.with_borrow_mut(|s| {
                    s.remove(&id);
                });
                CHECK_KIND.with_borrow_mut(|k| {
                    k.remove(&id);
                });
                CGSize { width: size.width.max(20.0), height: size.height.max(22.0) }
            };
            SIZES.with_borrow_mut(|sizes| match sizes.get(&key) {
                Some((measured, size)) if *measured == probe => *size,
                Some(_) => measure(&probe),
                None => {
                    let size = measure(&probe);
                    if sizes.len() >= 256 {
                        sizes.clear();
                    }
                    sizes.insert(key, (probe.into(), size));
                    size
                }
            })
        }
    }
}

fn create(control: &Native<&str>) -> Strong {
    // SAFETY: class and instance messages with the documented types, on the main thread.
    unsafe {
        match control {
            Native::View(v) => Strong::retain(*v as Id),
            Native::Switch { .. } => {
                let v = class!("UISwitch").alloc_init();
                let _: () = send(v, sel!("addTarget:action:forControlEvents:"), (target(), sel!("coffeeNative:"), VALUE_CHANGED));
                set_value(v, control);
                Strong::own(v)
            }
            Native::Slider { .. } => {
                let v: Id = send(class!("UISlider").0, sel!("alloc"), ());
                let v: Id = send(v, sel!("initWithFrame:"), (CGRect::default(),));
                let _: () = send(v, sel!("addTarget:action:forControlEvents:"), (target(), sel!("coffeeNative:"), VALUE_CHANGED));
                let _: () = send(v, sel!("addTarget:action:forControlEvents:"), (target(), sel!("coffeeNativeEnd:"), TOUCH_UP_INSIDE | TOUCH_UP_OUTSIDE | TOUCH_CANCEL));
                set_value(v, control);
                Strong::own(v)
            }
            Native::Button { kind, .. } => {
                let v: Id = send(class!("UIButton").0, sel!("buttonWithType:"), (BUTTON_TYPE_SYSTEM,));
                let v: Id = send(v, sel!("retain"), ());
                let tag: isize = if matches!(kind, ButtonKind::Push | ButtonKind::Default) { -1 } else { 0 };
                let _: () = send(v, sel!("setTag:"), (tag,));
                if matches!(kind, ButtonKind::Checkbox | ButtonKind::Radio) {
                    CHECK_KIND.with_borrow_mut(|k| {
                        k.insert(v as usize, *kind);
                    });
                }
                let _: () = send(v, sel!("addTarget:action:forControlEvents:"), (target(), sel!("coffeeNative:"), TOUCH_UP_INSIDE));
                set_value(v, control);
                Strong::own(v)
            }
            Native::Popup { items, selected, .. } => {
                let v: Id = send(class!("UIButton").0, sel!("buttonWithType:"), (BUTTON_TYPE_SYSTEM,));
                let v: Id = send(v, sel!("retain"), ());
                let _: () = send(v, sel!("setShowsMenuAsPrimaryAction:"), (true,));
                set_value_with_menu(v, control, popup_menu(items, *selected, v as usize));
                Strong::own(v)
            }
            Native::Field { .. } => {
                let v = class!("UITextField").alloc_init();
                let _: () = send(v, sel!("setBorderStyle:"), (BORDER_ROUNDED,));
                let _: () = send(v, sel!("addTarget:action:forControlEvents:"), (target(), sel!("coffeeNative:"), EDITING_DID_END_ON_EXIT | EDITING_DID_END));
                set_value(v, control);
                Strong::own(v)
            }
            Native::Segmented { items, selected } => {
                let labels: Vec<Id> = items.lines().map(nsstring).collect();
                let array: Id = send(class!("NSArray").0, sel!("arrayWithObjects:count:"), (labels.as_ptr(), labels.len()));
                let v: Id = send(class!("UISegmentedControl").0, sel!("alloc"), ());
                let v: Id = send(v, sel!("initWithItems:"), (array,));
                let _: () = send(v, sel!("addTarget:action:forControlEvents:"), (target(), sel!("coffeeNative:"), VALUE_CHANGED));
                let _: () = send(v, sel!("setSelectedSegmentIndex:"), (*selected as isize,));
                Strong::own(v)
            }
            Native::Spinner => {
                let v: Id = send(class!("UIActivityIndicatorView").0, sel!("alloc"), ());
                let v: Id = send(v, sel!("initWithActivityIndicatorStyle:"), (INDICATOR_MEDIUM,));
                let _: () = send(v, sel!("startAnimating"), ());
                Strong::own(v)
            }
            Native::Search { .. } => {
                let v = class!("UISearchTextField").alloc_init();
                let _: () = send(v, sel!("addTarget:action:forControlEvents:"), (target(), sel!("coffeeNative:"), EDITING_CHANGED));
                let _: () = send(v, sel!("addTarget:action:forControlEvents:"), (target(), sel!("coffeeNative:"), EDITING_DID_END_ON_EXIT | EDITING_DID_END));
                set_value(v, control);
                Strong::own(v)
            }
            Native::Progress { .. } => {
                let v: Id = send(class!("UIProgressView").0, sel!("alloc"), ());
                let v: Id = send(v, sel!("initWithProgressViewStyle:"), (PROGRESS_BAR,));
                set_value(v, control);
                Strong::own(v)
            }
            Native::Stepper { .. } => {
                let v = class!("UIStepper").alloc_init();
                let _: () = send(v, sel!("setWraps:"), (false,));
                let _: () = send(v, sel!("addTarget:action:forControlEvents:"), (target(), sel!("coffeeNative:"), VALUE_CHANGED));
                set_value(v, control);
                Strong::own(v)
            }
            Native::SecureField { .. } => {
                let v = class!("UITextField").alloc_init();
                let _: () = send(v, sel!("setBorderStyle:"), (BORDER_ROUNDED,));
                let _: () = send(v, sel!("setSecureTextEntry:"), (true,));
                let _: () = send(v, sel!("addTarget:action:forControlEvents:"), (target(), sel!("coffeeNative:"), EDITING_CHANGED));
                let _: () = send(v, sel!("addTarget:action:forControlEvents:"), (target(), sel!("coffeeNative:"), EDITING_DID_END_ON_EXIT | EDITING_DID_END));
                set_value(v, control);
                Strong::own(v)
            }
            Native::DatePicker { .. } => {
                let v = class!("UIDatePicker").alloc_init();
                let _: () = send(v, sel!("setDatePickerMode:"), (DATE_MODE_DAY,));
                let _: () = send(v, sel!("setPreferredDatePickerStyle:"), (DATE_STYLE_COMPACT,));
                let calendar = utc_calendar();
                let _: () = send(v, sel!("setCalendar:"), (calendar.id(),));
                let zone: Id = send(calendar.id(), sel!("timeZone"), ());
                let _: () = send(v, sel!("setTimeZone:"), (zone,));
                let _: () = send(v, sel!("addTarget:action:forControlEvents:"), (target(), sel!("coffeeNative:"), VALUE_CHANGED));
                set_value(v, control);
                Strong::own(v)
            }
            Native::ColorWell { .. } => {
                let v = class!("UIColorWell").alloc_init();
                let _: () = send(v, sel!("setSupportsAlpha:"), (true,));
                let _: () = send(v, sel!("addTarget:action:forControlEvents:"), (target(), sel!("coffeeNative:"), VALUE_CHANGED));
                set_value(v, control);
                Strong::own(v)
            }
            Native::Glass { radius, .. } => {
                let effect: Id = glass_effect();
                let v: Id = send(class!("UIVisualEffectView").0, sel!("alloc"), ());
                let v: Id = send(v, sel!("initWithEffect:"), (effect,));
                let _: () = send(v, sel!("setUserInteractionEnabled:"), (false,));
                apply_glass_corners(v, *radius);
                Strong::own(v)
            }
            Native::TabBar { .. } => {
                let v: Id = send(class!("UITabBar").0, sel!("alloc"), ());
                let v: Id = send(v, sel!("initWithFrame:"), (CGRect::default(),));
                let _: () = send(v, sel!("setDelegate:"), (tab_delegate(),));
                set_value(v, control);
                Strong::own(v)
            }
        }
    }
}

/// Gives a push button (or a pop-up, with `menu`) the system's look and its title: Liquid Glass on
/// iOS 26 and newer, tinted for a plain action and the prominent glass for the window's default,
/// and the system's own filled and tinted configurations where there is no glass to ask for.
fn set_button_config(button: Id, kind: &ButtonKind, title: &str, menu: Id) {
    // SAFETY: a class method and setters on the button this module made, on the main thread.
    unsafe {
        let config_class = class!("UIButtonConfiguration");
        let default = *kind == ButtonKind::Default;
        let glass = send::<_, bool>(config_class.0, sel!("respondsToSelector:"), (sel!("glassButtonConfiguration"),));
        let config: Id = match (glass, default) {
            (true, true) => send(config_class.0, sel!("prominentGlassButtonConfiguration"), ()),
            (true, false) => send(config_class.0, sel!("glassButtonConfiguration"), ()),
            (false, true) => send(config_class.0, sel!("filledButtonConfiguration"), ()),
            (false, false) => send(config_class.0, sel!("tintedButtonConfiguration"), ()),
        };
        let _: () = send(config, sel!("setTitle:"), (nsstring(title),));
        let _: () = send(button, sel!("setConfiguration:"), (config,));
        if menu != NIL {
            let _: () = send(button, sel!("setMenu:"), (menu,));
        }
    }
}

/// A pop-up button's first look: its configuration and its menu together, since it is made before
/// its first value is known.
fn set_value_with_menu(button: Id, control: &Native<&str>, menu: Id) {
    if let Native::Popup { items, selected, .. } = *control {
        let row = titled_row(items, selected);
        let title = popup_row(items.lines().nth(row).unwrap_or_default()).0;
        set_button_config(button, &ButtonKind::Push, title, menu);
    }
}

/// The effect a `native::glass` view is made with: Liquid Glass on iOS 26 and newer, its interactive
/// physics on so it answers the scroll passing under it, and a thin material before that.
fn glass_effect() -> Id {
    // SAFETY: class lookups and instance messages, on the main thread.
    unsafe {
        let glass = objc::objc_getClass(c"UIGlassEffect".as_ptr());
        if !glass.is_null() {
            let effect: Id = send(glass as Id, sel!("effectWithStyle:"), (GLASS_STYLE_REGULAR,));
            let _: () = send(effect, sel!("setInteractive:"), (true,));
            return effect;
        }
        class!("UIBlurEffect").send(sel!("effectWithStyle:"), (BLUR_THIN_MATERIAL,))
    }
}

/// Rounds a glass view the way the system shapes one. On iOS 26 the refractive lens, the chromatic
/// edge, the specular rim and the shadow are all built from the view's `cornerConfiguration`, which
/// clips the material itself: `clipsToBounds` stays false, or the rim and the shadow are sliced off
/// and the glass turns into a flat slab. Before iOS 26 a material is a blur with nothing but a corner
/// radius on its layer, and the view has to clip it.
fn apply_glass_corners(v: Id, radius: f32) {
    // SAFETY: class lookups and setters on the view this module made, on the main thread.
    unsafe {
        let corners = objc::objc_getClass(c"UICornerConfiguration".as_ptr());
        if corners.is_null() {
            let _: () = send(v, sel!("setClipsToBounds:"), (true,));
            let layer: Id = send(v, sel!("layer"), ());
            let _: () = send(layer, sel!("setCornerRadius:"), (radius as f64,));
            let _: () = send(layer, sel!("setCornerCurve:"), (nsstring("continuous"),));
            return;
        }
        let cc: Id = if radius >= 500.0 {
            send(corners as Id, sel!("capsuleConfiguration"), ())
        } else {
            let cr: Id = send(class!("UICornerRadius").0, sel!("fixedRadius:"), (radius as f64,));
            send(corners as Id, sel!("configurationWithRadius:"), (cr,))
        };
        let _: () = send(v, sel!("setCornerConfiguration:"), (cc,));
    }
}

unsafe fn set_value(v: Id, control: &Native<&str>) {
    // SAFETY: the control is the kind `control` says, on the main thread.
    unsafe {
        match *control {
            Native::Switch { on, enabled, .. } => {
                let _: () = send(v, sel!("setOn:animated:"), (on, false));
                let _: () = send(v, sel!("setEnabled:"), (enabled,));
            }
            Native::Slider { value, min, max, step, enabled } => {
                let (value, min, max) = slider_range(value, min, max);
                SLIDER_STEP.with_borrow_mut(|s| {
                    if step > 0.0 {
                        s.insert(v as usize, step);
                    } else {
                        s.remove(&(v as usize));
                    }
                });
                let _: () = send(v, sel!("setMinimumValue:"), (min,));
                let _: () = send(v, sel!("setMaximumValue:"), (max,));
                let _: () = send(v, sel!("setValue:animated:"), (value, false));
                let _: () = send(v, sel!("setEnabled:"), (enabled,));
            }
            Native::Button { title, on, kind, enabled } => {
                match kind {
                    ButtonKind::Push | ButtonKind::Default => set_button_config(v, &kind, title, NIL),
                    ButtonKind::Checkbox | ButtonKind::Radio => {
                        let image = symbol_image(checkbox_symbol(kind, on));
                        let _: () = send(v, sel!("setImage:forState:"), (image, STATE_NORMAL));
                        let _: () = send(v, sel!("setTitle:forState:"), (nsstring(title), STATE_NORMAL));
                        let _: () = send(v, sel!("setTag:"), (on as isize,));
                    }
                }
                let _: () = send(v, sel!("setEnabled:"), (enabled,));
            }
            Native::Popup { items, selected, enabled, .. } => {
                let row = titled_row(items, selected);
                let title = popup_row(items.lines().nth(row).unwrap_or_default()).0;
                set_button_config(v, &ButtonKind::Push, title, popup_menu(items, selected, v as usize));
                let _: () = send(v, sel!("setEnabled:"), (enabled,));
            }
            Native::Field { text, stepping, enabled, .. } => {
                set_field_text(v, text);
                STEPPING.with_borrow_mut(|s| {
                    if stepping {
                        s.insert(v as usize);
                    } else {
                        s.remove(&(v as usize));
                    }
                });
                let _: () = send(v, sel!("setEnabled:"), (enabled,));
            }
            Native::SecureField { text } => set_field_text(v, text),
            Native::Search { text, .. } => set_field_text(v, text),
            Native::Segmented { items, selected } => {
                let labels: Vec<&str> = items.lines().collect();
                let count: usize = send(v, sel!("numberOfSegments"), ());
                if count != labels.len() {
                    let _: () = send(v, sel!("removeAllSegments"), ());
                    for (i, label) in labels.iter().enumerate() {
                        let _: () = send(v, sel!("insertSegmentWithTitle:atIndex:animated:"), (nsstring(label), i, false));
                    }
                } else {
                    for (i, label) in labels.iter().enumerate() {
                        let shown = string_from(send(v, sel!("titleForSegmentAtIndex:"), (i,)));
                        if shown != *label {
                            let _: () = send(v, sel!("setTitle:forSegmentAtIndex:"), (nsstring(label), i));
                        }
                    }
                }
                let _: () = send(v, sel!("setSelectedSegmentIndex:"), (selected as isize,));
            }
            Native::Spinner => {
                let _: () = send(v, sel!("startAnimating"), ());
            }
            Native::Progress { value } => {
                let _: () = send(v, sel!("setProgress:animated:"), (value.clamp(0.0, 1.0), false));
            }
            Native::Stepper { value, min, max, step } => {
                let (min, max) = if max >= min { (min as f64, max as f64) } else { (max as f64, min as f64) };
                let step = (step as f64).abs().max(1e-6);
                let max = if max <= min { min + step } else { max };
                let cur_max: f64 = send(v, sel!("maximumValue"), ());
                if min >= cur_max {
                    let _: () = send(v, sel!("setMaximumValue:"), (max,));
                    let _: () = send(v, sel!("setMinimumValue:"), (min,));
                } else {
                    let _: () = send(v, sel!("setMinimumValue:"), (min,));
                    let _: () = send(v, sel!("setMaximumValue:"), (max,));
                }
                let _: () = send(v, sel!("setStepValue:"), (step,));
                let _: () = send(v, sel!("setValue:"), ((value as f64).clamp(min, max),));
            }
            Native::DatePicker { date } => {
                let _: () = send(v, sel!("setDate:animated:"), (date_from(Date::parse(date).unwrap_or(Date::FALLBACK)), false));
            }
            Native::ColorWell { color } => {
                let rgb: Id = send(
                    class!("UIColor").0,
                    sel!("colorWithRed:green:blue:alpha:"),
                    (color.r as f64, color.g as f64, color.b as f64, color.a as f64),
                );
                let _: () = send(v, sel!("setSelectedColor:"), (rgb,));
            }
            Native::Glass { radius, .. } => apply_glass_corners(v, radius),
            Native::TabBar { items, selected } => set_tab_bar(v, items, selected),
            Native::View(_) => {}
        }
    }
}

/// Writes a tab bar's tabs and its chosen one. A bar whose tabs are the ones it shows keeps them: the
/// system's floating provider builds its lens and its selection gesture out of the item views, and
/// `setItems:animated:` throws all of that away, so calling it while only the chosen tab changed kills
/// a thumb scrub in flight. Its own choice is read back and left alone, which is what the next frame
/// asks for after the bar reported a touch.
unsafe fn set_tab_bar(v: Id, items: &str, selected: usize) {
    // SAFETY: a live tab bar this module made, on the main thread.
    unsafe {
        let want: Vec<(&str, &str)> = items.lines().map(tab_row).collect();
        let known = TAB_ITEMS.with_borrow(|m| m.get(&(v as usize)).cloned());
        let same = known.as_ref().is_some_and(|have| {
            have.len() == want.len() && have.iter().zip(&want).all(|((t, s), (wt, ws))| t == wt && s == ws)
        });
        if !same {
            let list: Id = send(class!("NSMutableArray").0, sel!("array"), ());
            for (i, (title, symbol)) in want.iter().enumerate() {
                let image = if symbol.is_empty() { NIL } else { symbol_image(symbol) };
                let item: Id = send(class!("UITabBarItem").0, sel!("alloc"), ());
                let item: Id = send(item, sel!("initWithTitle:image:tag:"), (nsstring(title), image, i as isize));
                let _: () = send(list, sel!("addObject:"), (item,));
                let _: () = send(item, sel!("release"), ());
            }
            let _: () = send(v, sel!("setItems:animated:"), (list, false));
            TAB_ITEMS.with_borrow_mut(|m| {
                m.insert(v as usize, want.iter().map(|(t, s)| ((*t).to_string(), (*s).to_string())).collect());
            });
        }
        let current: Id = send(v, sel!("selectedItem"), ());
        let chosen = if current == NIL { -1 } else { send::<_, isize>(current, sel!("tag"), ()) };
        if chosen != selected as isize {
            let list: Id = send(v, sel!("items"), ());
            let count: usize = send(list, sel!("count"), ());
            if selected < count {
                let item: Id = send(list, sel!("objectAtIndex:"), (selected,));
                let _: () = send(v, sel!("setSelectedItem:"), (item,));
            }
        }
    }
}

/// Writes a field's text, unless the keyboard is in it and an IME is composing: writing then would end
/// the composition. The app's own text is recorded as what the field last sent, so the edit it ends
/// says nothing new.
unsafe fn set_field_text(v: Id, text: &str) {
    // SAFETY: a text field this module made, on the main thread.
    unsafe {
        let marked: Id = send(v, sel!("markedTextRange"), ());
        let editing: bool = send(v, sel!("isFirstResponder"), ());
        if !editing || marked == NIL {
            let shown = string_from(send(v, sel!("text"), ()));
            if shown != *text {
                let _: () = send(v, sel!("setText:"), (nsstring(text),));
            }
            SENT.with_borrow_mut(|sent| {
                if sent.get(&(v as usize)).map(String::as_str) != Some(text) {
                    sent.insert(v as usize, text.to_string());
                }
            });
        }
    }
}

/// The SF Symbol a checkbox or radio shows: filled when on, hollow when off.
fn checkbox_symbol(kind: ButtonKind, on: bool) -> &'static str {
    match (kind, on) {
        (ButtonKind::Checkbox, true) => "checkmark.square.fill",
        (ButtonKind::Checkbox, false) => "square",
        (_, true) => "largecircle.fill.circle",
        (_, false) => "circle",
    }
}

/// The `"#rrggbbaa"` `color` (a UIColor) names, empty for a colour that has none, such as a pattern:
/// the app's own value then stands.
pub(crate) fn color_hex(color: Id) -> String {
    // SAFETY: `getRed:green:blue:alpha:` on a live UIColor, on the main thread, which answers no for a
    // colour it can't read as components.
    unsafe {
        if color == NIL {
            return String::new();
        }
        let (mut r, mut g, mut b, mut a) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        let read: bool = send(color, sel!("getRed:green:blue:alpha:"), (&mut r as *mut f64, &mut g as *mut f64, &mut b as *mut f64, &mut a as *mut f64));
        if !read {
            return String::new();
        }
        crate::style::Color { r: r as f32, g: g as f32, b: b as f32, a: a as f32 }.to_hex()
    }
}

fn symbol_image(symbol: &str) -> Id {
    // SAFETY: a UIImage class method, on the main thread; nil for an unknown symbol.
    unsafe { class!("UIImage").send(sel!("systemImageNamed:"), (nsstring(symbol),)) }
}

/// The `UIMenu` a pop-up shows: its rows as `UIAction`s (with a symbol image for a symbol row),
/// `HEADER` lines as inline title menus, a `SEPARATOR` line as an inline menu that draws a separator.
pub(crate) fn popup_menu(items: &str, selected: usize, view: usize) -> Id {
    LIVE_POPUPS.with_borrow_mut(|live| {
        live.insert(view);
    });
    // SAFETY: class and instance messages with the documented types, on the main thread.
    unsafe {
        let children: Id = class!("NSMutableArray").send(sel!("array"), ());
        let mut row = 0usize;
        for line in items.lines() {
            if line.starts_with(SEPARATOR) {
                let empty: Id = class!("NSArray").send(sel!("array"), ());
                let menu = ui_menu_of("", empty, MENU_INLINE);
                let _: () = send(children, sel!("addObject:"), (menu,));
                continue;
            }
            if let Some(title) = line.strip_prefix(HEADER) {
                let header: Id = class!("NSMutableArray").send(sel!("array"), ());
                let action = ui_action(title, "", -1, false, None);
                let _: () = send(header, sel!("addObject:"), (action,));
                let menu = ui_menu_of(title, header, MENU_INLINE);
                let _: () = send(children, sel!("addObject:"), (menu,));
                continue;
            }
            let (title, symbol) = popup_row(line);
            let action = ui_action(title, &format!("{view}:{row}"), if row == selected { MENU_STATE_ON } else { 0 }, true, (!symbol.is_empty()).then_some(symbol));
            let _: () = send(children, sel!("addObject:"), (action,));
            row += 1;
        }
        ui_menu_of("", children, 0)
    }
}

/// A `UIAction` whose handler reports to the pop-up that owns it. `payload` is what the handler reads
/// back: the view and row, or empty for a row nothing listens to. `state` -1 makes a disabled header.
pub(crate) fn ui_action(title: &str, payload: &str, state: isize, enabled: bool, symbol: Option<&str>) -> Id {
    // SAFETY: class and instance messages with the documented types, on the main thread; the action
    // copies the handler block, so one callback serves every row.
    unsafe {
        let handler = action_handler();
        let block = handler.block();
        let ident = if payload.is_empty() { format!("coffee.{title}") } else { format!("coffee.{payload}") };
        let image = symbol.map_or(NIL, symbol_image);
        let state = if state < 0 { 0 } else { state };
        let action: Id = class!("UIAction").send(
            sel!("actionWithTitle:image:identifier:handler:"),
            (nsstring(title), image, nsstring(&ident), block.as_ptr()),
        );
        if state != 0 {
            let _: () = send(action, sel!("setState:"), (state,));
        }
        if !enabled {
            let _: () = send(action, sel!("setAttributes:"), (MENU_ATTRIBUTES_DISABLED,));
        }
        action
    }
}

/// A `UIMenu` over `children` (an NSArray of `UIAction`s and menus).
pub(crate) fn ui_menu_of(title: &str, children: Id, options: usize) -> Id {
    // SAFETY: a class method with the documented types, on the main thread.
    unsafe {
        class!("UIMenu").send(sel!("menuWithTitle:image:identifier:options:children:"), (nsstring(title), NIL, NIL, options, children))
    }
}

/// The one block every `UIAction` this crate makes reports through: the action's identifier names
/// the pop-up and row it belongs to.
fn action_handler() -> &'static crate::sys::block::Callback {
    static HANDLER: OnceLock<crate::sys::block::Callback> = OnceLock::new();
    HANDLER.get_or_init(|| {
        crate::sys::block::Callback::new(|action: Id| {
            // SAFETY: the UIAction UIKit hands the block, on the main thread.
            let ident = unsafe { string_from(send(action, sel!("identifier"), ())) };
            let Some(payload) = ident.strip_prefix("coffee.") else { return };
            let Some((view, row)) = payload.split_once(':') else { return };
            let (Ok(view), Ok(row)) = (view.parse::<usize>(), row.parse::<usize>()) else { return };
            if !LIVE_POPUPS.with_borrow(|live| live.contains(&view)) {
                return;
            }
            send_change(view as *mut c_void, row as f32, "");
        })
    })
}

/// The object every control's action goes to: `coffeeNative:` for a change, `coffeeNativeEnd:` for
/// the touch that ends a drag.
fn target() -> Id {
    static TARGET: OnceLock<usize> = OnceLock::new();
    *TARGET.get_or_init(|| {
        extern "C" fn on_action(_: Id, _: Sel, sender: Id) {
            fire(sender, true);
        }
        extern "C" fn on_end(_: Id, _: Sel, sender: Id) {
            fire(sender, true);
        }
        let cls: Class = ClassBuilder::new(c"CoffeeNativeTarget", class!("NSObject"))
            .method(sel!("coffeeNative:"), on_action as *const c_void, c"v@:@")
            .method(sel!("coffeeNativeEnd:"), on_end as *const c_void, c"v@:@")
            .register();
        cls.alloc_init() as usize
    }) as Id
}

/// What a control's action sends: its value, its text, and whether the touch is over.
fn fire(sender: Id, ended: bool) {
    // SAFETY: UIKit hands us the live control that fired, on the main thread.
    let (value, text, ended) = unsafe {
        let is = |class: Class| -> bool { send(sender, sel!("isKindOfClass:"), (class.0,)) };
        if is(class!("UISlider")) {
            let mut value: f32 = send(sender, sel!("value"), ());
            let step = SLIDER_STEP.with_borrow(|s| s.get(&(sender as usize)).copied()).unwrap_or(0.0);
            if step > 0.0 {
                let min: f32 = send(sender, sel!("minimumValue"), ());
                let max: f32 = send(sender, sel!("maximumValue"), ());
                let (_, low, high) = slider_range(0.0, min, max);
                value = (low + ((value - low) / step).round() * step).clamp(low, high);
            }
            (value, String::new(), ended && !send::<_, bool>(sender, sel!("isTracking"), ()))
        } else if is(class!("UISegmentedControl")) {
            (send::<_, isize>(sender, sel!("selectedSegmentIndex"), ()) as f32, String::new(), true)
        } else if is(class!("UISwitch")) {
            (if send::<_, bool>(sender, sel!("isOn"), ()) { 1.0 } else { 0.0 }, String::new(), true)
        } else if is(class!("UITextField")) {
            let text = string_from(send(sender, sel!("text"), ()));
            if SENT.with_borrow(|sent| sent.get(&(sender as usize)) == Some(&text)) {
                return;
            }
            SENT.with_borrow_mut(|sent| {
                sent.insert(sender as usize, text.clone());
            });
            (0.0, text, true)
        } else if is(class!("UIStepper")) {
            (send::<_, f64>(sender, sel!("value"), ()) as f32, String::new(), true)
        } else if is(class!("UIDatePicker")) {
            (0.0, date_of(send(sender, sel!("date"), ())).text(), true)
        } else if is(class!("UIColorWell")) {
            (0.0, color_hex(send(sender, sel!("selectedColor"), ())), true)
        } else if is(class!("UIProgressView")) {
            (send::<_, f32>(sender, sel!("progress"), ()), String::new(), true)
        } else if is(class!("UIButton")) {
            match toggle_checked(sender) {
                Some(on) => (if on { 1.0 } else { 0.0 }, String::new(), true),
                None => (1.0, String::new(), true),
            }
        } else {
            (1.0, String::new(), true)
        }
    };
    send_change_phase(sender, value, &text, ended);
}

/// For a checkbox or radio button, the state it shows after the press: the app's `on` flipped. The
/// view's tag carries the state it shows (-1 for a push button), so a press never looks ignored.
fn toggle_checked(button: Id) -> Option<bool> {
    // SAFETY: `tag`, `setImage:forState:` and `setTag:` on the live button that fired, on the main thread.
    unsafe {
        let tag: isize = send(button, sel!("tag"), ());
        if tag < 0 {
            return None;
        }
        let on = tag == 0;
        let kind = CHECK_KIND.with_borrow(|k| k.get(&(button as usize)).copied()).unwrap_or(ButtonKind::Checkbox);
        let image = symbol_image(checkbox_symbol(kind, on));
        let _: () = send(button, sel!("setImage:forState:"), (image, STATE_NORMAL));
        let _: () = send(button, sel!("setTag:"), (on as isize,));
        Some(on)
    }
}

thread_local! {
    /// Whether a checkbox or radio button fills its box or its circle when on, which its tag alone can't say.
    static CHECK_KIND: RefCell<HashMap<usize, ButtonKind>> = RefCell::new(HashMap::new());
    /// The text each field last sent, in the app's key: a touch that ends an edit with the same text in
    /// it says nothing, so the change it caused can't land after the click that caused it.
    static SENT: RefCell<HashMap<usize, String>> = RefCell::new(HashMap::new());
    /// The tabs each hosted tab bar was last given, by view: a frame that only moved `selected` writes
    /// no items, which would throw away the lens and the gesture a finger is halfway through.
    static TAB_ITEMS: RefCell<HashMap<usize, Vec<(String, String)>>> = RefCell::new(HashMap::new());
}

thread_local! {
    static OVERLAYS: RefCell<Covered> = RefCell::default();
}

/// Coffee's own drawing over the hosted views of one window, by the container holding each: the
/// rects the pointer is Coffee's in, and the Metal view they're measured from.
#[derive(Default)]
struct Covered {
    /// One rect list per container, kept with its capacity.
    by_clip: HashMap<usize, Vec<crate::geom::Rect>>,
    /// The containers this frame filled, to empty before the next.
    used: Vec<usize>,
    /// The Metal view the rects are in the points of, 0 for none.
    metal: usize,
}

/// Whether a touch at `p`, in `clip`'s own points, lands on drawing of Coffee's that lies over it:
/// the app's own bar, say, which the system's view is stacked above but which the app answers for.
fn covered(clip: Id, p: CGPoint) -> bool {
    OVERLAYS.with(|cell| {
        let Ok(c) = cell.try_borrow() else { return false };
        let Some(rects) = c.by_clip.get(&(clip as usize)).filter(|r| !r.is_empty() && c.metal != 0) else { return false };
        // SAFETY: a point converted between two live views, on the main thread.
        let at: CGPoint = unsafe { send(clip, sel!("convertPoint:toView:"), (p, c.metal as Id)) };
        let at = crate::geom::Point { x: at.x as f32, y: at.y as f32 };
        rects.iter().any(|r| r.contains(at))
    })
}

/// A view that isn't there for touches where nothing's in it, so a touch on its empty area reaches
/// what's under it: the hosted views of `.above_native()` drawing, and the Metal view. Nor where
/// Coffee drew something over it: that is Coffee's to answer, and a `UISwitch` beneath it would
/// otherwise take the touch and flip instead of the bar the user aimed at.
fn clip_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    Class(*CLASS.get_or_init(|| {
        extern "C" fn hit_test(this: Id, _: Sel, p: CGPoint, event: Id) -> Id {
            if covered(this, p) {
                return NIL;
            }
            // SAFETY: `[super hitTest:withEvent:]`, on the main thread.
            let hit: Id = unsafe { crate::sys::objc::send_super(this, class!("UIView"), sel!("hitTest:withEvent:"), (p, event)) };
            if hit == this { NIL } else { hit }
        }
        extern "C" fn point_inside(this: Id, _: Sel, p: CGPoint, event: Id) -> bool {
            // SAFETY: `[super pointInside:withEvent:]`, on the main thread.
            let inside: bool = unsafe { crate::sys::objc::send_super(this, class!("UIView"), sel!("pointInside:withEvent:"), (p, event)) };
            inside && !covered(this, p)
        }
        ClassBuilder::new(c"CoffeeClip", class!("UIView"))
            .method(sel!("hitTest:withEvent:"), hit_test as *const c_void, c"@@:{CGPoint=dd}@")
            .method(sel!("pointInside:withEvent:"), point_inside as *const c_void, c"B@:{CGPoint=dd}@")
            .register()
            .0 as usize
    }) as Id)
}

/// The container under the Metal view, a kind of `CoffeeClip`. Nothing in it ever gets a touch.
fn below_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    Class(*CLASS.get_or_init(|| {
        extern "C" fn hit_test(_: Id, _: Sel, _: CGPoint, _: Id) -> Id {
            NIL
        }
        ClassBuilder::new(c"CoffeeBelow", clip_class())
            .method(sel!("hitTest:withEvent:"), hit_test as *const c_void, c"@@:{CGPoint=dd}@")
            .register()
            .0 as usize
    }) as Id)
}
