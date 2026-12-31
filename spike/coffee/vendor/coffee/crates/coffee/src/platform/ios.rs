//! UIKit: the application, its windows, and the CoffeeView that hosts the Metal layer, presented as
//! the same `PlatformWindow` and `PlatformEvent`s AppKit's are.
//!
//! A touch is the pointer: it goes down, moves and lifts as `MouseDown`/`MouseMove`/`MouseUp`, and
//! once it travels past `TOUCH_SLOP` it becomes a scroll instead, so a list scrolls and a button it
//! started on doesn't click. A long press is the right button, so a context menu needs nothing.

use super::{Handler, MouseButton, PlatformEvent, WindowOptions, native};
use crate::event::{Mods, Phase};
use crate::geom::{Insets, Point, Rect};
use crate::style::Haptic;
use crate::Cx;
use crate::sys::objc::{self, send, send_super, Class, ClassBuilder, Id, Sel, Strong, NIL};
use crate::sys::{nsstring, string_from, CGPoint, CGRect, CGSize, MainSource};
use std::cell::{Cell, RefCell, UnsafeCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

#[link(name = "UIKit", kind = "framework")]
unsafe extern "C" {
    fn UIApplicationMain(argc: i32, argv: *mut *mut std::ffi::c_char, principal: Id, delegate: Id) -> i32;
    fn UIGraphicsBeginImageContextWithOptions(size: CGSize, opaque: bool, scale: f64);
    fn UIGraphicsGetImageFromCurrentImageContext() -> Id;
    fn UIGraphicsEndImageContext();
    fn UIGraphicsGetCurrentContext() -> Id;
    fn UIImagePNGRepresentation(image: Id) -> Id;
    static NSRunLoopCommonModes: Id;
    static UIKeyboardFrameEndUserInfoKey: Id;
    static UIKeyboardWillChangeFrameNotification: Id;
    static UIKeyboardWillHideNotification: Id;
    static UIWindowDidBecomeKeyNotification: Id;
    static UIWindowDidResignKeyNotification: Id;
    static UIContentSizeCategoryDidChangeNotification: Id;
    static UIApplicationDidReceiveMemoryWarningNotification: Id;
}

/// Whether `controller` can be presented over right now: one UIKit is not in the middle of showing
/// or letting go of, that is presenting nothing, and whose view is in a window. Anything else
/// makes `presentViewController:` refuse the sheet — quietly, or on an iPad with an exception.
pub(crate) fn is_stable_presenter(controller: Id) -> bool {
    if controller == NIL {
        return false;
    }
    // SAFETY: getters on a live controller and its view, on the main thread.
    unsafe {
        if send::<_, bool>(controller, sel!("isBeingDismissed"), ()) || send::<_, bool>(controller, sel!("isBeingPresented"), ()) {
            return false;
        }
        if send::<_, Id>(controller, sel!("presentedViewController"), ()) != NIL {
            return false;
        }
        attached(send(controller, sel!("view"), ()))
    }
}

/// Whether `view` is in a window: what UIKit requires of an iPad popover's `sourceView`, which it
/// throws `NSGenericException` over when it isn't.
pub(crate) fn attached(view: Id) -> bool {
    if view == NIL {
        return false;
    }
    // SAFETY: `window` on a live view, on the main thread.
    unsafe { send::<_, Id>(view, sel!("window"), ()) != NIL }
}

/// `r` as UIKit will take it: a rect with a coordinate that isn't a number, as an anchor laid out
/// with no size gives, makes `setSourceRect:` throw, so it becomes a 1×1 rect at the top-left.
pub(crate) fn finite_rect(r: Rect) -> CGRect {
    if !(r.x.is_finite() && r.y.is_finite() && r.w.is_finite() && r.h.is_finite()) {
        return CGRect::new(0.0, 0.0, 1.0, 1.0);
    }
    CGRect::new(r.x as f64, r.y as f64, r.w.max(1.0) as f64, r.h.max(1.0) as f64)
}

/// A finger has to travel this far, in points, before the press under it becomes a scroll.
const TOUCH_SLOP: f32 = 5.0;
/// A lift faster than this, in points per second, is a fling the content coasts on.
const FLING_VELOCITY: f64 = 45.0;
/// And only if the finger was still moving this recently, in seconds: a finger held still before
/// lifting lets go of nothing. UIScrollView zeroes the velocity of a finger that stopped
/// within the last couple of refreshes, which is about this long.
const HOLD_STILL: f64 = 0.045;
/// The travel the exit velocity is read over, in seconds: UIScrollView reads the last
/// 20–40 ms of a 120 Hz gesture, so a thumb-flick's acceleration isn't averaged away by a tenth of
/// a second of slower travel before it.
const VELOCITY_WINDOW: f64 = 0.035;
/// And when only one move arrived in that window (a slow touch, a synthetic gesture), the single
/// sample before it counts, this far back.
const VELOCITY_FALLBACK: f64 = 0.080;
/// How far UIKit's predicted touches may lead the finger, in points: a guess beyond this is the
/// predictor overshooting a direction change, and the content would jump and come back.
const PREDICT_LIMIT: f32 = 28.0;
/// Two taps this close in time and place are a double tap, which selects a word in a text input.
const DOUBLE_TAP: f64 = 0.35;
const DOUBLE_TAP_SLOP: f32 = 24.0;
/// A left-edge swipe this far, in points, is the system's back gesture.
const EDGE_BACK_TRAVEL: f64 = 72.0;
/// And one flicked at least this fast, in points per second, is a back gesture however short.
const EDGE_BACK_VELOCITY: f64 = 500.0;

/// Where a press goes when it's taken back: off every node, so the lift can't click.
const AWAY: Point = Point { x: -10000.0, y: -10000.0 };

/// How many touch-to-refresh samples `coffee latency` reports on: about eight seconds of touching.
const LATENCY_KEEP: usize = 512;

thread_local! {
    /// The earliest touch event since the last refresh, by `UITouch.timestamp`: 0 when none is waiting.
    static PENDING_TOUCH: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
    /// Touch-to-refresh samples, as (the touch's timestamp, the vsync the frame was drawn for).
    static LATENCY: RefCell<Vec<(f64, f64)>> = const { RefCell::new(Vec::new()) };
    /// A touch-down stopped a coasting list at hit-test time: the press it makes activates nothing.
    static STOPPED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Notes that a touch event happened at `time`: the next refresh that draws answers it.
fn note_touch_time(time: f64) {
    PENDING_TOUCH.with(|p| {
        if p.get() == 0.0 {
            p.set(time);
        }
    });
}

/// `coffee latency`: how long a touch waits for the refresh that draws it, in milliseconds, as
/// `UITouch.timestamp` to the `CADisplayLink.targetTimestamp` of the frame that answered it. This is
/// the leg Coffee controls: what is left over is the panel's own scan-out.
pub fn latency_report(reset: bool) -> String {
    let samples = if reset { LATENCY.with_borrow_mut(std::mem::take) } else { LATENCY.with_borrow(Clone::clone) };
    if samples.is_empty() {
        return "no touch events recorded yet (`coffee swipe X1 Y1 X2 Y2` or `coffee tap X Y` first; a touch on the glass counts too)\n".into();
    }
    let mut ms: Vec<f64> = samples.iter().map(|&(touch, target)| (target - touch) * 1000.0).collect();
    ms.sort_by(f64::total_cmp);
    let pct = |p: f64| ms[((ms.len() - 1) as f64 * p).round() as usize];
    format!(
        "{} touches  touch to refresh  p50 {:.2}ms  p95 {:.2}ms  max {:.2}ms\n  touch2refresh p50 {:.2} p99 {:.2}\n",
        ms.len(),
        pct(0.5),
        pct(0.95),
        ms[ms.len() - 1],
        pct(0.5),
        pct(0.99)
    )
}

/// `UIEdgeInsets`, in points.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct UIEdgeInsets {
    top: f64,
    left: f64,
    bottom: f64,
    right: f64,
}

/// `CAFrameRateRange`: the refresh rates the display link may pick from.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CAFrameRateRange {
    minimum: f32,
    maximum: f32,
    preferred: f32,
}

/// The range a window asks its display link for on a screen of `max` refreshes a second. A ProMotion
/// screen gets one rate and no other: a range with an 80 Hz floor lets the system ratchet a scroll
/// coast down to 80, which is a frame every other refresh for as long as the coast lasts. A 60 Hz
/// screen has nothing to choose between.
fn refresh_range(max: f32) -> CAFrameRateRange {
    let minimum = if max >= 120.0 { max } else { 80.0f32.min(max) };
    CAFrameRateRange { minimum, maximum: max, preferred: max }
}

type Mount = Rc<Cell<Option<usize>>>;

pub const STATE: &std::ffi::CStr = c"coffeeState";
pub const TOKENIZER: &std::ffi::CStr = c"coffeeTokenizer";

thread_local! {
    /// A test run: every window opens hidden and takes no focus.
    pub static HEADLESS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// A test run's key window: the windows asked to take key, newest last, as (UIWindow, its view).
    static KEYED: RefCell<Vec<(usize, usize)>> = const { RefCell::new(Vec::new()) };
    /// An extension shares the runtime over all mounts. Only the window opened in setup gets a host.
    static EMBEDDED: Cell<bool> = const { Cell::new(false) };
    static HOST: Cell<Option<(Strong, Mount)>> = const { Cell::new(None) };
    /// A unique token per request, before even a deferred setup. Once open the window index
    /// never gets reused, so a deferred close cannot reach a later mount on the same host.
    static MOUNTS: RefCell<HashMap<Id, Mount>> = RefCell::default();
    /// Every window open, as (UIWindow or embedding UIView, its CoffeeView).
    static OPEN: RefCell<Vec<(usize, usize)>> = const { RefCell::new(Vec::new()) };
    /// The windows whose handler is running, innermost last: an event one of them raises for its own
    /// window waits in `PENDING` rather than entering that window's handler a second time.
    static DELIVERING: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    /// What those handlers raised, oldest first, delivered on the next turn of the run loop.
    static PENDING: RefCell<VecDeque<(usize, PlatformEvent)>> = const { RefCell::new(VecDeque::new()) };
    /// A dispatch already waits to deliver `PENDING`.
    static FLUSHING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The app is in the foreground: a display link may run.
    static ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// What finishing launch runs, once UIKit is up.
    static STARTED: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    static ON_LAUNCH: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    /// Windows opened during launch that come on screen once it finishes, retained, with whether
    /// each takes key.
    static SHOW_AFTER_LAUNCH: RefCell<Vec<(usize, bool)>> = const { RefCell::new(Vec::new()) };
    /// Windows made key before their scene was attached (`make_key`), for `attach_windows` to make
    /// key again.
    static KEY_UNATTACHED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    /// UIKit has finished launching.
    static LAUNCHED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The app's one launch, with `started`, its launch windows, `on_launch` and `finished_launching`,
    /// has run: the app delegate and a scene both ask for it, and only the first gets it.
    static LAUNCH_RAN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The UIWindowScene the app is showing in, kept while it is connected.
    static SCENE: RefCell<Option<Strong>> = const { RefCell::new(None) };
    /// The URLs a headless run was asked to open, oldest first.
    static OPENED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// The hardware keys held, for telling the system's auto-repeat from a second press.
    static HELD: RefCell<Vec<(String, Mods)>> = const { RefCell::new(Vec::new()) };
    /// The generators a haptic plays through, made the first time each is asked for.
    static HAPTICS: std::cell::Cell<[Option<usize>; 7]> = const { std::cell::Cell::new([None; 7]) };
    /// The Dynamic Type scale last read, or 0 while it hasn't been.
    static TEXT_SCALE: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) };
    /// The system colours read so far, for the light and the dark appearance.
    static SYSTEM_COLORS: std::cell::Cell<[Option<[f32; 3]>; 2]> = const { std::cell::Cell::new([None; 2]) };
}

/// Whether the app was started to open documents, which `UIApplication` says in its launch options.
fn opens_documents(_options: Id) -> bool {
    false
}

/// Keeps the app running with no windows open: an iOS app does until it is killed, so this is only
/// here for the apps that ask.
pub fn stay_open_without_windows() {}

/// Quitting is the user's swipe: the app has no say, so this does nothing.
pub fn quit_after(_seconds: f64) {}

/// Answers a quit that `on_should_quit` put off. iOS never asks an app whether it may end, so there
/// is no quit for an answer to arrive at: it fails the way a Mac's does when nothing is waiting.
#[track_caller]
pub fn reply_to_quit(go: bool) {
    panic!(
        "cx.reply_to_quit({go}) with no quit waiting for an answer\n  help: an iOS app ends when the user swipes it away; nothing here asks whether it may"
    );
}

/// Asks to quit, as an app that quits itself does.
pub fn ask_to_quit() {
    std::process::exit(0);
}

#[allow(dead_code)]
#[link(name = "UIKit", kind = "framework")]
unsafe extern "C" {
    fn UIAccessibilityIsReduceMotionEnabled() -> bool;
}

/// Whether the user turned on Reduce Motion (Settings ▸ Accessibility ▸ Motion).
#[allow(dead_code)]
pub fn reduce_motion() -> bool {
    // SAFETY: a UIKit C function with no arguments, answering a setting.
    unsafe { UIAccessibilityIsReduceMotionEnabled() }
}

/// Runs the app as an accessory: an iOS app has no Dock icon or menu bar to leave out, so its
/// windows work as usual and nothing else changes.
pub fn accessory() {}

/// An iOS app has no login items to be one of.
pub fn login_item() -> crate::app::LoginItem {
    crate::app::LoginItem::Unavailable
}

/// Changes nothing, with no login items to change.
pub fn set_login_item(_on: bool) -> Result<crate::app::LoginItem, String> {
    Ok(login_item())
}

/// An iOS app is never opened at login.
pub fn opened_at_login() -> bool {
    false
}

/// An iOS app has no Dock icon.
pub fn dock_icon() -> bool {
    false
}

/// Changes nothing, with no Dock to show an icon in.
pub fn set_dock_icon(_shown: bool) {}

/// Makes every window open hidden and non-activating, so a test run shows nothing. Call it before
/// `run`.
pub fn set_headless() {
    HEADLESS.set(true);
    crate::sys::pasteboard::keep_clipboard_private();
    ACTIVE.set(true);
}

/// Whether this is a test run (`set_headless`).
pub(crate) fn headless() -> bool {
    HEADLESS.get()
}

/// The app's screens one device pixel per point at: `UIScreen.scale`, 3 on a Pro.
pub fn main_screen_scale() -> f64 {
    // SAFETY: a class getter and an instance getter, on the main thread.
    let scale: f64 = unsafe {
        let screen: Id = class!("UIScreen").send(sel!("mainScreen"), ());
        send(screen, sel!("scale"), ())
    };
    if scale > 0.0 { scale } else { 2.0 }
}

/// The main screen's backing scale, for measuring before any window exists.
pub fn main_scale() -> f32 {
    main_screen_scale() as f32
}

/// Whether a finger is down right now.
pub fn buttons_down() -> bool {
    OPEN.with_borrow(|open| {
        open.iter().any(|&(_, view)| {
            let view = view as Id;
            state(view).is_some_and(|s| s.touch.borrow().active())
        })
    })
}

/// The modifier keys held on a hardware keyboard right now.
pub fn current_mods() -> Mods {
    OPEN.with_borrow(|open| open.first().and_then(|&(_, view)| state(view as Id)).map_or_else(Mods::default, |s| s.mods.get()))
}

/// The UIEvent being handled: an iOS touch has no event object to hand out, so this is nil.
pub fn current_event() -> Id {
    NIL
}

/// Starts dragging the window with the touch being handled: an iOS window fills its screen and
/// never moves, so this does nothing.
pub fn begin_window_drag(_window: Id) {}

/// The windows the app has, in the order UIKit keeps them.
pub fn ordered_windows() -> Vec<Id> {
    OPEN.with_borrow(|open| open.iter().map(|&(w, _)| w as Id).rev().collect())
}

/// Commits the current Core Animation transaction now instead of at the end of this run-loop turn.
pub fn flush() {
    // SAFETY: a class method with no arguments, on the main thread.
    unsafe {
        let _: () = class!("CATransaction").send(sel!("flush"), ());
    }
}

/// The system's text insertion point colour is read once per appearance, and forgotten when the
/// appearance changes.
pub(crate) fn forget_system_colors() {
    SYSTEM_COLORS.with(|s| s.set([None; 2]));
}

/// Sets the whole app's appearance: "dark", "light", or "system" to follow the system again. For
/// `coffee appearance`, so both looks can be checked from the terminal.
pub fn set_app_appearance(look: &str) {
    let style: isize = match look {
        "dark" => 2,
        "light" => 1,
        _ => 0,
    };
    for window in ordered_windows() {
        // SAFETY: live UIWindows of this app, on the main thread.
        unsafe {
            let _: () = send(window, sel!("setOverrideUserInterfaceStyle:"), (style,));
        }
    }
}

/// Opens `url` with the system's handler for it: the default browser for a web page. A headless run
/// opens nothing and keeps the URL for `take_opened`.
pub fn open_url(url: &str) {
    if embedded() {
        return;
    }
    if HEADLESS.get() {
        OPENED.with_borrow_mut(|o| o.push(url.to_string()));
        return;
    }
    // SAFETY: UIKit class methods and a URL built here, on the main thread; the handler may be nil.
    unsafe {
        let text = nsstring(url);
        let target: Id = class!("NSURL").send(sel!("URLWithString:"), (text,));
        if target == NIL {
            return;
        }
        let app: Id = class!("UIApplication").send(sel!("sharedApplication"), ());
        let _: () = send(app, sel!("openURL:options:completionHandler:"), (target, NIL, NIL));
    }
}

/// The URLs `open_url` kept, oldest first; the list is empty afterwards.
pub fn take_opened() -> Vec<String> {
    OPENED.with_borrow_mut(std::mem::take)
}

/// The user's Dynamic Type text scale: `UIFontMetrics`'s factor for a 17 pt body, read once and kept
/// until the user picks another size.
pub fn text_scale() -> f32 {
    let cached = TEXT_SCALE.with(std::cell::Cell::get);
    if cached > 0.0 {
        return cached;
    }
    // SAFETY: UIKit class and instance methods, on the main thread; a missing metrics object reads 0.
    let scaled: f64 = unsafe {
        let metrics: Id = send(class!("UIFontMetrics").0, sel!("defaultMetrics"), ());
        if metrics == NIL { 0.0 } else { send(metrics, sel!("scaledValueForValue:"), (17.0f64,)) }
    };
    let scale = if scaled.is_finite() && scaled > 0.0 { (scaled as f32 / 17.0).clamp(0.75, 3.5) } else { 1.0 };
    TEXT_SCALE.with(|s| s.set(scale));
    scale
}

/// The user picked another Dynamic Type size: the scale is read again, and every window that showed
/// text laid out from it re-renders and reflows.
pub(crate) fn content_size_changed() {
    TEXT_SCALE.with(|s| s.set(0.0));
    let _ = crate::task::try_with_cx(Cx::text_scale_changed);
}

/// Plays a system haptic tap: an impact for the presses, the selection tick, or a notification's
/// pattern. The generators are made once and kept for the life of the app.
pub fn haptic(kind: Haptic) {
    if HEADLESS.get() {
        return;
    }
    let slot = match kind {
        Haptic::Light => 0,
        Haptic::Medium => 1,
        Haptic::Heavy => 2,
        Haptic::Soft => 3,
        Haptic::Rigid => 4,
        Haptic::Selection => 5,
        Haptic::Success | Haptic::Warning | Haptic::Error => 6,
    };
    objc::autoreleasepool(|| {
        let generator = haptic_generator(slot);
        // SAFETY: a live feedback generator, on the main thread.
        unsafe {
            match kind {
                Haptic::Selection => {
                    let _: () = send(generator, sel!("selectionChanged"), ());
                }
                Haptic::Success => {
                    let _: () = send(generator, sel!("notificationOccurred:"), (0isize,));
                }
                Haptic::Warning => {
                    let _: () = send(generator, sel!("notificationOccurred:"), (1isize,));
                }
                Haptic::Error => {
                    let _: () = send(generator, sel!("notificationOccurred:"), (2isize,));
                }
                _ => {
                    let _: () = send(generator, sel!("impactOccurred"), ());
                }
            }
            let _: () = send(generator, sel!("prepare"), ());
        }
    });
}

fn haptic_generator(slot: usize) -> Id {
    if let Some(g) = HAPTICS.with(|h| h.get()[slot]) {
        return g as Id;
    }
    // SAFETY: UIKit class methods, on the main thread; the generator is retained in the table below.
    let generator = unsafe {
        let g: Id = match slot {
            0..=4 => {
                let g: Id = send(class!("UIImpactFeedbackGenerator").0, sel!("alloc"), ());
                send(g, sel!("initWithStyle:"), (slot as isize,))
            }
            5 => class!("UISelectionFeedbackGenerator").alloc_init(),
            _ => class!("UINotificationFeedbackGenerator").alloc_init(),
        };
        let _: () = send(g, sel!("prepare"), ());
        g
    };
    let kept = unsafe { objc::objc_retain(generator) } as usize;
    HAPTICS.with(|h| {
        let mut all = h.get();
        all[slot] = Some(kept);
        h.set(all);
    });
    generator
}

/// `coffee shot --composited`: the window as the screen shows it, Metal layer, sheets and all, drawn
/// into a bitmap and written as a PNG. A process may always read its own layers, so this needs no
/// permission.
pub fn shoot_window(_number: isize, path: &str) -> String {
    let Some(window) = ordered_windows().first().copied().or_else(key_window) else {
        return "error: no window to shoot\n".into();
    };
    // SAFETY: live UIWindows and UIKit's graphics functions, on the main thread, inside a pool for
    // the image and its PNG data.
    let written = crate::sys::objc::autoreleasepool(|| unsafe {
        let bounds: CGRect = send(window, sel!("bounds"), ());
        if bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
            return false;
        }
        let scale = main_screen_scale();
        UIGraphicsBeginImageContextWithOptions(bounds.size, false, scale);
        let drawn: bool = send(window, sel!("drawViewHierarchyInRect:afterScreenUpdates:"), (bounds, false));
        if !drawn {
            let context = UIGraphicsGetCurrentContext();
            if context == NIL {
                UIGraphicsEndImageContext();
                return false;
            }
            let layer: Id = send(window, sel!("layer"), ());
            let _: () = send(layer, sel!("renderInContext:"), (context,));
        }
        let image = UIGraphicsGetImageFromCurrentImageContext();
        UIGraphicsEndImageContext();
        if image == NIL {
            return false;
        }
        let data = UIImagePNGRepresentation(image);
        if data == NIL {
            return false;
        }
        let len: usize = send(data, sel!("length"), ());
        let bytes: *const u8 = send(data, sel!("bytes"), ());
        if len == 0 || bytes.is_null() {
            return false;
        }
        std::fs::write(path, std::slice::from_raw_parts(bytes, len)).is_ok()
    });
    if written { format!("wrote {path} (one window)\n") } else { format!("error: can't write {path}\n") }
}

/// The window the user is typing into, or failing that the first one open.
fn key_window() -> Option<Id> {
    OPEN.with_borrow(|open| {
        open.iter().map(|&(w, _)| w as Id).find(|&w| {
            // SAFETY: a live UIWindow, on the main thread.
            unsafe { send(w, sel!("isKeyWindow"), ()) }
        })
    })
}

pub fn state(view: Id) -> Option<&'static ViewState> {
    let p = objc::ivar_get(view, STATE) as *const ViewState;
    // SAFETY: set once in `PlatformWindow::open`, freed in the view's dealloc; UIKit calls us on the
    // main thread, and everything that changes inside it is a `Cell` or a `RefCell`.
    unsafe { p.as_ref() }
}

pub fn emit(view: Id, event: PlatformEvent) {
    let id = view as usize;
    if DELIVERING.with_borrow(|running| running.contains(&id)) {
        PENDING.with_borrow_mut(|pending| pending.push_back((id, event)));
    } else {
        deliver(id, event);
    }
    flush_pending();
}

/// Hands what the handlers raised to the next turn of the run loop, one dispatch at a time. The app's
/// context is borrowed for the rest of this turn, and so is the state of a window a handler closed:
/// by the next turn both are settled again, and an event whose window is gone is dropped there.
fn flush_pending() {
    if PENDING.with_borrow(VecDeque::is_empty) || FLUSHING.replace(true) {
        return;
    }
    crate::sys::dispatch_main_after(0.0, Box::new(|| {
        FLUSHING.set(false);
        while let Some((at, event)) = PENDING.with_borrow_mut(VecDeque::pop_front) {
            if still_open(at) {
                emit(at as Id, event);
            }
        }
    }));
}

/// Whether the view `id` is still one of the app's windows. It is a list of plain numbers, so it can
/// be asked after a handler has closed a window, when that window's state is already gone.
fn still_open(id: usize) -> bool {
    OPEN.with_borrow(|open| open.iter().any(|&(_, view)| view == id))
}

/// Runs one event through the handler of the window whose view is `id`.
fn deliver(id: usize, event: PlatformEvent) {
    let Some(state) = state(id as Id) else { return };
    // SAFETY: `DELIVERING` keeps this window's handler from being entered twice on one stack, and the
    // state lives until the view's `dealloc`, which `destroy` only reaches after the handler that
    // asked for the close has returned. Nothing below touches the state once the handler has run.
    let handler = unsafe { &mut *state.handler.get() };
    DELIVERING.with_borrow_mut(|running| running.push(id));
    (handler)(event);
    DELIVERING.with_borrow_mut(|running| running.pop());
}

/// The `CoffeeView` of the window the app calls `window`.
fn view_of_window(window: usize) -> Id {
    OPEN.with_borrow(|o| o.iter().find(|(w, _)| *w == window).map_or(NIL, |&(_, v)| v as Id))
}

/// Makes the offset the finger's real travel again: whatever a predicted touch drew past the finger
/// comes back. Called for a refresh the finger didn't move on (it stopped, or the touch is over), so
/// a prediction never outlives the movement it guessed at.
fn settle_prediction(view: Id) {
    if view == NIL {
        return;
    }
    let Some(state) = state(view) else { return };
    let (pos, delta, mods) = {
        let mut touch = state.touch.borrow_mut();
        if touch.moved {
            touch.moved = false;
            return;
        }
        if touch.pred == Point::default() {
            return;
        }
        let delta = Point { x: -touch.pred.x, y: -touch.pred.y };
        let pos = touch.last;
        touch.pred = Point::default();
        (pos, delta, state.mods.get())
    };
    let time = crate::sys::media_time();
    emit(view, PlatformEvent::Scroll { pos, delta, precise: true, phase: Phase::Changed, momentum: Phase::None, mods, time, velocity: None });
}

/// Keeps `elements` (an NSArray) as the view's accessibility children for as long as the app is busy
/// when next asked, such as during an inspector command.
pub(crate) fn keep_elements(view: Id, elements: Id) {
    if let Some(s) = state(view) {
        *s.elements.borrow_mut() = Some(Strong::retain(elements));
    }
}

/// Tells the view's window it gained or lost key.
pub(crate) fn focus_changed(view: Id, key: bool) {
    emit(view, PlatformEvent::Focus(key));
}

/// The name of the key with HID usage code `code`: the keys that type no character by their code,
/// else the character `typed` gives with no modifiers, lowercased. A character outside the Latin
/// script is named by the ANSI key at its place, as the system matches shortcuts on such layouts.
pub(crate) fn key_for(code: u16, typed: impl FnOnce() -> String) -> String {
    if let Some(name) = named_key(code) {
        return name.to_string();
    }
    let typed = typed().to_lowercase();
    if let Some(first) = typed.chars().next()
        && !first.is_ascii()
        && !matches!(first as u32, 0xa0..=0x24f | 0x1e00..=0x1eff)
        && let Some(place) = ansi_place(code)
    {
        return place.to_string();
    }
    typed
}

/// As `key_for`, written into `out` and reusing its capacity: a hardware keystroke comes through here
/// and shouldn't leave three strings behind on the typing path.
pub(crate) fn key_for_into(code: u16, typed: impl FnOnce(&mut String), out: &mut String) {
    out.clear();
    if let Some(name) = named_key(code) {
        out.push_str(name);
        return;
    }
    typed(out);
    let first = out.chars().next();
    if let Some(first) = first
        && !first.is_ascii()
        && !matches!(first as u32, 0xa0..=0x24f | 0x1e00..=0x1eff)
        && let Some(place) = ansi_place(code)
    {
        out.clear();
        out.push_str(place);
        return;
    }
    if out.is_ascii() {
        out.make_ascii_lowercase();
    } else {
        *out = out.to_lowercase();
    }
}

/// The name of a key that types no character, by its HID usage code.
fn named_key(code: u16) -> Option<&'static str> {
    const FUNCTION_KEYS: [&str; 12] =
        ["f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12"];
    Some(match code {
        0x28 => "enter",
        0x29 => "escape",
        0x2a => "backspace",
        0x2b => "tab",
        0x2c => "space",
        0x3a..=0x45 => FUNCTION_KEYS[usize::from(code - 0x3a)],
        0x4a => "home",
        0x4b => "pageup",
        0x4c => "delete",
        0x4d => "end",
        0x4e => "pagedown",
        0x4f => "right",
        0x50 => "left",
        0x51 => "down",
        0x52 => "up",
        _ => return None,
    })
}

/// The ANSI key at HID usage `code`, for a layout that types something else there.
fn ansi_place(code: u16) -> Option<&'static str> {
    const LETTERS: [&str; 26] = [
        "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r",
        "s", "t", "u", "v", "w", "x", "y", "z",
    ];
    const DIGITS: [&str; 10] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"];
    Some(match code {
        0x04..=0x1d => LETTERS[usize::from(code - 0x04)],
        0x1e..=0x27 => DIGITS[usize::from(code - 0x1e)],
        0x2d => "-",
        0x2e => "=",
        0x2f => "[",
        0x30 => "]",
        0x31 => "\\",
        0x33 => ";",
        0x34 => "'",
        0x35 => "`",
        0x36 => ",",
        0x37 => ".",
        0x38 => "/",
        _ => return None,
    })
}

fn mods_from(flags: usize) -> Mods {
    Mods { shift: flags & (1 << 17) != 0, ctrl: flags & (1 << 18) != 0, alt: flags & (1 << 19) != 0, cmd: flags & (1 << 20) != 0 }
}

pub(crate) fn embedded() -> bool {
    EMBEDDED.get()
}

/// Detach retires a mount immediately, even if closing its window had to wait for the Cx.
pub(crate) fn mounted(index: usize) -> bool {
    MOUNTS.with_borrow(|m| m.values().any(|token| token.get() == Some(index)))
}

/// There is no presenter to retry later, either. Leave presentation to the host.
pub(crate) fn host_presents(method: &str) -> bool {
    if !embedded() { return false; }
    eprintln!("coffee: cx.{method} is unavailable in an embedded view; present from your UIKit controller instead");
    true
}

/// Fills a UIKit view with the one window `setup` opens, without starting an application.
///
/// # Safety
/// Pass a live `UIView *` on the main thread. Pair each mount with `ios::detach(host)` to
/// release the host. Use `native::field` for editing and the host controller for presentations.
pub unsafe fn embed(host: *mut c_void, setup: impl FnOnce(&mut Cx) + 'static) {
    assert!(crate::sys::is_main_thread() && host != NIL, "coffee::ios::embed needs a UIView on the main thread");
    assert!(!LAUNCH_RAN.get(), "coffee::ios::embed and coffee::run can't share a process\n  help: use only embed in a UIKit host");
    let first = !EMBEDDED.replace(true);
    if first {
        let gpu = crate::gpu::Gpu::start();
        crate::text::warm_up();
        crate::app::start_cx(gpu.wait());
    }
    let host = Strong::retain(host);
    let mount = Rc::new(Cell::new(None));
    MOUNTS.with_borrow_mut(|m| {
        assert!(!m.contains_key(&host.id()), "UIView already hosts Coffee\n  help: call coffee::ios::detach(host) first");
        m.insert(host.id(), mount.clone());
    });
    crate::task::with_cx(move |cx| {
        let id = host.id();
        let current = || MOUNTS.with_borrow(|m| m.get(&id).is_some_and(|token| Rc::ptr_eq(token, &mount)));
        if !current() { return; }
        let old = view_of_window(id as usize);
        if old != NIL && let Some(s) = state(old) {
            cx.close_window(crate::WindowId(s.index as u32));
        }
        HOST.set(Some((host, mount.clone())));
        setup(cx);
        assert!(HOST.take().is_none(), "empty coffee::ios::embed setup\n  help: call cx.window(..) once in setup");
        if !current() && let Some(index) = mount.get() {
            cx.close_window(crate::WindowId(index as u32));
        }
        crate::task::drain_waiting(cx);
    });
    if first {
        crate::task::with_cx(|cx| cx.finished_launching(false));
    }
}

/// Removes the Coffee child from `host` on the main thread, doing nothing if already detached.
pub fn detach(host: *mut c_void) {
    assert!(crate::sys::is_main_thread(), "call coffee::ios::detach on the main thread");
    if let Some(index) = MOUNTS.with_borrow_mut(|m| m.remove(&host)).and_then(|token| token.get()) {
        crate::task::with_cx(move |cx| cx.close_window(crate::WindowId(index as u32)));
    }
}

/// Runs the app: UIKit owns the main thread from here, and never gives it back. `started` and
/// `on_launch` run once launch fires, which is where the Metal device, the shaders and the app's
/// setup get ready: on a plist with a scene manifest when its first scene connects, so its windows
/// belong to that scene, and on a legacy plist from `application:didFinishLaunchingWithOptions:`.
pub fn run(started: impl FnOnce() + 'static, on_launch: Box<dyn FnOnce()>) -> ! {
    assert!(!embedded(), "coffee::run after coffee::ios::embed\n  help: use only embed in a UIKit host");
    STARTED.with(|s| *s.borrow_mut() = Some(Box::new(started)));
    ON_LAUNCH.with(|l| *l.borrow_mut() = Some(on_launch));
    let _ = app_delegate_class();
    let _ = scene_delegate_class();
    let arg0 = c"coffee";
    let mut argv = [arg0.as_ptr() as *mut std::ffi::c_char, std::ptr::null_mut()];
    objc::autoreleasepool(|| {
        // SAFETY: UIKit's entry point, on the main thread, with the delegate class registered above;
        // it returns only when the app ends.
        let status = unsafe { UIApplicationMain(1, argv.as_mut_ptr(), NIL, nsstring("CoffeeAppDelegate")) };
        std::process::exit(status)
    })
}

/// The app's one launch: `started`, the windows that waited for launch, `on_launch` and
/// `cx.finished_launching`. `application:didFinishLaunchingWithOptions:` and a scene connecting both
/// ask for it, and only the first runs it.
fn launch_once(to_open: bool) {
    if LAUNCH_RAN.replace(true) {
        return;
    }
    crate::probe::mark("did_finish_launching");
    LAUNCHED.set(true);
    if let Some(f) = STARTED.with(|s| s.borrow_mut().take()) {
        f();
    }
    for (window, key) in SHOW_AFTER_LAUNCH.with(|s| std::mem::take(&mut *s.borrow_mut())) {
        // SAFETY: retained when queued, released here, on the main thread.
        unsafe {
            let window = window as Id;
            if key {
                make_key(window);
            } else {
                let _: () = send(window, sel!("setHidden:"), (false,));
            }
            let _: () = send(window, sel!("release"), ());
        }
        crate::probe::mark("window_shown");
    }
    if let Some(f) = ON_LAUNCH.with(|l| l.borrow_mut().take()) {
        f();
    }
    crate::task::with_cx(move |cx| cx.finished_launching(to_open));
}

/// Whether the app's Info.plist declares scenes (`UIApplicationSceneManifest`): UIKit then connects
/// one, and launch waits for it so the app's windows are made in that scene.
fn has_scene_manifest() -> bool {
    // SAFETY: NSBundle class and instance getters, on the main thread; nil means the key is absent.
    unsafe {
        let bundle: Id = send(class!("NSBundle").0, sel!("mainBundle"), ());
        if bundle == NIL {
            return false;
        }
        let manifest: Id = send(bundle, sel!("objectForInfoDictionaryKey:"), (nsstring("UIApplicationSceneManifest"),));
        manifest != NIL
    }
}

/// Moves the windows opened during launch into `scene`: a window made before its scene was attached
/// is a bare `initWithFrame:` window until then, and a scene app shows nothing outside one.
fn attach_windows(scene: Id) {
    let windows = OPEN.with_borrow(|o| o.clone());
    let key = KEY_UNATTACHED.take();
    for (window, _) in windows {
        let again = key.contains(&window);
        // SAFETY: live UIWindows and their scene, on the main thread.
        unsafe {
            let window = window as Id;
            let _: () = send(window, sel!("setWindowScene:"), (scene,));
            if again {
                let _: () = send(window, sel!("makeKeyAndVisible"), ());
            }
            let screen: Id = send(scene, sel!("screen"), ());
            if screen != NIL {
                let bounds: CGRect = send(screen, sel!("bounds"), ());
                if bounds.size.width > 0.0 && bounds.size.height > 0.0 {
                    let _: () = send(window, sel!("setFrame:"), (bounds,));
                }
            }
        }
    }
}

/// Shows `window` and makes it key. UIKit only half does so for a window outside a scene: it never
/// posts `UIWindowDidBecomeKeyNotification`, and a view that becomes first responder in the window
/// brings up no keyboard, even once the window is in a scene. `attach_windows` makes it key again.
fn make_key(window: Id) {
    // SAFETY: a live UIWindow, on the main thread.
    let scene: Id = unsafe {
        let _: () = send(window, sel!("makeKeyAndVisible"), ());
        send(window, sel!("windowScene"), ())
    };
    if scene == NIL {
        KEY_UNATTACHED.with_borrow_mut(|k| k.push(window as usize));
    }
}

/// The URLs in a collection of `NSURL`s or `UIOpenURLContext`s, as the app hears them.
fn urls_in(contexts: Id) -> Vec<String> {
    // SAFETY: an NSSet of URL contexts or an NSArray of URLs UIKit handed us, on the main thread;
    // `allObjects` on a set is its NSArray.
    unsafe {
        if contexts == NIL {
            return Vec::new();
        }
        let set: bool = send(contexts, sel!("isKindOfClass:"), (class!("NSSet").0,));
        let list: Id = if set { send(contexts, sel!("allObjects"), ()) } else { contexts };
        if list == NIL {
            return Vec::new();
        }
        let count: usize = send(list, sel!("count"), ());
        let mut urls = Vec::with_capacity(count);
        for i in 0..count {
            let item: Id = send(list, sel!("objectAtIndex:"), (i,));
            if item == NIL {
                continue;
            }
            let context: bool = send(item, sel!("isKindOfClass:"), (class!("UIOpenURLContext").0,));
            let url: Id = if context { send(item, sel!("URL"), ()) } else { item };
            if url != NIL {
                urls.push(string_from(send(url, sel!("absoluteString"), ())));
            }
        }
        urls
    }
}

/// The scene the app is showing in, or nil while none is connected.
fn active_scene() -> Id {
    SCENE.with_borrow(|s| s.as_ref().map_or(NIL, Strong::id))
}

/// The scene is active and taking touches: the app is in the foreground, so its links may run.
fn scene_became_active() {
    ACTIVE.set(true);
    apply_links();
    if let Some(window) = key_window() {
        let view: Id = root_view(window);
        emit(view, PlatformEvent::Focus(true));
    }
}

/// The scene is no longer taking touches: pause every link, and let go of the keyboard.
fn scene_will_resign_active() {
    ACTIVE.set(false);
    apply_links();
    for &(_, view) in OPEN.with_borrow(|o| o.clone()).iter() {
        emit(view as Id, PlatformEvent::Focus(false));
    }
}

/// Gives every window's layer two drawables instead of three: a third is another window of pixels
/// held for nothing, and the app is either in the background or short of memory. Coming back to the
/// foreground takes it again (`Cx::resumed`), and so does the next frame that draws back to back.
fn reduce_drawables() {
    for &(_, view) in OPEN.with_borrow(|o| o.clone()).iter() {
        // SAFETY: a live view and its own layer, on the main thread.
        unsafe {
            let layer: Id = send(view as Id, sel!("layer"), ());
            if layer != NIL {
                let _: () = send(layer, sel!("setMaximumDrawableCount:"), (2usize,));
            }
        }
        native::set_upper_drawables(view as Id, 2);
    }
    let _ = crate::task::try_with_cx(Cx::drawables_reduced);
}

/// The scene is in the background: every animation stops and the caches give back what no window is
/// drawing, so a phone under memory pressure keeps this app alive. Its next frame draws anew.
fn scene_did_enter_background() {
    ACTIVE.set(false);
    apply_links();
    reduce_drawables();
    for window in ordered_windows() {
        // SAFETY: a live UIWindow and its layer, on the main thread.
        unsafe {
            let layer: Id = send(window, sel!("layer"), ());
            if layer != NIL {
                let _: () = send(layer, sel!("removeAllAnimations"), ());
            }
        }
    }
    let _ = crate::task::try_with_cx(Cx::trim_memory);
}

/// The scene is coming back: its windows draw a fresh frame before they are seen again, and a
/// ProMotion window takes its third drawable back from the screen it is on.
fn scene_will_enter_foreground() {
    for &(view, _) in VIEW_LINKS.with_borrow(|v| v.clone()).iter() {
        apply_refresh(view as Id);
    }
    let _ = crate::task::try_with_cx(Cx::resumed);
}

/// The delegate UIKit calls: launch, activation, and the URLs the app is asked to open.
fn app_delegate_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let cls = *CLASS.get_or_init(|| {
        extern "C" fn did_finish(_this: Id, _: Sel, _app: Id, options: Id) -> bool {
            ACTIVE.set(true);
            let to_open = opens_documents(options);
            if has_scene_manifest() {
                crate::sys::dispatch_main_after(0.0, move || {
                    if active_scene() == NIL {
                        launch_once(to_open);
                    }
                });
            } else {
                launch_once(to_open);
            }
            true
        }
        /// The scene configuration for a connecting session: ours, named as the plist names it, with
        /// `CoffeeSceneDelegate` as its delegate.
        extern "C" fn configuration_for(_this: Id, _: Sel, _app: Id, session: Id, _options: Id) -> Id {
            // SAFETY: UIKit's own objects, on the main thread; the role is the session's to name.
            unsafe {
                let role: Id = send(session, sel!("role"), ());
                let configuration: Id = send(
                    class!("UISceneConfiguration").0,
                    sel!("configurationWithName:sessionRole:"),
                    (nsstring("Default Configuration"), role),
                );
                let _: () = send(configuration, sel!("setDelegateClass:"), (scene_delegate_class().0,));
                configuration
            }
        }
        extern "C" fn open_urls(_this: Id, _: Sel, _app: Id, url: Id, _options: Id) -> bool {
            let urls = urls_in(url);
            if urls.is_empty() {
                return false;
            }
            crate::task::with_cx(move |cx| cx.urls_opened(&urls));
            true
        }
        extern "C" fn became_active(_this: Id, _: Sel, _app: Id) {
            scene_became_active();
        }
        extern "C" fn will_resign_active(_this: Id, _: Sel, _app: Id) {
            scene_will_resign_active();
        }
        extern "C" fn did_enter_background(_this: Id, _: Sel, _app: Id) {
            scene_did_enter_background();
        }
        extern "C" fn received_memory_warning(_this: Id, _: Sel, _app: Id) {
            memory_warning();
        }
        ClassBuilder::new(c"CoffeeAppDelegate", class!("UIResponder"))
            .method(
                sel!("application:didFinishLaunchingWithOptions:"),
                did_finish as *const c_void,
                c"B@:@@",
            )
            .method(
                sel!("application:configurationForConnectingSceneSession:options:"),
                configuration_for as *const c_void,
                c"@@:@@@",
            )
            .method(sel!("application:openURL:options:"), open_urls as *const c_void, c"B@:@@@")
            .method(sel!("applicationDidBecomeActive:"), became_active as *const c_void, c"v@:@")
            .method(sel!("applicationWillResignActive:"), will_resign_active as *const c_void, c"v@:@")
            .method(sel!("applicationDidEnterBackground:"), did_enter_background as *const c_void, c"v@:@")
            .method(sel!("applicationDidReceiveMemoryWarning:"), received_memory_warning as *const c_void, c"v@:@")
            .register()
            .0 as usize
    });
    Class(cls as Id)
}

/// iOS says memory is short: every window pauses nothing, but the caches give back every decoded
/// image, symbol and texture that no frame has drawn, so nothing on screen loses its pixels, and the
/// third drawable goes with them until a frame needs it again.
fn memory_warning() {
    reduce_drawables();
    let _ = crate::task::try_with_cx(Cx::trim_memory);
}

/// The scene delegate: the app's windows belong to a `UIWindowScene`, and its lifetime is what the
/// app hears once the first one connects.
fn scene_delegate_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let cls = *CLASS.get_or_init(|| {
        extern "C" fn will_connect(_this: Id, _: Sel, scene: Id, _session: Id, options: Id) {
            crate::probe::mark("scene_connected");
            SCENE.with_borrow_mut(|s| *s = Some(Strong::retain(scene)));
            attach_windows(scene);
            let urls = {
                // SAFETY: the scene connection options and their URL contexts, on the main thread.
                let contexts: Id = if options == NIL {
                    NIL
                } else {
                    unsafe { send(options, sel!("URLContexts"), ()) }
                };
                urls_in(contexts)
            };
            launch_once(false);
            if !urls.is_empty() {
                crate::task::with_cx(move |cx| cx.urls_opened(&urls));
            }
        }
        extern "C" fn open_url_contexts(_this: Id, _: Sel, _scene: Id, contexts: Id) {
            let urls = urls_in(contexts);
            if !urls.is_empty() {
                crate::task::with_cx(move |cx| cx.urls_opened(&urls));
            }
        }
        extern "C" fn became_active(_this: Id, _: Sel, _scene: Id) {
            scene_became_active();
        }
        extern "C" fn will_resign_active(_this: Id, _: Sel, _scene: Id) {
            scene_will_resign_active();
        }
        extern "C" fn did_enter_background(_this: Id, _: Sel, _scene: Id) {
            scene_did_enter_background();
        }
        extern "C" fn will_enter_foreground(_this: Id, _: Sel, _scene: Id) {
            scene_will_enter_foreground();
        }
        /// The scene went away: the next window opened belongs to whatever scene is connected then.
        extern "C" fn did_disconnect(_this: Id, _: Sel, scene: Id) {
            SCENE.with_borrow_mut(|s| {
                if s.as_ref().is_some_and(|held| held.id() == scene) {
                    *s = None;
                }
            });
        }
        ClassBuilder::new(c"CoffeeSceneDelegate", class!("NSObject"))
            .protocol(c"UISceneDelegate")
            .method(sel!("scene:willConnectToSession:options:"), will_connect as *const c_void, c"v@:@@@")
            .method(sel!("scene:openURLContexts:"), open_url_contexts as *const c_void, c"v@:@@")
            .method(sel!("sceneDidBecomeActive:"), became_active as *const c_void, c"v@:@")
            .method(sel!("sceneWillResignActive:"), will_resign_active as *const c_void, c"v@:@")
            .method(sel!("sceneDidEnterBackground:"), did_enter_background as *const c_void, c"v@:@")
            .method(sel!("sceneWillEnterForeground:"), will_enter_foreground as *const c_void, c"v@:@")
            .method(sel!("sceneDidDisconnect:"), did_disconnect as *const c_void, c"v@:@")
            .register()
            .0 as usize
    });
    Class(cls as Id)
}

/// The CoffeeView inside `window`.
fn root_view(window: Id) -> Id {
    // SAFETY: a live UIWindow, on the main thread; its root view controller holds the CoffeeView.
    unsafe {
        let controller: Id = send(window, sel!("rootViewController"), ());
        if controller == NIL { NIL } else { send(controller, sel!("view"), ()) }
    }
}

/// The UIWindowScene the app is showing in, or nil while it has none (an app with no scene manifest
/// gets its lifecycle straight on the delegate and still needs one to make a window on iOS 27).
/// A window made while the first scene is still connecting is made in that scene, which UIKit marks
/// attached only once the connection has finished.
fn window_scene(app: Id) -> Id {
    let connecting = active_scene();
    // SAFETY: UIKit getters on live objects, on the main thread; an NSSet's `allObjects` is an NSArray.
    unsafe {
        let scenes: Id = send(app, sel!("connectedScenes"), ());
        if scenes == NIL {
            return connecting;
        }
        let list: Id = send(scenes, sel!("allObjects"), ());
        let count: usize = if list == NIL { 0 } else { send(list, sel!("count"), ()) };
        for i in 0..count {
            let scene: Id = send(list, sel!("objectAtIndex:"), (i,));
            let window_scene: bool = send(scene, sel!("isKindOfClass:"), (class!("UIWindowScene").0,));
            let activation: isize = send(scene, sel!("activationState"), ());
            if window_scene && activation != 0 {
                return scene;
            }
        }
        connecting
    }
}

fn main_run_loop() -> Id {
    // SAFETY: a class getter for this thread's run loop, on the main thread.
    unsafe { class!("NSRunLoop").send(sel!("currentRunLoop"), ()) }
}

/// Adds a class method (one sent to the class itself) after the class is registered.
fn add_class_method(cls: Class, name: Sel, imp: *const c_void, types: &std::ffi::CStr) {
    // SAFETY: a registered class's metaclass, and an IMP whose signature `types` gives.
    unsafe {
        let ok = objc::class_addMethod(objc::metaclass(cls.0), name, imp, types.as_ptr());
        assert!(ok, "class_addMethod failed for {types:?}");
    }
}

/// One finger's travel, as the app hears it.
#[derive(Default)]
struct Touch {
    /// The `UITouch` being followed, or 0 while no finger is down.
    id: usize,
    start: Point,
    last: Point,
    /// The finger went past the slop and the pointer press became a scroll.
    scrolling: bool,
    /// The finger came down on a coasting list and stopped it: it pressed nothing, so the lift
    /// activates nothing and a drag scrolls from here.
    stopping: bool,
    /// Where the finger was, and when: sixteen samples, which is over a tenth of a second of a
    /// 120 Hz pen's coalesced touches — the window the release velocity is read over.
    samples: [Sample; 16],
    count: usize,
    next: usize,
    /// The prediction already fed to the scroll, in points past the finger: the next frame sends
    /// only the difference, and the lift takes it all back.
    pred: Point,
    /// A move has arrived since the last refresh, so the prediction it fed is still current.
    moved: bool,
}

/// Where the finger was, and when.
#[derive(Clone, Copy, Default)]
struct Sample {
    pos: Point,
    time: f64,
}

impl Touch {
    fn active(&self) -> bool {
        self.id != 0
    }

    fn begin(&mut self, id: usize, at: Point, time: f64) {
        *self = Touch { id, start: at, last: at, ..Touch::default() };
        self.push(at, time);
    }

    fn push(&mut self, at: Point, time: f64) {
        self.samples[self.next] = Sample { pos: at, time };
        self.next = (self.next + 1) % self.samples.len();
        self.count = (self.count + 1).min(self.samples.len());
    }

    fn clear(&mut self) {
        *self = Touch::default();
    }

    /// How fast the finger was going when it lifted at `at`, in points per second, in the same
    /// direction as the travel it reports: the travel over the last 35 ms, which is what a
    /// `UIPanGestureRecognizer` reads at a lift, and 0 if the finger had already stopped.
    fn velocity(&self, at: f64) -> Point {
        if self.count < 2 {
            return Point::default();
        }
        let newest = |back: usize| self.samples[(self.next + self.samples.len() - 1 - back) % self.samples.len()];
        let latest = newest(0);
        if at - latest.time > HOLD_STILL {
            return Point::default();
        }
        let mut oldest = latest;
        for back in 1..self.count {
            let sample = newest(back);
            if latest.time - sample.time > VELOCITY_WINDOW {
                break;
            }
            oldest = sample;
        }
        if oldest.time == latest.time {
            let before = newest(1);
            if latest.time - before.time <= VELOCITY_FALLBACK {
                oldest = before;
            }
        }
        let dt = latest.time - oldest.time;
        if dt <= 0.0 {
            return Point::default();
        }
        Point { x: ((latest.pos.x - oldest.pos.x) as f64 / dt) as f32, y: ((latest.pos.y - oldest.pos.y) as f64 / dt) as f32 }
    }
}

/// Everything one window keeps between UIKit's calls.
///
/// Every field that changes sits behind a `Cell` or a `RefCell`, and `state` hands out a shared
/// reference: the callbacks below come back into this state while they are still running (a scroll
/// emits an event whose handler lays the view out, and layout emits again; `dismiss_keyboard` blurs
/// the app's focused input, which locks, which requests a frame), and two `&mut ViewState` alive on
/// one stack is aliased-`&mut` UB that release LTO is free to compile into anything. A borrow is
/// taken for a statement and never held across `emit`.
pub(crate) struct ViewState {
    /// The window's handler. An `UnsafeCell`, not a `RefCell`: one only a `DELIVERING` guard lets a
    /// frame take, and never given back after the handler may have closed the window.
    handler: UnsafeCell<Handler>,
    /// The app's index for this window.
    pub index: usize,
    /// The accessibility elements last handed out, for the queries that come while the app is busy.
    elements: RefCell<Option<Strong>>,
    /// The finger being followed.
    touch: RefCell<Touch>,
    /// The insets and keyboard height last reported.
    safe_area: Cell<Insets>,
    keyboard: Cell<f32>,
    /// The modifier keys held on a hardware keyboard.
    mods: Cell<Mods>,
    /// The last tap: where and when, for telling a double tap.
    last_tap: Cell<Option<(Point, f64)>>,
}

impl ViewState {
    /// iOS has no menu bar: every key the view gets is the app's, so `Window::own_keys` and
    /// `Window::own_key` keep nothing here.
    fn new(handler: Handler, index: usize, _opts: &WindowOptions) -> ViewState {
        ViewState {
            handler: UnsafeCell::new(handler),
            index,
            elements: RefCell::new(None),
            touch: RefCell::new(Touch::default()),
            safe_area: Cell::new(Insets::ZERO),
            keyboard: Cell::new(0.0),
            mods: Cell::new(Mods::default()),
            last_tap: Cell::new(None),
        }
    }

    /// How many clicks this tap is: 2 when it follows the last one closely, else 1.
    fn tap_count(&self, at: Point, time: f64) -> u32 {
        let double = self.last_tap.get().is_some_and(|(p, t)| {
            time - t <= DOUBLE_TAP && (at.x - p.x).hypot(at.y - p.y) <= DOUBLE_TAP_SLOP
        });
        self.last_tap.set(if double { None } else { Some((at, time)) });
        if double { 2 } else { 1 }
    }
}

thread_local! {
    static LINKS: RefCell<Vec<(usize, Arc<Ticks>)>> = const { RefCell::new(Vec::new()) };
    /// Each window's view and its display link, for setting the refresh range and the drawables from
    /// the screen the window ends up on, which for a window made during launch is not the one
    /// `open` saw.
    static VIEW_LINKS: RefCell<Vec<(usize, usize)>> = const { RefCell::new(Vec::new()) };
}

/// Sets how fast the window's display link may run and how many drawables its layer keeps, from the
/// screen the window is on. Called when the window opens, and again from `didMoveToWindow` for one
/// that had no screen yet: a window made before its scene connects is a bare window until then.
pub(crate) fn apply_refresh(view: Id) {
    let link = VIEW_LINKS.with_borrow(|v| v.iter().find(|(v, _)| *v == view as usize).map(|&(_, link)| link));
    let Some(link) = link else { return };
    // SAFETY: a live view, its window, screen and layer, on the main thread.
    unsafe {
        let window: Id = send(view, sel!("window"), ());
        if window == NIL {
            return;
        }
        let screen: Id = send(window, sel!("screen"), ());
        let fps: isize = if screen == NIL { 0 } else { send(screen, sel!("maximumFramesPerSecond"), ()) };
        if fps <= 0 {
            return;
        }
        let max = fps as f32;
        let _: () = send(link as Id, sel!("setPreferredFrameRateRange:"), (refresh_range(max),));
        if max > 60.0 {
            let layer: Id = send(view, sel!("layer"), ());
            let count: usize = send(layer, sel!("maximumDrawableCount"), ());
            if count < 3 {
                let _: () = send(layer, sel!("setMaximumDrawableCount:"), (3usize,));
            }
        }
    }
}

/// Gives the window's keys to its view controller when nothing else has them. A `UIViewController`
/// takes hardware key presses without conforming to `UIKeyInput`, so the software keyboard never
/// comes up for it, and `CoffeeView` — which does conform, and so brings the keyboard up whenever it
/// becomes first responder — only takes the keys while a Coffee `input` is being edited.
pub(crate) fn take_keys(view: Id) {
    if embedded() || HEADLESS.get() {
        return;
    }
    // SAFETY: live views on the main thread; the controller may not be in a window yet, in which
    // case `becomeFirstResponder` simply says no and the next key window asks again.
    unsafe {
        if super::native::any_first_responder().is_some() {
            return;
        }
        let controller: Id = send(view, sel!("nextResponder"), ());
        if controller != NIL {
            let _: bool = send(controller, sel!("becomeFirstResponder"), ());
        }
    }
}

/// Puts the keyboard away when a scroll drag takes over from the press under it, as
/// `UIScrollView.keyboardDismissMode = .onDrag` does: the list is what the finger wants, not the
/// field it started on. A hosted field, or `CoffeeView` editing a Coffee `input`, ends its edit, and
/// the app's focus leaves the input so its caret and selection stop showing. Called from a touch
/// handler, which isn't inside the app's context: a drag the inspector plays is inside one, and
/// calls `resign_keyboard` and `Cx::blur_focused_input` itself.
pub(crate) fn dismiss_keyboard(view: Id) {
    resign_keyboard(view);
    if let Some(index) = state(view).map(|s| s.index) {
        crate::task::try_with_cx(|cx| cx.blur_focused_input(index));
    }
}

/// The UIKit half of `dismiss_keyboard`: the window stops editing, and the keys go back to its
/// controller. What the app's focus does is the caller's, which already has the context it needs.
pub(crate) fn resign_keyboard(view: Id) {
    if embedded() {
        return;
    }
    // SAFETY: a live view and its window, on the main thread.
    unsafe {
        let window: Id = send(view, sel!("window"), ());
        if window != NIL {
            let _: bool = send(window, sel!("endEditing:"), (true,));
        }
    }
    take_keys(view);
}

/// Sets every window's link to what its app asked for, or paused while the app is in the background.
fn apply_links() {
    for (link, ticks) in LINKS.with_borrow(|l| l.clone()) {
        let paused = ticks.paused.load(Ordering::Relaxed) || !ACTIVE.get();
        // SAFETY: a live CADisplayLink of an open window, on the main thread.
        unsafe {
            let _: () = send(link as Id, sel!("setPaused:"), (paused,));
        }
    }
}

/// A window's display link's latest tick, from the link to the app.
struct Ticks {
    window: usize,
    /// The vsync it's for, as `f64` bits.
    now: AtomicU64,
    /// The refresh period the tick reported, as `f64` bits.
    period: AtomicU64,
    /// The link is paused, as last set.
    paused: AtomicBool,
    /// Runs once the main run loop turns, after a frame went out with the transaction.
    turn: MainSource,
}

impl Ticks {
    fn new(window: usize) -> Arc<Ticks> {
        extern "C" fn turned(info: *mut c_void) {
            // SAFETY: the window's `Arc<Ticks>` outlives this source, which it invalidates on the
            // main thread, where this runs, before letting go.
            let window = unsafe { &*(info as *const Ticks) }.window;
            crate::task::with_cx(move |cx| cx.turned(window));
        }
        Arc::new_cyclic(|me| {
            let info = me.as_ptr() as *mut c_void;
            Ticks {
                window,
                now: AtomicU64::new(0),
                period: AtomicU64::new(0),
                paused: AtomicBool::new(true),
                turn: MainSource::new(info, turned),
            }
        })
    }
}

/// Only the standalone app creates a UIWindow. A host view is never made key or recoloured.
fn app_window(opts: &WindowOptions) -> Strong {
    // SAFETY: UIKit window creation and setup on the main thread.
    unsafe {
        let app: Id = class!("UIApplication").send(sel!("sharedApplication"), ());
        let screen: Id = class!("UIScreen").send(sel!("mainScreen"), ());
        let bounds: CGRect = send(screen, sel!("bounds"), ());
        let window: Id = {
            let scene = window_scene(app);
            let window: Id = send(class!("UIWindow").0, sel!("alloc"), ());
            if scene != NIL { send(window, sel!("initWithWindowScene:"), (scene,)) } else { send(window, sel!("initWithFrame:"), (bounds,)) }
        };
        if opts.transparent || opts.borderless {
            let clear: Id = class!("UIColor").send(sel!("clearColor"), ());
            let _: () = send(window, sel!("setBackgroundColor:"), (clear,));
            let _: () = send(window, sel!("setOpaque:"), (false,));
        } else {
            let black: Id = class!("UIColor").send(sel!("blackColor"), ());
            let _: () = send(window, sel!("setBackgroundColor:"), (black,));
        }
        Strong::own(window)
    }
}

fn screen_of(owner: Id) -> Id {
    // SAFETY: the host is a UIView, possibly not in a window yet. The app owns its UIWindow.
    unsafe {
        let window = if embedded() { send(owner, sel!("window"), ()) } else { owner };
        if window == NIL { NIL } else { send(window, sel!("screen"), ()) }
    }
}

/// An open window. `destroy` closes and frees it.
pub struct PlatformWindow {
    pub window: Strong,
    pub view: Strong,
    pub layer: Id,
    /// The Metal device, for the upper layer's.
    device: Id,
    pub display_link: Strong,
    ticks: Arc<Ticks>,
}

impl PlatformWindow {
    pub fn open(opts: &WindowOptions, device: Id, index: usize, handler: Handler) -> PlatformWindow {
        let headless;
        let opts = if HEADLESS.get() {
            headless = WindowOptions { hidden: true, activate: false, force_activate: false, show_after_launch: false, ..opts.clone() };
            &headless
        } else {
            opts
        };
        objc::autoreleasepool(|| {
            // SAFETY: UIKit class and instance messages with their documented types, on the main
            // thread, on objects this makes and keeps.
            unsafe {
                let host = HOST.take();
                let owner = if embedded() {
                    let (owner, token) = host.expect("extra Coffee window in a UIKit host\n  help: open one window per ios::embed setup");
                    token.set(Some(index));
                    owner
                } else {
                    app_window(opts)
                };
                let window = owner.id();
                let bounds: CGRect = send(window, sel!("bounds"), ());
                let screen = screen_of(window);
                let scale: f64 = if screen == NIL { 0.0 } else { send(screen, sel!("scale"), ()) };
                let scale = if scale > 0.0 { scale } else { main_screen_scale() };

                let view: Id = send(view_class().0, sel!("alloc"), ());
                let child = Strong::own(send(view, sel!("initWithFrame:"), (bounds,)));
                let view = child.id();
                let state = Box::into_raw(Box::new(ViewState::new(handler, index, opts)));
                objc::ivar_set(view, STATE, state.cast());

                let layer: Id = send(view, sel!("layer"), ());
                let _: () = send(layer, sel!("setDevice:"), (device,));
                let format = if opts.wide_gamut { crate::sys::metal::RGBA16_FLOAT } else { crate::sys::metal::BGRA8_UNORM };
                let _: () = send(layer, sel!("setPixelFormat:"), (format,));
                if opts.wide_gamut {
                    crate::sys::metal::Layer::retain(layer).set_extended_srgb();
                }
                let _: () = send(layer, sel!("setFramebufferOnly:"), (true,));
                let fps: isize = if screen == NIL { 0 } else { send(screen, sel!("maximumFramesPerSecond"), ()) };
                let max = if fps > 0 { fps as f32 } else { 60.0 };
                let _: () = send(layer, sel!("setMaximumDrawableCount:"), (if max > 60.0 { 3usize } else { 2usize },));
                let opaque = !opts.transparent && !opts.borderless;
                let _: () = send(layer, sel!("setOpaque:"), (opaque,));
                let _: () = send(layer, sel!("setContentsScale:"), (scale,));
                let drawable = CGSize { width: bounds.size.width * scale, height: bounds.size.height * scale };
                let _: () = send(layer, sel!("setDrawableSize:"), (drawable,));

                if embedded() {
                    let _: () = send(view, sel!("setIsAccessibilityElement:"), (false,));
                    let _: () = send(view, sel!("setAutoresizingMask:"), (2usize | 16,));
                    let _: () = send(window, sel!("addSubview:"), (view,));
                } else {
                    let controller: Id = send(controller_class().0, sel!("alloc"), ());
                    let controller: Id = send(controller, sel!("init"), ());
                    objc::ivar_set(controller, STATE, view);
                    let _: () = send(window, sel!("setRootViewController:"), (controller,));
                    let _: Id = send(controller, sel!("view"), ());
                    let _: () = send(controller, sel!("release"), ());
                }
                let _: () = send(view, sel!("setMultipleTouchEnabled:"), (true,));
                let _: () = send(view, sel!("setUserInteractionEnabled:"), (true,));
                add_recognizers(view);
                observe(view, window);

                let ticks = Ticks::new(index);
                let target = link_target_class().alloc_init();
                objc::ivar_set(target, STATE, Arc::into_raw(ticks.clone()) as *mut c_void);
                let link: Id = class!("CADisplayLink").send(sel!("displayLinkWithTarget:selector:"), (target, sel!("tick:")));
                let _: () = send(target, sel!("release"), ());
                let _: () = send(link, sel!("setPreferredFrameRateRange:"), (refresh_range(max),));
                let _: () = send(link, sel!("setPaused:"), (true,));
                let _: () = send(link, sel!("addToRunLoop:forMode:"), (main_run_loop(), NSRunLoopCommonModes));

                let key = !embedded() && opts.activate && !opts.borderless && !opts.hidden;
                if !embedded() && opts.show_after_launch && !LAUNCHED.get() {
                    let _: Id = send(window, sel!("retain"), ());
                    SHOW_AFTER_LAUNCH.with(|s| s.borrow_mut().push((window as usize, key)));
                } else if !embedded() && !opts.hidden {
                    if key {
                        make_key(window);
                    } else {
                        let _: () = send(window, sel!("setHidden:"), (false,));
                    }
                }
                OPEN.with_borrow_mut(|o| o.push((window as usize, view as usize)));
                LINKS.with_borrow_mut(|l| l.push((link as usize, ticks.clone())));
                VIEW_LINKS.with_borrow_mut(|v| v.push((view as usize, link as usize)));
                let pw = PlatformWindow {
                    window: owner,
                    view: child,
                    layer,
                    device,
                    display_link: Strong::retain(link),
                    ticks,
                };
                sync_drawable(view);
                apply_refresh(view);
                if key && !HEADLESS.get() {
                    take_keys(view);
                }
                pw
            }
        })
    }

    /// The refresh rate of the screen the window is on: 120 on a ProMotion display, 60 elsewhere.
    pub fn refresh_hz(&self) -> f64 {
        // SAFETY: a live UIWindow and its screen, on the main thread.
        let fps: isize = unsafe {
            let screen = screen_of(self.window.id());
            if screen == NIL { 0 } else { send(screen, sel!("maximumFramesPerSecond"), ()) }
        };
        if fps > 0 { fps as f64 } else { 60.0 }
    }

    /// Current content size in points, and points to pixels.
    pub fn size_and_scale(&self) -> (CGSize, f64) {
        // SAFETY: the window's view, on the main thread.
        let bounds: CGRect = unsafe { send(self.view.id(), sel!("bounds"), ()) };
        (bounds.size, self.scale())
    }

    fn scale(&self) -> f64 {
        let layer: Id = self.layer;
        // SAFETY: the window's own CAMetalLayer, on the main thread.
        let scale: f64 = unsafe { send(layer, sel!("contentsScale"), ()) };
        if scale > 0.0 { scale } else { main_screen_scale() }
    }

    /// Pauses or resumes frame callbacks. Paused windows cost nothing: no wakes, no CPU, which is
    /// what a settled window does on a phone.
    pub fn set_frames_paused(&self, paused: bool) {
        let ticks = &self.ticks;
        if ticks.paused.swap(paused, Ordering::Relaxed) == paused {
            return;
        }
        let paused = paused || !ACTIVE.get();
        // SAFETY: a live CADisplayLink, on the main thread.
        unsafe {
            let _: () = send(self.display_link.id(), sel!("setPaused:"), (paused,));
        }
    }

    /// Sets the mouse cursor: a touch has no pointer to draw, so this is only here for the API both
    /// platforms share.
    pub fn set_cursor(&self, cursor: crate::style::Cursor) {
        super::set_cursor(cursor);
    }

    /// Sets a cursor again that the system has replaced: there is no cursor to replace on iOS.
    pub fn restore_cursor(&self, _cursor: crate::style::Cursor) {}

    /// Replaces the rects the system shows tooltips for. A touch has no hover to show them on, so
    /// this does nothing.
    pub fn set_tool_tips(&self, _rects: &[crate::geom::Rect]) {}

    /// Whether the window draws in a dark appearance right now.
    pub fn is_dark(&self) -> bool {
        // SAFETY: a live view, on the main thread; 2 is UIUserInterfaceStyleDark.
        let style: isize = unsafe {
            let traits: Id = send(self.view.id(), sel!("traitCollection"), ());
            if traits == NIL { 1 } else { send(traits, sel!("userInterfaceStyle"), ()) }
        };
        style == 2
    }

    /// The system's text insertion point colour, in sRGB: the accent colour the user chose. Read once
    /// per appearance and kept until the appearance changes (`forget_system_colors`).
    pub fn insertion_point_color(&self) -> [f32; 3] {
        self.accent_color()
    }

    /// The system's accent colour, in sRGB: the colour the user chose. Read once per appearance and
    /// kept until the appearance changes (`forget_system_colors`).
    pub fn accent_color(&self) -> [f32; 3] {
        let dark = self.is_dark();
        if let Some(c) = SYSTEM_COLORS.with(|c| c.get()[usize::from(dark)]) {
            return c;
        }
        // SAFETY: UIColor getters on live objects, on the main thread; the components are written
        // into locals this owns.
        let mut c = unsafe {
            let (mut r, mut g, mut b, mut a) = (0.0f64, 0.478f64, 1.0f64, 1.0f64);
            let tint: Id = class!("UIColor").send(sel!("tintColor"), ());
            let ok: bool = send(tint, sel!("getRed:green:blue:alpha:"), (&mut r as *mut f64, &mut g as *mut f64, &mut b as *mut f64, &mut a as *mut f64));
            if ok { [r, g, b] } else { [0.0, 0.478, 1.0] }
        };
        c = [c[0].clamp(0.0, 1.0), c[1].clamp(0.0, 1.0), c[2].clamp(0.0, 1.0)];
        let out = [c[0] as f32, c[1] as f32, c[2] as f32];
        SYSTEM_COLORS.with(|s| {
            let mut all = s.get();
            all[usize::from(dark)] = Some(out);
            s.set(all);
        });
        out
    }

    /// Whether the window is on screen: not hidden and not in the background.
    pub fn is_visible(&self) -> bool {
        // SAFETY: a live UIWindow, on the main thread.
        unsafe {
            let hidden: bool = send(self.window.id(), sel!("isHidden"), ());
            !hidden
        }
    }

    /// Whether keystrokes go to this window right now.
    pub fn is_key(&self) -> bool {
        if embedded() {
            return false;
        }
        if HEADLESS.get() {
            return KEYED.with_borrow(|k| k.last().is_some_and(|w| w.0 == self.window.id() as usize));
        }
        // SAFETY: a live UIWindow, on the main thread.
        unsafe { send(self.window.id(), sel!("isKeyWindow"), ()) }
    }

    /// Whether this window is on screen as the child of `parent`: windows are never children of each
    /// other on iOS, so never.
    pub fn is_shown_child_of(&self, _parent: &PlatformWindow) -> bool {
        false
    }

    /// The corner radius the system gives the screen's corners, if it says: the window has none of
    /// its own to report.
    pub fn corner_radius(&self) -> Option<f64> {
        None
    }

    /// Sets the corner radius the window is clipped and shadowed with: an iOS window fills its
    /// screen and has no corners of its own, so this says no.
    pub fn set_corner_radius(&self, _radius: f64) -> bool {
        false
    }

    /// The window server's number for this window: iOS has no window server to number them.
    pub fn number(&self) -> isize {
        0
    }

    /// How long a refresh takes, by this window's display link. 0 before its first tick.
    pub fn refresh_period(&self) -> f64 {
        f64::from_bits(self.ticks.period.load(Ordering::Relaxed))
    }

    /// When the refresh under way at `now` began, on this window's display link's own grid.
    pub fn refresh_began(&self, now: f64, period: f64) -> Option<f64> {
        let last = f64::from_bits(self.ticks.now.load(Ordering::Relaxed));
        (last > 0.0 && period > 0.0).then(|| last + ((now - last) / period).floor() * period)
    }

    /// Calls `Cx::turned` for this window once the main run loop next turns.
    pub fn notify_next_turn(&self) {
        self.ticks.turn.signal();
    }

    /// Gives the layer a third drawable, a whole window of pixels, for frames every refresh or
    /// presented in the transaction.
    pub fn set_three_drawables(&self) {
        self.set_drawables(3);
    }

    /// How many drawables the layers may keep: 2 or 3.
    pub fn set_drawables(&self, count: usize) {
        // SAFETY: the window's own layer, on the main thread.
        unsafe {
            let _: () = send(self.layer, sel!("setMaximumDrawableCount:"), (count,));
        }
        native::set_upper_drawables(self.view.id(), count);
    }

    /// The layer of the transparent view over the hosted views, which `.above_native()` nodes draw
    /// in: made on first use, shown if it was hidden.
    pub fn show_upper(&self) -> Id {
        native::show_upper(self.view.id(), self.device)
    }

    /// Hides that view and frees its drawables: nothing draws in it now.
    pub fn hide_upper(&self) {
        native::hide_upper(self.view.id());
    }

    /// Sets the title: an iOS window has no titlebar to show it in, and the task switcher takes the
    /// app's name, so this does nothing.
    pub fn set_title(&self, _title: &str) {}

    /// Whether it and `other` are in one tab group: iOS has no window tabs.
    pub fn in_tab_group_with(&self, _other: &PlatformWindow) -> bool {
        false
    }

    /// Orders it to the front and makes it key.
    pub fn activate(&self) {
        if embedded() {
            return;
        }
        if HEADLESS.get() {
            let me = (self.window.id() as usize, self.view.id() as usize);
            let before = KEYED.with_borrow_mut(|k| {
                let before = k.last().copied();
                k.retain(|w| w.0 != me.0);
                k.push(me);
                before
            });
            if before.is_some_and(|b| b.0 == me.0) {
                return;
            }
            if let Some(b) = before {
                emit(b.1 as Id, PlatformEvent::Focus(false));
            }
            emit(me.1 as Id, PlatformEvent::Focus(true));
            return;
        }
        // SAFETY: a live UIWindow, on the main thread.
        unsafe {
            let _: () = send(self.window.id(), sel!("makeKeyAndVisible"), ());
        }
    }

    /// Brings the app to the front even from another app. An iOS app cannot bring itself forward, so
    /// this makes the window key and nothing more.
    pub fn activate_forced(&self) {
        self.activate();
    }

    /// Its frame in points, which is the whole screen: an iOS window fills it.
    pub fn frame(&self) -> Rect {
        let (size, _) = self.size_and_scale();
        Rect::new(0.0, 0.0, size.width as f32, size.height as f32)
    }

    /// Moves and sizes it: an iOS window fills its screen, so this does nothing.
    pub fn set_frame(&self, _r: Rect) {}

    /// Moves and sizes it over `seconds`: an iOS window fills its screen, so this does nothing.
    pub fn animate_frame(&self, _r: Rect, _seconds: f32) {}

    /// Makes the system ask the app before it closes the window: an iOS app is closed by a swipe,
    /// which asks nothing, so this does nothing.
    pub fn ask_before_closing(&self) {}

    /// Sets the file the window stands for: an iOS window has no titlebar to show it in.
    pub fn set_document(&self, _path: Option<&str>, _edited: bool) {}

    /// The file the window stands for: none.
    pub fn document(&self) -> (Option<String>, bool) {
        (None, false)
    }

    /// Its tab group: iOS has none.
    pub fn tab_group(&self) -> String {
        "[]".to_string()
    }

    /// Enters or leaves full screen: an iOS window always fills its screen.
    pub fn toggle_full_screen(&self) {}

    /// Whether the window is in full screen, which it always is.
    pub fn is_full_screen(&self) -> bool {
        true
    }

    /// Closes the window the way its red button does: there is no button, so this asks the app to
    /// close it, which is what `cx.close_window` does.
    pub fn perform_close(&self) {}

    /// Closes the window and frees it. `closing` means UIKit is already closing it.
    pub fn destroy(self, _closing: bool) {
        let me = self.window.id() as usize;
        let next = KEYED.with_borrow_mut(|k| {
            let was_key = k.last().is_some_and(|w| w.0 == me);
            k.retain(|w| w.0 != me);
            was_key.then(|| k.last().copied()).flatten()
        });
        if let Some(next) = next {
            emit(next.1 as Id, PlatformEvent::Focus(true));
        }
        OPEN.with_borrow_mut(|o| o.retain(|w| w.1 != self.view.id() as usize));
        if embedded() {
            MOUNTS.with_borrow_mut(|m| {
                if m.get(&self.window.id()).is_some_and(|token| token.get() == Some(self.ticks.window)) {
                    m.remove(&self.window.id());
                }
            });
        }
        let link = self.display_link.id() as usize;
        LINKS.with_borrow_mut(|l| l.retain(|(l, _)| *l != link));
        let view = self.view.id() as usize;
        VIEW_LINKS.with_borrow_mut(|v| v.retain(|(v, _)| *v != view));
        SHOW_AFTER_LAUNCH.with(|s| {
            let mut waiting = s.borrow_mut();
            if waiting.iter().any(|&(w, _)| w == me) {
                waiting.retain(|&(w, _)| w != me);
                // SAFETY: the retain it was queued with, on the main thread.
                unsafe {
                    let _: () = send(self.window.id(), sel!("release"), ());
                }
            }
        });
        // SAFETY: this window's own layers and notifications, on the main thread.
        unsafe {
            let _: () = send(self.display_link.id(), sel!("invalidate"), ());
            self.ticks.turn.invalidate();
            let center: Id = class!("NSNotificationCenter").send(sel!("defaultCenter"), ());
            let _: () = send(center, sel!("removeObserver:"), (self.view.id(),));
            if embedded() {
                native::forget_upper(self.view.id());
                let _: () = send(self.view.id(), sel!("removeFromSuperview"), ());
            } else {
                let _: () = send(self.window.id(), sel!("setHidden:"), (true,));
                let _: () = send(self.window.id(), sel!("setRootViewController:"), (NIL,));
            }
        }
        crate::sys::dispatch_main_after(0.0, move || {
            objc::autoreleasepool(|| drop(self));
        });
    }
}

/// The view controller a menu or sheet presents from in the window with `index`: its root, or
/// whatever that is presenting already, so a menu lands over what is on screen.
///
/// NIL if no window has that index, or if a transition is in flight: a controller that is being
/// presented or dismissed has no stable place to hang a sheet from, and one already presenting as
/// its parent is still taking down throws `NSInvalidArgumentException` — an abort wherever UIKit
/// cannot recover, which on iPad is a pop-up asked to present from a page sheet mid-dismissal.
/// Returning NIL says "not this turn": the caller leaves the presentation for the next, when the
/// chain has settled.
pub(crate) fn presenter(index: usize) -> Id {
    if embedded() {
        return NIL;
    }
    let window = OPEN.with_borrow(|open| {
        open.iter().find(|&&(_, view)| state(view as Id).is_some_and(|s| s.index == index)).map(|&(w, _)| w as Id)
    });
    let Some(window) = window else { return NIL };
    // SAFETY: live UIKit objects, on the main thread.
    unsafe {
        let root: Id = send(window, sel!("rootViewController"), ());
        if root == NIL {
            return NIL;
        }
        let mut top = root;
        loop {
            if send::<_, bool>(top, sel!("isBeingPresented"), ()) || send::<_, bool>(top, sel!("isBeingDismissed"), ()) {
                return NIL;
            }
            let next: Id = send(top, sel!("presentedViewController"), ());
            if next == NIL {
                break;
            }
            top = next;
        }
        if top != root && send::<_, bool>(top, sel!("isKindOfClass:"), (class!("UIAlertController").0,)) {
            return NIL;
        }
        top
    }
}

/// Matches the Metal layer's drawable to the view's size and scale, inside a transaction that turns
/// implicit animations off: a raw `CAMetalLayer` has no view to veto them, so a rotation would
/// otherwise animate the layer's size and offset against an instantly resized drawable, making a new
/// IOSurface every animation frame.
fn sync_drawable(view: Id) -> (CGSize, f64) {
    // SAFETY: Core Animation's class methods, and the view's own layer, on the main thread.
    let (size, scale) = unsafe {
        let _: () = class!("CATransaction").send(sel!("begin"), ());
        let _: () = class!("CATransaction").send(sel!("setDisableActions:"), (true,));
        let bounds: CGRect = send(view, sel!("bounds"), ());
        let layer: Id = send(view, sel!("layer"), ());
        let mut scale: f64 = send(layer, sel!("contentsScale"), ());
        if scale <= 0.0 {
            let window: Id = send(view, sel!("window"), ());
            let screen: Id = if window == NIL { NIL } else { send(window, sel!("screen"), ()) };
            scale = if screen == NIL { main_screen_scale() } else { send(screen, sel!("scale"), ()) };
            let _: () = send(layer, sel!("setContentsScale:"), (scale,));
        }
        let drawable = CGSize { width: bounds.size.width * scale, height: bounds.size.height * scale };
        let _: () = send(layer, sel!("setDrawableSize:"), (drawable,));
        native::sync_upper(view);
        let _: () = class!("CATransaction").send(sel!("commit"), ());
        (bounds.size, scale)
    };
    (size, scale)
}

fn emit_resize(view: Id) {
    let (size, scale) = sync_drawable(view);
    let window: Id = unsafe { send(view, sel!("window"), ()) };
    if window != NIL {
        emit(view, PlatformEvent::Resize { size, scale });
    }
}

/// Reports the safe area and the keyboard's height when either changed.
fn emit_insets(view: Id) {
    let Some(state) = state(view) else { return };
    // SAFETY: the view's own layout attributes, on the main thread.
    let area: UIEdgeInsets = unsafe { send(view, sel!("safeAreaInsets"), ()) };
    let safe = Insets { top: area.top as f32, right: area.right as f32, bottom: area.bottom as f32, left: area.left as f32 };
    if safe == state.safe_area.get() {
        return;
    }
    state.safe_area.set(safe);
    let keyboard = state.keyboard.get();
    emit(view, PlatformEvent::Insets { safe_area: safe, keyboard });
}

/// The height of the keyboard's frame that `note` carries, when it covers the window's bottom edge:
/// a floating keyboard (an iPad's, or one beside a hardware keyboard) hides nothing.
fn keyboard_height(view: Id, note: Id) -> f32 {
    // SAFETY: the notification's userInfo and the NSValue in it, on the main thread; a missing frame
    // reads as a zero rect, which hides nothing.
    let (frame, bounds): (CGRect, CGRect) = unsafe {
        let info: Id = send(note, sel!("userInfo"), ());
        let value: Id = if info == NIL { NIL } else { send(info, sel!("objectForKey:"), (UIKeyboardFrameEndUserInfoKey,)) };
        let screen_rect: CGRect = if value == NIL { CGRect::default() } else { send(value, sel!("CGRectValue"), ()) };
        let in_view: CGRect = send(view, sel!("convertRect:fromView:"), (screen_rect, NIL));
        (in_view, send(view, sel!("bounds"), ()))
    };
    let reaches_bottom = frame.origin.y + frame.size.height >= bounds.size.height - 1.0;
    if !reaches_bottom || frame.origin.y >= bounds.size.height {
        return 0.0;
    }
    (bounds.size.height - frame.origin.y).max(0.0) as f32
}

fn observe(view: Id, window: Id) {
    // SAFETY: a live view and window, and NSNotificationCenter's own messages, on the main thread.
    unsafe {
        let center: Id = class!("NSNotificationCenter").send(sel!("defaultCenter"), ());
        for (name, action) in [
            (UIKeyboardWillChangeFrameNotification, sel!("coffeeKeyboardChanged:")),
            (UIKeyboardWillHideNotification, sel!("coffeeKeyboardHidden:")),
        ] {
            let _: () = send(center, sel!("addObserver:selector:name:object:"), (view, action, name, NIL));
        }
        if !embedded() {
            for (name, action) in [
                (UIWindowDidBecomeKeyNotification, sel!("coffeeWindowBecameKey:")),
                (UIWindowDidResignKeyNotification, sel!("coffeeWindowResignedKey:")),
            ] {
                let _: () = send(center, sel!("addObserver:selector:name:object:"), (view, action, name, window));
            }
        }
        let _: () = send(
            center,
            sel!("addObserver:selector:name:object:"),
            (view, sel!("coffeeContentSizeChanged:"), UIContentSizeCategoryDidChangeNotification, NIL),
        );
        let _: () = send(
            center,
            sel!("addObserver:selector:name:object:"),
            (view, sel!("coffeeMemoryWarning:"), UIApplicationDidReceiveMemoryWarningNotification, NIL),
        );
    }
}

/// The recognisers a window has: a pinch for `on_pinch`, a long press for the right button and the
/// context menu, a hover for a trackpad, and a pan that hands a drag begun on a hosted view to the
/// list under it.
fn add_recognizers(view: Id) {
    // SAFETY: a live view and a target object made here, on the main thread. The recognisers are
    // kept by the view.
    unsafe {
        let target: Id = gesture_target_class().alloc_init();
        objc::ivar_set(target, STATE, view);
        let pinch: Id = send(class!("UIPinchGestureRecognizer").0, sel!("alloc"), ());
        let pinch: Id = send(pinch, sel!("initWithTarget:action:"), (target, sel!("pinch:")));
        let _: () = send(pinch, sel!("setCancelsTouchesInView:"), (true,));
        let _: () = send(view, sel!("addGestureRecognizer:"), (pinch,));
        let _: () = send(pinch, sel!("release"), ());
        let hover: Id = send(class!("UIHoverGestureRecognizer").0, sel!("alloc"), ());
        let hover: Id = send(hover, sel!("initWithTarget:action:"), (target, sel!("hover:")));
        let _: () = send(hover, sel!("setCancelsTouchesInView:"), (false,));
        let _: () = send(view, sel!("addGestureRecognizer:"), (hover,));
        let _: () = send(hover, sel!("release"), ());
        let pan: Id = send(class!("UIPanGestureRecognizer").0, sel!("alloc"), ());
        let pan: Id = send(pan, sel!("initWithTarget:action:"), (target, sel!("pan:")));
        let _: () = send(pan, sel!("setMaximumNumberOfTouches:"), (1usize,));
        let _: () = send(pan, sel!("setDelaysTouchesBegan:"), (false,));
        let _: () = send(pan, sel!("setCancelsTouchesInView:"), (true,));
        let _: () = send(pan, sel!("setDelegate:"), (target,));
        let _: () = send(view, sel!("addGestureRecognizer:"), (pan,));
        let _: () = send(pan, sel!("release"), ());
        let menu: Id = send(class!("UIContextMenuInteraction").0, sel!("alloc"), ());
        let menu: Id = send(menu, sel!("initWithDelegate:"), (target,));
        let _: () = send(view, sel!("addInteraction:"), (menu,));
        let _: () = send(menu, sel!("release"), ());
        let edge: Id = send(class!("UIScreenEdgePanGestureRecognizer").0, sel!("alloc"), ());
        let edge: Id = send(edge, sel!("initWithTarget:action:"), (target, sel!("edgeBack:")));
        let _: () = send(edge, sel!("setEdges:"), (2usize,));
        let _: () = send(edge, sel!("setCancelsTouchesInView:"), (true,));
        let _: () = send(edge, sel!("setDelegate:"), (target,));
        let _: () = send(view, sel!("addGestureRecognizer:"), (edge,));
        let _: () = send(edge, sel!("release"), ());
        objc::set_associated(view, &GESTURES_KEY, target);
        let _: () = send(target, sel!("release"), ());
    }
}

static GESTURES_KEY: u8 = 0;

/// The target of the window's gesture recognisers: the CoffeeView's state is where they report.
fn gesture_target_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let cls = *CLASS.get_or_init(|| {
        extern "C" fn pinch(this: Id, _: Sel, recognizer: Id) {
            let view = objc::ivar_get(this, STATE) as Id;
            // SAFETY: a live UIPinchGestureRecognizer, on the main thread.
            unsafe {
                let state: isize = send(recognizer, sel!("state"), ());
                let phase = match state {
                    1 => Phase::Began,
                    2 => Phase::Changed,
                    3 => Phase::Ended,
                    4 => Phase::Cancelled,
                    _ => return,
                };
                let scale: f64 = send(recognizer, sel!("scale"), ());
                let _: () = send(recognizer, sel!("setScale:"), (1.0f64,));
                let at: CGPoint = send(recognizer, sel!("locationInView:"), (view,));
                emit(view, PlatformEvent::Magnify { pos: Point { x: at.x as f32, y: at.y as f32 }, delta: (scale - 1.0) as f32, phase });
            }
        }
        /// A swipe in from the left edge that went far enough, or fast enough, is Back: the key
        /// chord `cmd-[` goes down and up, so nothing new has to be handled to answer it.
        extern "C" fn edge_back(this: Id, _: Sel, recognizer: Id) {
            let view = objc::ivar_get(this, STATE) as Id;
            if view == NIL {
                return;
            }
            // SAFETY: a live UIScreenEdgePanGestureRecognizer, on the main thread.
            unsafe {
                if send::<_, isize>(recognizer, sel!("state"), ()) != 3 {
                    return;
                }
                let travel: CGPoint = send(recognizer, sel!("translationInView:"), (view,));
                let speed: CGPoint = send(recognizer, sel!("velocityInView:"), (view,));
                if travel.x < EDGE_BACK_TRAVEL && speed.x < EDGE_BACK_VELOCITY {
                    return;
                }
                let mods = Mods { cmd: true, ..Mods::default() };
                for down in [true, false] {
                    emit(view, PlatformEvent::Key { down, key: "[".to_string(), text: String::new(), mods, repeat: false });
                }
            }
        }
        extern "C" fn hover(this: Id, _: Sel, recognizer: Id) {
            let view = objc::ivar_get(this, STATE) as Id;
            // SAFETY: a live UIHoverGestureRecognizer, on the main thread.
            unsafe {
                let gesture: isize = send(recognizer, sel!("state"), ());
                let at: CGPoint = send(recognizer, sel!("locationInView:"), (view,));
                let pos = Point { x: at.x as f32, y: at.y as f32 };
                let mods = state(view).map_or_else(Mods::default, |s| s.mods.get());
                match gesture {
                    1 | 2 => emit(view, PlatformEvent::MouseMove { pos, mods, dragging: false }),
                    3 | 4 => emit(view, PlatformEvent::MouseExit),
                    _ => {}
                }
            }
        }
        extern "C" fn pan(this: Id, _: Sel, recognizer: Id) {
            let view = objc::ivar_get(this, STATE) as Id;
            if view == NIL {
                return;
            }
            // SAFETY: a live UIPanGestureRecognizer, on the main thread.
            unsafe {
                let gesture: isize = send(recognizer, sel!("state"), ());
                let mods = state(view).map_or_else(Mods::default, |s| s.mods.get());
                let at: CGPoint = send(recognizer, sel!("locationInView:"), (view,));
                let pos = Point { x: at.x as f32, y: at.y as f32 };
                let time = crate::sys::media_time();
                match gesture {
                    1 => {
                        dismiss_keyboard(view);
                        emit(view, PlatformEvent::Scroll { pos, delta: Point::default(), precise: true, phase: Phase::Began, momentum: Phase::None, mods, time, velocity: None })
                    }
                    2 => {
                        let t: CGPoint = send(recognizer, sel!("translationInView:"), (view,));
                        let _: () = send(recognizer, sel!("setTranslation:inView:"), (CGPoint { x: 0.0, y: 0.0 }, view));
                        let delta = Point { x: t.x as f32, y: t.y as f32 };
                        if delta != Point::default() {
                            emit(view, PlatformEvent::Scroll { pos, delta, precise: true, phase: Phase::Changed, momentum: Phase::None, mods, time, velocity: None });
                        }
                    }
                    3 | 4 => {
                        let phase = if gesture == 3 { Phase::Ended } else { Phase::Cancelled };
                        let v: CGPoint = send(recognizer, sel!("velocityInView:"), (view,));
                        let flung = gesture == 3 && v.x.hypot(v.y) >= FLING_VELOCITY;
                        let velocity = if flung { Point { x: v.x as f32, y: v.y as f32 } } else { Point::default() };
                        emit(view, PlatformEvent::Scroll { pos, delta: Point::default(), precise: true, phase, momentum: Phase::None, mods, time, velocity: Some(velocity) });
                        if flung {
                            emit(view, PlatformEvent::Scroll { pos, delta: Point::default(), precise: true, phase: Phase::None, momentum: Phase::Began, mods, time, velocity: None });
                        }
                    }
                    _ => {}
                }
            }
        }
        /// Whether the pan may take this touch. A touch that began on the CoffeeView itself is the
        /// view's own: its `touchesBegan`/`touchesMoved` drive the scroll, and a pan that took those
        /// too would scroll twice. A drag on a hosted view is the pan's, unless the view keeps it: a
        /// focused text field keeps its caret and selection; a `UISlider`, a `UISegmentedControl` and
        /// a `UISwitch` keep a sideways drag, as `UIScrollView` yields to its controls; and a bar — a
        /// `UITabBar`, a `UIToolbar`, a date picker or a colour well — keeps every drag it is given,
        /// because taking one cancels the Liquid Glass lens's own scrub mid-gesture and scrolls the
        /// list behind the bar instead.
        extern "C" fn pan_should_begin(this: Id, _: Sel, recognizer: Id) -> bool {
            let view = objc::ivar_get(this, STATE) as Id;
            if view == NIL {
                return false;
            }
            // SAFETY: live UIKit objects, on the main thread.
            unsafe {
                if send::<_, bool>(recognizer, sel!("isKindOfClass:"), (class!("UIScreenEdgePanGestureRecognizer").0,)) {
                    let v: CGPoint = send(recognizer, sel!("velocityInView:"), (view,));
                    return v.x > 0.0 && v.x.abs() > v.y.abs();
                }
                let at: CGPoint = send(recognizer, sel!("locationInView:"), (view,));
                let hit: Id = send(view, sel!("hitTest:withEvent:"), (at, NIL));
                if hit == NIL || hit == view {
                    return false;
                }
                let (mut slider, mut editing, mut bars, mut side) = (false, false, false, false);
                let mut v = hit;
                while v != NIL && v != view {
                    let is = |class: Class| -> bool { send::<_, bool>(v, sel!("isKindOfClass:"), (class.0,)) };
                    slider |= is(class!("UISlider"));
                    bars |= is(class!("UITabBar")) || is(class!("UIToolbar")) || is(class!("UIDatePicker")) || is(class!("UIColorWell"));
                    side |= is(class!("UISegmentedControl")) || is(class!("UISwitch"));
                    if is(class!("UITextField")) || is(class!("UITextView")) {
                        editing |= send::<_, bool>(v, sel!("isFirstResponder"), ());
                    }
                    v = send(v, sel!("superview"), ());
                }
                if editing || bars {
                    return false;
                }
                let t: CGPoint = send(recognizer, sel!("translationInView:"), (view,));
                if (slider || side) && t.x.abs() >= t.y.abs() {
                    return false;
                }
                t.x.abs() > TOUCH_SLOP as f64 || t.y.abs() > TOUCH_SLOP as f64
            }
        }
        /// The menu `configuration_for` built for the press being handled, handed back to UIKit's
        /// action provider: the open menu keeps it (`menu::uikit::shown_menu`), so there is no second
        /// owner here to go stale when the menu closes.
        unsafe extern "C" fn provide_menu(_block: *const crate::sys::block::ReturningBlock, _argument: Id) -> Id {
            crate::menu::uikit::shown_menu()
        }
        static PROVIDER: crate::sys::block::ReturningBlock = crate::sys::block::ReturningBlock::new(provide_menu);
        /// The long press's own menu: the app's right click runs first, so `.on_right_click` and
        /// `cx.context_menu(..)` are what a long press reaches, and the rows it opens are the menu
        /// UIKit then shows. Nil when the app opened none, which leaves UIKit nothing to show and the
        /// finger its touch: a press that opened no menu goes on to be the drag or the tap it was.
        extern "C" fn configuration_for(this: Id, _: Sel, _interaction: Id, p: CGPoint) -> Id {
            let view = objc::ivar_get(this, STATE) as Id;
            if view == NIL {
                return NIL;
            }
            let pos = Point { x: p.x as f32, y: p.y as f32 };
            if super::textinput::present_edit_menu(view, pos) {
                return NIL;
            }
            let mods = state(view).map_or_else(Mods::default, |s| s.mods.get());
            emit(view, PlatformEvent::MouseDown { pos, button: MouseButton::Right, clicks: 1, mods });
            emit(view, PlatformEvent::MouseUp { pos, button: MouseButton::Right, mods });
            let menu = crate::menu::uikit::build_context_menu_now(view);
            if menu == NIL {
                return NIL;
            }
            // SAFETY: UIKit class methods with the documented types, on the main thread; the
            // configuration keeps the menu the provider hands it.
            unsafe {
                send(
                    class!("UIContextMenuConfiguration").0,
                    sel!("configurationWithIdentifier:previewProvider:actionProvider:"),
                    (NIL, NIL, PROVIDER.as_ptr()),
                )
            }
        }
        /// The menu closed: a row of ours already closed it, and a dismissal is the app's to hear.
        extern "C" fn menu_ended(_this: Id, _: Sel, _interaction: Id, _configuration: Id, _animator: Id) {
            crate::menu::uikit::dismissed();
        }
        ClassBuilder::new(c"CoffeeGestures", class!("NSObject"))
            .protocol(c"UIGestureRecognizerDelegate")
            .protocol(c"UIContextMenuInteractionDelegate")
            .ivar_ptr(STATE)
            .method(sel!("pinch:"), pinch as *const c_void, c"v@:@")
            .method(sel!("hover:"), hover as *const c_void, c"v@:@")
            .method(sel!("edgeBack:"), edge_back as *const c_void, c"v@:@")
            .method(sel!("pan:"), pan as *const c_void, c"v@:@")
            .method(sel!("gestureRecognizerShouldBegin:"), pan_should_begin as *const c_void, c"B@:@")
            .method(sel!("contextMenuInteraction:configurationForMenuAtLocation:"), configuration_for as *const c_void, c"@@:@{CGPoint=dd}")
            .method(sel!("contextMenuInteraction:willEndForConfiguration:animator:"), menu_ended as *const c_void, c"v@:@@@")
            .register()
            .0 as usize
    });
    Class(cls as Id)
}

/// What a display link calls, on the main thread. It owns one reference to its window's `Ticks`.
fn link_target_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let cls = *CLASS.get_or_init(|| {
        extern "C" fn tick(this: Id, _: Sel, link: Id) {
            // SAFETY: set before the link exists, and released only in dealloc, after the link has
            // let go of this object.
            let ticks = unsafe { &*(objc::ivar_get(this, STATE) as *const Ticks) };
            // SAFETY: a live CADisplayLink calling its target.
            let (now, target, duration): (f64, f64, f64) = unsafe {
                (send(link, sel!("timestamp"), ()), send(link, sel!("targetTimestamp"), ()), send(link, sel!("duration"), ()))
            };
            let period = if target > now { target - now } else { duration };
            let waiting = PENDING_TOUCH.with(|p| p.replace(0.0));
            if waiting > 0.0 && target > waiting {
                LATENCY.with_borrow_mut(|samples| {
                    if samples.len() >= LATENCY_KEEP {
                        samples.remove(0);
                    }
                    samples.push((waiting, target));
                });
            }
            if period > 0.0 {
                ticks.period.store(period.to_bits(), Ordering::Relaxed);
            }
            let present_at = if target > now { target } else { now };
            ticks.now.store(present_at.to_bits(), Ordering::Relaxed);
            let window = ticks.window;
            settle_prediction(view_of_window(window));
            crate::task::with_cx(move |cx| cx.ticked(window, present_at));
        }
        extern "C" fn dealloc(this: Id, _: Sel) {
            // SAFETY: from Arc::into_raw when the link was made, and given back once.
            drop(unsafe { Arc::from_raw(objc::ivar_get(this, STATE) as *const Ticks) });
            unsafe { send_super::<_, ()>(this, class!("NSObject"), sel!("dealloc"), ()) };
        }
        ClassBuilder::new(c"CoffeeLinkTarget", class!("NSObject"))
            .ivar_ptr(STATE)
            .method(sel!("tick:"), tick as *const c_void, c"v@:@")
            .method(sel!("dealloc"), dealloc as *const c_void, c"v@:")
            .register()
            .0 as usize
    });
    Class(cls as Id)
}

/// The window's view controller: layout, safe areas and the appearance report to the app from here,
/// and the hardware keyboard when no text is being edited. A `UIViewController` takes key presses
/// without conforming to `UIKeyInput` or `UITextInput`, so it never brings the software keyboard up;
/// `CoffeeView` does conform, and takes the keyboard only while a Coffee `input` is edited
/// (`can_become_first_responder`).
fn controller_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let cls = *CLASS.get_or_init(|| {
        fn view_of(this: Id) -> Id {
            // SAFETY: set in `PlatformWindow::open` before the controller is in a window.
            objc::ivar_get(this, STATE) as Id
        }
        extern "C" fn load_view(this: Id, _: Sel) {
            let view = view_of(this);
            if view == NIL {
                return;
            }
            // SAFETY: the CoffeeView the controller was made with, on the main thread.
            unsafe {
                let _: () = send(this, sel!("setView:"), (view,));
            }
        }
        extern "C" fn did_layout(this: Id, _: Sel) {
            unsafe {
                send_super::<_, ()>(this, class!("UIViewController"), sel!("viewDidLayoutSubviews"), ());
            }
            let view = view_of(this);
            emit_resize(view);
            emit_insets(view);
        }
        extern "C" fn did_appear(this: Id, _: Sel, _animated: bool) {
            unsafe {
                send_super::<_, ()>(this, class!("UIViewController"), sel!("viewDidAppear:"), (true,));
            }
            let view = view_of(this);
            if view != NIL {
                take_keys(view);
            }
        }
        extern "C" fn safe_area_changed(this: Id, _: Sel) {
            unsafe {
                send_super::<_, ()>(this, class!("UIViewController"), sel!("viewSafeAreaInsetsDidChange"), ());
            }
            let view = view_of(this);
            emit_insets(view);
        }
        extern "C" fn orientation(_: Id, _: Sel) -> usize {
            30
        }
        extern "C" fn can_become(_: Id, _: Sel) -> bool {
            true
        }
        extern "C" fn presses_began(this: Id, _: Sel, presses: Id, _event: Id) {
            let view = view_of(this);
            if view != NIL {
                handle_presses(view, presses, true, false);
            }
        }
        extern "C" fn presses_ended(this: Id, _: Sel, presses: Id, _event: Id) {
            let view = view_of(this);
            if view != NIL {
                handle_presses(view, presses, false, false);
            }
        }
        extern "C" fn presses_cancelled(this: Id, _: Sel, presses: Id, _event: Id) {
            let view = view_of(this);
            if view != NIL {
                handle_presses(view, presses, false, true);
            }
        }
        ClassBuilder::new(c"CoffeeViewController", class!("UIViewController"))
            .ivar_ptr(STATE)
            .method(sel!("loadView"), load_view as *const c_void, c"v@:")
            .method(sel!("viewDidLayoutSubviews"), did_layout as *const c_void, c"v@:")
            .method(sel!("viewDidAppear:"), did_appear as *const c_void, c"v@:B")
            .method(sel!("viewSafeAreaInsetsDidChange"), safe_area_changed as *const c_void, c"v@:")
            .method(sel!("supportedInterfaceOrientations"), orientation as *const c_void, c"Q@:")
            .method(sel!("canBecomeFirstResponder"), can_become as *const c_void, c"B@:")
            .method(sel!("pressesBegan:withEvent:"), presses_began as *const c_void, c"v@:@@")
            .method(sel!("pressesEnded:withEvent:"), presses_ended as *const c_void, c"v@:@@")
            .method(sel!("pressesCancelled:withEvent:"), presses_cancelled as *const c_void, c"v@:@@")
            .register()
            .0 as usize
    });
    Class(cls as Id)
}

pub fn view_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    static CHILD: OnceLock<usize> = OnceLock::new();
    let (slot, name) = if embedded() { (&CHILD, c"CoffeeEmbeddedView") } else { (&CLASS, c"CoffeeView") };
    let cls = *slot.get_or_init(|| {
        extern "C" fn layer_class(_: Id, _: Sel) -> Id {
            class!("CAMetalLayer").0
        }
        /// First responder only while a Coffee `input` is being edited. A view that conforms to
        /// `UITextInput` and becomes first responder makes UIKit bring the software keyboard up, so a
        /// view that took the keys permanently would pop the keyboard up at launch, on every touch,
        /// and on every scroll. Keys with no text focused are the window controller's (`take_keys`).
        extern "C" fn can_become_first_responder(this: Id, _: Sel) -> bool {
            super::textinput::is_editing(this)
        }
        /// The window is on a screen now, possibly a different one from the screen `open` saw: a
        /// window made before its scene connects is a bare window until then. Its link and layer
        /// follow the screen's refresh rate.
        extern "C" fn did_move_to_window(this: Id, _: Sel) {
            // SAFETY: didMoveToWindow has no arguments; apply_refresh reads the actual window.
            unsafe {
                send_super::<_, ()>(this, class!("UIView"), sel!("didMoveToWindow"), ());
            }
            apply_refresh(this);
        }
        extern "C" fn layout_subviews(this: Id, _: Sel) {
            unsafe {
                send_super::<_, ()>(this, class!("UIView"), sel!("layoutSubviews"), ());
            }
            emit_resize(this);
            emit_insets(this);
        }
        extern "C" fn safe_area_changed(this: Id, _: Sel) {
            unsafe {
                send_super::<_, ()>(this, class!("UIView"), sel!("safeAreaInsetsDidChange"), ());
            }
            emit_insets(this);
        }
        extern "C" fn traits_changed(this: Id, _: Sel, previous: Id) {
            unsafe {
                send_super::<_, ()>(this, class!("UIView"), sel!("traitCollectionDidChange:"), (previous,));
            }
            let (now, was): (isize, isize) = unsafe {
                let now: Id = send(this, sel!("traitCollection"), ());
                let was: Id = if previous == NIL { NIL } else { previous };
                (
                    if now == NIL { 0 } else { send(now, sel!("userInterfaceStyle"), ()) },
                    if was == NIL { 0 } else { send(was, sel!("userInterfaceStyle"), ()) },
                )
            };
            if now != was {
                forget_system_colors();
                emit(this, PlatformEvent::Appearance);
            }
        }
        extern "C" fn became_key(this: Id, _: Sel, _note: Id) {
            emit(this, PlatformEvent::Focus(true));
            emit_insets(this);
            take_keys(this);
        }
        extern "C" fn resigned_key(this: Id, _: Sel, _note: Id) {
            emit(this, PlatformEvent::Focus(false));
        }
        extern "C" fn keyboard_changed(this: Id, _: Sel, note: Id) {
            let height = keyboard_height(this, note);
            let Some(state) = state(this) else { return };
            if state.keyboard.get() == height {
                return;
            }
            state.keyboard.set(height);
            let safe_area = state.safe_area.get();
            emit(this, PlatformEvent::Insets { safe_area, keyboard: height });
        }
        extern "C" fn content_size_did_change(_this: Id, _: Sel, _note: Id) {
            super::ios::content_size_changed();
        }
        extern "C" fn memory_warning(_this: Id, _: Sel, _note: Id) {
            super::ios::memory_warning();
        }
        extern "C" fn keyboard_hidden(this: Id, _: Sel, _note: Id) {
            let Some(state) = state(this) else { return };
            if state.keyboard.get() == 0.0 {
                return;
            }
            state.keyboard.set(0.0);
            let safe_area = state.safe_area.get();
            emit(this, PlatformEvent::Insets { safe_area, keyboard: 0.0 });
        }
        extern "C" fn a11y_elements(this: Id, _: Sel) -> Id {
            let Some(index) = state(this).map(|s| s.index) else { return NIL };
            crate::task::try_with_cx(|cx| crate::a11y::children(cx, index, this)).unwrap_or_else(|| {
                state(this).and_then(|s| s.elements.borrow().as_ref().map(Strong::id)).unwrap_or(NIL)
            })
        }
        extern "C" fn a11y_hit_test(this: Id, _: Sel, p: CGPoint) -> Id {
            match native::accessibility_hit(this, p) {
                NIL => {
                    let Some(index) = state(this).map(|s| s.index) else { return this };
                    let elements = crate::task::try_with_cx(|cx| crate::a11y::children(cx, index, this))
                        .or_else(|| state(this).and_then(|s| s.elements.borrow().as_ref().map(Strong::id)))
                        .unwrap_or(NIL);
                    // SAFETY: the NSArray just made, and its elements, on the main thread.
                    match unsafe { crate::a11y::hit_in(elements, p) } {
                        NIL => unsafe { send_super(this, class!("UIView"), sel!("accessibilityHitTest:"), (p,)) },
                        hit => hit,
                    }
                }
                hit => hit,
            }
        }
        /// A touch landing anywhere on the window stops a coasting list before the touch is routed to
        /// whichever view takes it. `UIScrollView` stops at touch-down even when the finger lands on
        /// a switch it hosts; without this the list keeps sliding under a thumb holding it, and only
        /// stops once the pan has crossed its own slop. Only a real touch asks: Coffee's own
        /// `hitTest:withEvent:` calls (a pan finding what it started on) pass no event.
        extern "C" fn hit_test(this: Id, _: Sel, p: CGPoint, event: Id) -> Id {
            if event != NIL {
                // SAFETY: a live UIEvent UIKit is hit-testing for, on the main thread.
                let touches: Id = unsafe { send(event, sel!("allTouches"), ()) };
                let count: usize = if touches == NIL { 0 } else { unsafe { send(touches, sel!("count"), ()) } };
                if count > 0
                    && let Some(index) = state(this).map(|s| s.index)
                {
                    let pos = Point { x: p.x as f32, y: p.y as f32 };
                    let stopped = crate::task::try_with_cx(|cx| cx.stop_momentum(index, pos)).unwrap_or(false);
                    STOPPED.set(stopped);
                }
            }
            // SAFETY: UIView's own hit test, which recurses into the subviews this view hosts.
            unsafe { send_super(this, class!("UIView"), sel!("hitTest:withEvent:"), (p, event)) }
        }
        extern "C" fn dealloc(this: Id, _: Sel) {
            super::textinput::forget_view(this);
            let p = objc::ivar_get(this, STATE) as *mut ViewState;
            if !p.is_null() {
                // SAFETY: created by Box::into_raw in PlatformWindow::open and not freed elsewhere.
                drop(unsafe { Box::from_raw(p) });
            }
            unsafe { send_super::<_, ()>(this, class!("UIView"), sel!("dealloc"), ()) };
        }
        let builder = ClassBuilder::new(name, class!("UIView"))
            .ivar_ptr(STATE)
            .ivar_ptr(TOKENIZER)
            .method(sel!("touchesBegan:withEvent:"), touches_began as *const c_void, c"v@:@@")
            .method(sel!("touchesMoved:withEvent:"), touches_moved as *const c_void, c"v@:@@")
            .method(sel!("touchesEnded:withEvent:"), touches_ended as *const c_void, c"v@:@@")
            .method(sel!("touchesCancelled:withEvent:"), touches_cancelled as *const c_void, c"v@:@@")
            .method(sel!("pressesBegan:withEvent:"), presses_began as *const c_void, c"v@:@@")
            .method(sel!("pressesEnded:withEvent:"), presses_ended as *const c_void, c"v@:@@")
            .method(sel!("pressesCancelled:withEvent:"), presses_cancelled as *const c_void, c"v@:@@")
            .method(sel!("canBecomeFirstResponder"), can_become_first_responder as *const c_void, c"B@:")
            .method(sel!("didMoveToWindow"), did_move_to_window as *const c_void, c"v@:")
            .method(sel!("layoutSubviews"), layout_subviews as *const c_void, c"v@:")
            .method(sel!("safeAreaInsetsDidChange"), safe_area_changed as *const c_void, c"v@:")
            .method(sel!("traitCollectionDidChange:"), traits_changed as *const c_void, c"v@:@")
            .method(sel!("coffeeWindowBecameKey:"), became_key as *const c_void, c"v@:@")
            .method(sel!("coffeeWindowResignedKey:"), resigned_key as *const c_void, c"v@:@")
            .method(sel!("coffeeKeyboardChanged:"), keyboard_changed as *const c_void, c"v@:@")
            .method(sel!("coffeeKeyboardHidden:"), keyboard_hidden as *const c_void, c"v@:@")
            .method(sel!("coffeeContentSizeChanged:"), content_size_did_change as *const c_void, c"v@:@")
            .method(sel!("coffeeMemoryWarning:"), memory_warning as *const c_void, c"v@:@")
            .method(sel!("accessibilityElements"), a11y_elements as *const c_void, c"@@:")
            .method(sel!("accessibilityHitTest:"), a11y_hit_test as *const c_void, c"@@:{CGPoint=dd}")
            .method(sel!("hitTest:withEvent:"), hit_test as *const c_void, c"@@:{CGPoint=dd}@")
            .method(sel!("dealloc"), dealloc as *const c_void, c"v@:");
        let builder = if embedded() { builder } else { super::textinput::add_ios_methods(builder) };
        let cls = builder.register();
        add_class_method(cls, sel!("layerClass"), layer_class as *const c_void, c"#@:");
        cls.0 as usize
    });
    Class(cls as Id)
}

/// The finger that a set of `UITouch`es carries, if one of them is the one being followed. Walks the
/// set as it is: one finger, which is almost every delivery, needs no array made of it.
fn tracked_touch(view: Id, touches: Id) -> Option<Id> {
    let id = state(view)?.touch.borrow().id;
    if id == 0 {
        return None;
    }
    // SAFETY: the NSSet of touches UIKit handed to the view, on the main thread.
    unsafe {
        let count: usize = send(touches, sel!("count"), ());
        if count == 0 {
            return None;
        }
        if count == 1 {
            let only: Id = send(touches, sel!("anyObject"), ());
            return (only as usize == id).then_some(only);
        }
        let it: Id = send(touches, sel!("objectEnumerator"), ());
        if it == NIL {
            return None;
        }
        loop {
            let t: Id = send(it, sel!("nextObject"), ());
            if t == NIL {
                return None;
            }
            if t as usize == id {
                return Some(t);
            }
        }
    }
}

/// Where `touch` is, in the view's points.
fn touch_pos(view: Id, touch: Id) -> Point {
    // SAFETY: a live UITouch and view, on the main thread.
    let p: CGPoint = unsafe { send(touch, sel!("locationInView:"), (view,)) };
    Point { x: p.x as f32, y: p.y as f32 }
}

/// When `touch` last moved, on the clock scrolls are timed with.
fn touch_time(touch: Id) -> f64 {
    // SAFETY: a live UITouch, on the main thread.
    unsafe { send(touch, sel!("timestamp"), ()) }
}

extern "C" fn touches_began(this: Id, _: Sel, touches: Id, _event: Id) {
    let Some(state) = state(this) else { return };
    let mods = state.mods.get();
    if state.touch.borrow().active() {
        return;
    }
    // SAFETY: the touches UIKit handed to this view, on the main thread.
    let touch: Id = unsafe { send(touches, sel!("anyObject"), ()) };
    if touch == NIL {
        return;
    }
    let at = touch_pos(this, touch);
    let time = touch_time(touch);
    note_touch_time(time);
    let index = state.index;
    let stopped = STOPPED.replace(false) || crate::task::try_with_cx(|cx| cx.stop_momentum(index, at)).unwrap_or(false);
    {
        let mut finger = state.touch.borrow_mut();
        finger.begin(touch as usize, at, time);
        finger.stopping = stopped;
    }
    if stopped {
        return;
    }
    let clicks = state.tap_count(at, time);
    emit(this, PlatformEvent::MouseMove { pos: at, mods, dragging: false });
    emit(this, PlatformEvent::MouseDown { pos: at, button: MouseButton::Left, clicks, mods });
}

extern "C" fn touches_moved(this: Id, _: Sel, touches: Id, event: Id) {
    let Some(touch) = tracked_touch(this, touches) else { return };
    // SAFETY: a live UIEvent and the NSSet of touches UIKit handed to the view, on the main thread.
    let coalesced: Id = unsafe {
        if event == NIL { NIL } else { send(event, sel!("coalescedTouchesForTouch:"), (touch,)) }
    };
    let count: usize = unsafe {
        if coalesced == NIL { 0 } else { send(coalesced, sel!("count"), ()) }
    };
    if count == 0 {
        move_touch(this, touch, touch, event);
        return;
    }
    for i in 0..count.saturating_sub(1) {
        // SAFETY: an NSArray of UITouch, on the main thread.
        let sample: Id = unsafe { send(coalesced, sel!("objectAtIndex:"), (i,)) };
        if sample != NIL {
            let at = touch_pos(this, sample);
            let time = touch_time(sample);
            if let Some(state) = state(this) {
                let mut finger = state.touch.borrow_mut();
                finger.push(at, time);
                finger.last = at;
            }
        }
    }
    // SAFETY: as above.
    let last: Id = unsafe { send(coalesced, sel!("objectAtIndex:"), (count - 1,)) };
    move_touch(this, if last == NIL { touch } else { last }, touch, event);
}

/// One sample of the finger's travel: `touch` is where and when it was, and `live` the `UITouch`
/// UIKit is following, which is what it predicts from.
fn move_touch(this: Id, touch: Id, live: Id, event: Id) {
    let at = touch_pos(this, touch);
    let time = touch_time(touch);
    note_touch_time(time);
    let Some(state) = state(this) else { return };
    let mods = state.mods.get();
    let dragging = crate::task::try_with_cx(|cx| cx.windows.get(state.index).is_some_and(|w| w.input.dragging.is_some())).unwrap_or(false);
    enum Step {
        /// The finger crossed the slop: the press became a scroll, from where it started.
        Began { from: Point, travelled: f32, stopping: bool },
        /// Still a press: the pointer moved with the button down.
        Press { stopping: bool },
        /// A move of a scroll already under way.
        Drag { delta: Point },
    }
    let step = {
        let mut finger = state.touch.borrow_mut();
        finger.push(at, time);
        if !finger.scrolling {
            let travelled = (at.x - finger.start.x).hypot(at.y - finger.start.y);
            if travelled > TOUCH_SLOP && !dragging {
                let from = finger.start;
                finger.scrolling = true;
                finger.last = at;
                Step::Began { from, travelled, stopping: finger.stopping }
            } else {
                finger.last = at;
                Step::Press { stopping: finger.stopping }
            }
        } else {
            let last = finger.last;
            finger.last = at;
            finger.moved = true;
            Step::Drag { delta: Point { x: at.x - last.x, y: at.y - last.y } }
        }
    };
    match step {
        Step::Began { from, travelled, stopping } => {
            dismiss_keyboard(this);
            if !stopping {
                emit(this, PlatformEvent::MouseUp { pos: AWAY, button: MouseButton::Left, mods });
            }
            emit(this, PlatformEvent::Scroll { pos: from, delta: Point::default(), precise: true, phase: Phase::Began, momentum: Phase::None, mods, time, velocity: None });
            let excess = (travelled - TOUCH_SLOP) / travelled;
            let delta = Point { x: (at.x - from.x) * excess, y: (at.y - from.y) * excess };
            if delta != Point::default() {
                emit(this, PlatformEvent::Scroll { pos: at, delta, precise: true, phase: Phase::Changed, momentum: Phase::None, mods, time, velocity: None });
            }
        }
        Step::Press { stopping } => {
            if !stopping {
                emit(this, PlatformEvent::MouseMove { pos: at, mods, dragging: true });
            }
        }
        Step::Drag { delta } => {
            if delta != Point::default() {
                emit(this, PlatformEvent::Scroll { pos: at, delta, precise: true, phase: Phase::Changed, momentum: Phase::None, mods, time, velocity: None });
            }
            let pred = predicted_delta(this, event, live, delta);
            let extra = {
                let mut finger = state.touch.borrow_mut();
                let extra = Point { x: pred.x - finger.pred.x, y: pred.y - finger.pred.y };
                if extra != Point::default() {
                    finger.pred = pred;
                }
                extra
            };
            if extra != Point::default() {
                emit(this, PlatformEvent::Scroll { pos: at, delta: extra, precise: true, phase: Phase::Changed, momentum: Phase::None, mods, time, velocity: None });
            }
        }
    }
}

/// How far past the finger UIKit thinks it will be a refresh from now, in points and the same
/// direction as the finger's travel: zero when it says nothing, or when it turns back on the move
/// the finger just made, which is the predictor overshooting rather than a move.
fn predicted_delta(view: Id, event: Id, live: Id, moved: Point) -> Point {
    if event == NIL || live == NIL {
        return Point::default();
    }
    // SAFETY: a live UIEvent and the UITouch UIKit handed to this view, on the main thread.
    let set: Id = unsafe { send(event, sel!("predictedTouchesForTouch:"), (live,)) };
    if set == NIL {
        return Point::default();
    }
    // SAFETY: the NSArray of predicted UITouches, on the main thread.
    let count: usize = unsafe { send(set, sel!("count"), ()) };
    if count == 0 {
        return Point::default();
    }
    let last: Id = unsafe { send(set, sel!("objectAtIndex:"), (count - 1,)) };
    if last == NIL {
        return Point::default();
    }
    let ahead = touch_pos(view, last);
    let now = touch_pos(view, live);
    let mut d = Point { x: ahead.x - now.x, y: ahead.y - now.y };
    d.x = d.x.clamp(-PREDICT_LIMIT, PREDICT_LIMIT);
    d.y = d.y.clamp(-PREDICT_LIMIT, PREDICT_LIMIT);
    if d.x.signum() != moved.x.signum() {
        d.x = 0.0;
    }
    if d.y.signum() != moved.y.signum() {
        d.y = 0.0;
    }
    d
}

extern "C" fn touches_ended(this: Id, _: Sel, touches: Id, _event: Id) {
    finish_touch(this, touches, false);
}

/// A finger UIKit took away: a menu of ours opened under it (its context interaction cancels the
/// touches of the view it hangs from), a scroll recogniser took it, or a pinch did. The press unwinds
/// where it was — no click on the node it was held on, a scroll that ends cancelled — so a
/// press-and-hold that opened a menu never also activates the row under the finger.
extern "C" fn touches_cancelled(this: Id, _: Sel, touches: Id, _event: Id) {
    finish_touch(this, touches, true);
}

/// A finger lifted or was taken away: the scroll ends (and coasts, if it was a fling), or the press
/// becomes the click it was.
fn finish_touch(view: Id, touches: Id, cancelled: bool) {
    let Some(touch) = tracked_touch(view, touches) else { return };
    let at = touch_pos(view, touch);
    let time = touch_time(touch);
    let Some(state) = state(view) else { return };
    let mods = state.mods.get();
    struct Done {
        scrolling: bool,
        flung: bool,
        velocity: Point,
        pred: Point,
        taken: bool,
        stopping: bool,
    }
    let done = {
        let mut finger = state.touch.borrow_mut();
        let velocity = finger.velocity(time);
        let done = Done {
            scrolling: finger.scrolling,
            flung: (velocity.x as f64).hypot(velocity.y as f64) >= FLING_VELOCITY,
            velocity,
            pred: finger.pred,
            taken: cancelled,
            stopping: finger.stopping,
        };
        finger.push(at, time);
        finger.clear();
        done
    };
    note_touch_time(time);
    if done.scrolling {
        if done.pred != Point::default() {
            let delta = Point { x: -done.pred.x, y: -done.pred.y };
            emit(view, PlatformEvent::Scroll { pos: at, delta, precise: true, phase: Phase::Changed, momentum: Phase::None, mods, time, velocity: None });
        }
        let phase = if done.taken { Phase::Cancelled } else { Phase::Ended };
        let velocity = if done.flung && !done.taken { Some(done.velocity) } else { Some(Point::default()) };
        emit(view, PlatformEvent::Scroll { pos: at, delta: Point::default(), precise: true, phase, momentum: Phase::None, mods, time, velocity });
        if done.flung && !done.taken {
            emit(view, PlatformEvent::Scroll { pos: at, delta: Point::default(), precise: true, phase: Phase::None, momentum: Phase::Began, mods, time, velocity: None });
        }
    } else if !done.stopping {
        let pos = if done.taken { AWAY } else { at };
        emit(view, PlatformEvent::MouseUp { pos, button: MouseButton::Left, mods });
    }
}

/// The strings one key press is built in, reused across presses: a keystroke shouldn't leave five
/// strings on the heap on the typing path.
#[derive(Default)]
struct Keys {
    /// What the key types, and what it types with no modifiers.
    chars: String,
    plain: String,
    /// The key's Coffee name, from its code and what it types.
    key: String,
}

thread_local! {
    static KEY_SCRATCH: RefCell<Keys> = const { RefCell::new(Keys { chars: String::new(), plain: String::new(), key: String::new() }) };
}

/// Copies an NSString into `out`, reusing its capacity. nil writes nothing.
fn write_string(out: &mut String, ns: Id) {
    out.clear();
    if ns == NIL {
        return;
    }
    // SAFETY: an NSString UIKit handed us, on the main thread; its UTF-8 is valid while it lives.
    let p: *const std::ffi::c_char = unsafe { send(ns, sel!("UTF8String"), ()) };
    if !p.is_null() {
        out.push_str(&unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy());
    }
}

fn handle_presses(view: Id, presses: Id, down: bool, cancelled: bool) {
    if !native::holds_keys(view) {
        return;
    }
    // SAFETY: the NSSet of UIPresses UIKit handed to this view, on the main thread.
    let count: usize = unsafe { send(presses, sel!("count"), ()) };
    if count == 0 {
        return;
    }
    // SAFETY: a live NSEnumerator over that set.
    let it: Id = unsafe { send(presses, sel!("objectEnumerator"), ()) };
    for _ in 0..count {
        // SAFETY: its UIPresses, each with the UIKey it carries (a remote button has none).
        let (chars_id, plain_id, code, flags): (Id, Id, u16, usize) = unsafe {
            let press: Id = send(it, sel!("nextObject"), ());
            if press == NIL {
                break;
            }
            let key: Id = send(press, sel!("key"), ());
            if key == NIL {
                continue;
            }
            (
                send(key, sel!("characters"), ()),
                send(key, sel!("charactersIgnoringModifiers"), ()),
                send(key, sel!("keyCode"), ()),
                send(key, sel!("modifierFlags"), ()),
            )
        };
        let mods = mods_from(flags);
        let (key, chars, text) = KEY_SCRATCH.with(|scratch| {
            let mut k = scratch.borrow_mut();
            write_string(&mut k.plain, plain_id);
            let plain = std::mem::take(&mut k.plain);
            key_for_into(code, |out| out.push_str(&plain), &mut k.key);
            k.plain = plain;
            write_string(&mut k.chars, chars_id);
            let chars = k.chars.clone();
            let text = crate::input::typed_text(chars.clone());
            (k.key.clone(), chars, text)
        });
        let Some(state) = state(view) else { return };
        if state.mods.get() != mods {
            state.mods.set(mods);
            emit(view, PlatformEvent::ModsChanged(mods));
        }
        if cancelled {
            HELD.with_borrow_mut(|h| h.retain(|(k, m)| !(*k == key && *m == mods)));
            continue;
        }
        if down && super::textinput::press(view, &key, &chars, mods, true) {
            HELD.with_borrow_mut(|h| {
                if !h.iter().any(|(k, m)| *k == key && *m == mods) {
                    h.push((key.clone(), mods));
                }
            });
            continue;
        }
        if !down {
            super::textinput::press(view, &key, &chars, mods, false);
        }
        let repeat = if down {
            HELD.with_borrow_mut(|h| {
                let held = h.iter().any(|(k, m)| *k == key && *m == mods);
                if !held {
                    h.push((key.clone(), mods));
                }
                held
            })
        } else {
            HELD.with_borrow_mut(|h| h.retain(|(k, m)| !(*k == key && *m == mods)));
            false
        };
        emit(view, PlatformEvent::Key { down, key, text, mods, repeat });
    }
}

extern "C" fn presses_began(this: Id, _: Sel, presses: Id, _event: Id) {
    handle_presses(this, presses, true, false);
}

extern "C" fn presses_ended(this: Id, _: Sel, presses: Id, _event: Id) {
    handle_presses(this, presses, false, false);
}

extern "C" fn presses_cancelled(this: Id, _: Sel, presses: Id, _event: Id) {
    handle_presses(this, presses, false, true);
}
