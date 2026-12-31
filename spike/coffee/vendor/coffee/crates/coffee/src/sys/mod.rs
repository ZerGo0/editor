//! Every foreign declaration Coffee uses. The rest of the crate calls these through
//! safe wrappers in `platform`, `gpu`, `text`, and `image`.

#![allow(non_upper_case_globals, clippy::missing_safety_doc, clippy::not_unsafe_ptr_arg_deref)]

#[macro_use]
pub mod objc;
pub mod block;
pub mod dispatch;
pub mod png;
pub mod metal;
pub mod imageio;
pub mod symbol;
pub mod cf;
pub mod cg;
pub mod ct;
pub mod clock;
pub mod pasteboard;
pub mod textinput;
pub mod unicode;
pub mod dyld;
pub mod process;
pub mod video;
#[cfg(target_os = "macos")]
pub mod http;
#[cfg(target_os = "macos")]
pub mod keychain;
#[cfg(target_os = "macos")]
pub mod crypto;
#[cfg(target_os = "macos")]
pub mod websocket;

use objc::{send, Id, NIL};
use std::ffi::c_void;

pub type CGFloat = f64;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGPoint {
    pub x: CGFloat,
    pub y: CGFloat,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGSize {
    pub width: CGFloat,
    pub height: CGFloat,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}

impl CGRect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect { origin: CGPoint { x, y }, size: CGSize { width: w, height: h } }
    }
}

#[cfg_attr(not(coffee_dev), link(name = "Foundation", kind = "framework"))]
unsafe extern "C" {}
#[cfg(target_os = "macos")]
#[cfg_attr(not(coffee_dev), link(name = "AppKit", kind = "framework"))]
unsafe extern "C" {
    pub fn NSAccessibilityUnignoredChildren(original: Id) -> Id;
    pub fn NSAccessibilityPostNotification(element: Id, notification: Id);
    pub static NSAccessibilityFocusedUIElementChangedNotification: Id;
    pub fn NSRectFillUsingOperation(rect: CGRect, operation: usize);
}
#[cfg(target_os = "ios")]
#[link(name = "UIKit", kind = "framework")]
unsafe extern "C" {}
#[cfg_attr(not(coffee_dev), link(name = "QuartzCore", kind = "framework"))]
unsafe extern "C" {
    fn CACurrentMediaTime() -> f64;
}

unsafe extern "C" {
    fn pthread_main_np() -> i32;
    fn pthread_set_qos_class_self_np(class: u32, relative_priority: i32) -> i32;
}

/// Whether this is the main thread.
pub fn is_main_thread() -> bool {
    // SAFETY: takes nothing and reads thread state.
    unsafe { pthread_main_np() != 0 }
}

/// Whether the system asks for legacy scroll bars, which stay on screen ("Show scroll bars: Always", or
/// Automatic with a mouse), rather than overlay ones that come and go.
pub fn legacy_scrollers() -> bool {
    // SAFETY: a class method of AppKit's NSScroller, on the main thread, answering an NSInteger:
    // 0 for the legacy style, 1 for overlay.
    #[cfg(target_os = "macos")]
    let style: isize = unsafe { class!("NSScroller").send(sel!("preferredScrollerStyle"), ()) };
    #[cfg(not(target_os = "macos"))]
    let style: isize = 1;
    style == 0
}

/// Seconds on the clock Core Animation stamps display frames with, the one AppKit and UIKit events
/// carry (`CACurrentMediaTime`).
pub fn media_time() -> f64 {
    unsafe { CACurrentMediaTime() }
}
#[cfg_attr(not(coffee_dev), link(name = "Metal", kind = "framework"))]
unsafe extern "C" {
    pub fn MTLCreateSystemDefaultDevice() -> Id;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub fn CFRelease(cf: *const c_void);
    pub fn CFRetain(cf: *const c_void) -> *const c_void;
    fn CFRunLoopGetMain() -> *const c_void;
    #[cfg(target_os = "macos")]
    fn CFRunLoopGetCurrent() -> *const c_void;
    #[cfg(target_os = "macos")]
    fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, return_after_source_handled: u8) -> i32;
    #[cfg(target_os = "macos")]
    fn CFRunLoopStop(rl: *const c_void);
    fn CFRunLoopAddTimer(rl: *const c_void, timer: *const c_void, mode: *const c_void);
    fn CFRunLoopTimerInvalidate(timer: *const c_void);
    #[cfg(all(feature = "preheat", target_os = "macos"))]
    fn CFRunLoopTimerSetNextFireDate(timer: *const c_void, fire: f64);
    fn CFRunLoopSourceCreate(allocator: *const c_void, order: isize, context: *mut SourceContext) -> *const c_void;
    fn CFRunLoopAddSource(rl: *const c_void, source: *const c_void, mode: *const c_void);
    #[cfg(target_os = "macos")]
    fn CFRunLoopCopyCurrentMode(rl: *const c_void) -> *const c_void;
    fn CFRunLoopSourceSignal(source: *const c_void);
    fn CFRunLoopSourceInvalidate(source: *const c_void);
    fn CFRunLoopWakeUp(rl: *const c_void);
    fn CFRunLoopTimerCreate(
        alloc: *const c_void,
        fire: f64,
        interval: f64,
        flags: usize,
        order: isize,
        callout: extern "C" fn(*const c_void, *mut c_void),
        context: *mut TimerContext,
    ) -> *const c_void;
    fn CFAbsoluteTimeGetCurrent() -> f64;
    static kCFRunLoopCommonModes: *const c_void;
    #[cfg(target_os = "macos")]
    static kCFRunLoopDefaultMode: *const c_void;
}

#[repr(C)]
struct TimerContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: Option<extern "C" fn(*const c_void)>,
    copy_description: *const c_void,
}

/// A thread's run loop that another thread can end.
#[cfg(target_os = "macos")]
pub(crate) struct StoppableLoop {
    run_loop: std::sync::atomic::AtomicUsize,
    stopped: std::sync::atomic::AtomicBool,
}

#[cfg(target_os = "macos")]
impl StoppableLoop {
    pub(crate) const fn new() -> StoppableLoop {
        StoppableLoop { run_loop: std::sync::atomic::AtomicUsize::new(0), stopped: std::sync::atomic::AtomicBool::new(false) }
    }

    /// Runs this thread's run loop, which needs a source or a port to wait on, until `stop`. `ready` is
    /// called once `stop` would end it.
    pub(crate) fn run(&self, ready: impl FnOnce()) {
        use std::sync::atomic::Ordering;
        // SAFETY: this thread's own run loop, retained for `stop`: the thread can see `stopped` and end,
        // letting go of its loop, while `stop` still talks to it.
        self.run_loop.store(unsafe { CFRetain(CFRunLoopGetCurrent()) } as usize, Ordering::Release);
        ready();
        while !self.stopped.load(Ordering::Acquire) {
            // SAFETY: a documented call. The time is longer than any process lives: each pass ends at `stop`.
            unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 1.0e10, 0) };
        }
    }

    /// Ends `run`, and the thread with it if that is all it does. Does nothing if it never ran.
    pub(crate) fn stop(&self) {
        use std::sync::atomic::Ordering;
        self.stopped.store(true, Ordering::Release);
        let run_loop = self.run_loop.swap(0, Ordering::AcqRel) as *const c_void;
        if !run_loop.is_null() {
            // SAFETY: the loop `run` retained, let go once, by the swap above.
            unsafe {
                CFRunLoopStop(run_loop);
                CFRunLoopWakeUp(run_loop);
                CFRelease(run_loop);
            }
        }
    }
}

unsafe extern "C" {
    pub static _dispatch_main_q: c_void;
    pub fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
    pub fn dispatch_get_global_queue(identifier: isize, flags: usize) -> *const c_void;
    pub fn dispatch_after_f(when: u64, queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
    pub fn dispatch_time(when: u64, delta: i64) -> u64;
    pub fn dispatch_apply_f(iterations: usize, queue: *const c_void, context: *mut c_void, work: extern "C" fn(*mut c_void, usize));
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    static _dispatch_source_type_timer: c_void;
    fn dispatch_source_create(kind: *const c_void, handle: usize, mask: usize, queue: *const c_void) -> *mut c_void;
    fn dispatch_set_context(object: *mut c_void, context: *mut c_void);
    fn dispatch_source_set_event_handler_f(source: *mut c_void, handler: extern "C" fn(*mut c_void));
    fn dispatch_source_set_cancel_handler_f(source: *mut c_void, handler: extern "C" fn(*mut c_void));
    fn dispatch_source_set_timer(source: *mut c_void, start: u64, interval: u64, leeway: u64);
    fn dispatch_resume(object: *mut c_void);
    fn dispatch_source_cancel(source: *mut c_void);
    fn dispatch_release(object: *mut c_void);
}

/// The global concurrent queue at default QoS.
pub fn background_queue() -> *const c_void {
    unsafe { dispatch_get_global_queue(0, 0) }
}

/// The context libdispatch hands back to `run::<F>`: `f` boxed once (not at all if it captures nothing).
fn context<F: FnOnce()>(f: F) -> *mut c_void {
    Box::into_raw(Box::new(f)) as *mut c_void
}

extern "C" fn run<F: FnOnce()>(ctx: *mut c_void) {
    // SAFETY: ctx came from `context::<F>` and libdispatch runs each block exactly once.
    let f = unsafe { Box::from_raw(ctx as *mut F) };
    f();
}

/// Runs `f` on `queue`.
pub fn dispatch<F: FnOnce() + Send + 'static>(queue: *const c_void, f: F) {
    unsafe { dispatch_async_f(queue, context(f), run::<F>) };
}

/// Runs `f(i)` for every `i` in `0..n` across the global queue's threads and this one, and
/// returns when all have run.
pub fn parallel_for<F: Fn(usize) + Sync>(n: usize, f: &F) {
    extern "C" fn each<F: Fn(usize) + Sync>(ctx: *mut c_void, i: usize) {
        // SAFETY: ctx is the `&F` below, which outlives `dispatch_apply_f`.
        let f = unsafe { &*(ctx as *const F) };
        f(i);
    }
    unsafe { dispatch_apply_f(n, background_queue(), f as *const F as *mut c_void, each::<F>) };
}

/// Runs `f` on the main queue after `secs` seconds.
pub fn dispatch_main_after<F: FnOnce() + 'static>(secs: f64, f: F) {
    unsafe {
        let when = dispatch_time(0, (secs.max(0.0) * 1e9) as i64);
        dispatch_after_f(when, main_queue(), context(f), run::<F>);
    }
}

/// One main-queue source and callback for the lifetime of a repeating timer.
#[cfg(target_os = "macos")]
pub(crate) struct RepeatingTimer(*mut c_void);

#[cfg(target_os = "macos")]
impl RepeatingTimer {
    pub(crate) fn new<F: Fn() + 'static>(interval: std::time::Duration, f: F) -> Self {
        extern "C" fn fire<F: Fn()>(ctx: *mut c_void) {
            // SAFETY: the cancel handler cannot run until this call returns, even on self-cancel.
            unsafe { (*ctx.cast::<F>())() };
        }
        extern "C" fn cancel<F>(ctx: *mut c_void) {
            // SAFETY: libdispatch calls this once on the main queue, after the last event handler.
            drop(unsafe { Box::from_raw(ctx.cast::<F>()) });
        }
        assert!(is_main_thread(), "create repeating timers on the main thread");
        let ns = interval.as_nanos().min(i64::MAX as u128) as i64;
        let strict = usize::from(interval < std::time::Duration::from_millis(100));
        // SAFETY: install both handlers and their shared context before resuming the source.
        unsafe {
            let source = dispatch_source_create(&raw const _dispatch_source_type_timer, 0, strict, main_queue());
            assert!(!source.is_null(), "dispatch_source_create(timer) returned NULL");
            dispatch_set_context(source, context(f));
            dispatch_source_set_event_handler_f(source, fire::<F>);
            dispatch_source_set_cancel_handler_f(source, cancel::<F>);
            dispatch_source_set_timer(source, dispatch_time(0, ns), ns as u64, 0);
            dispatch_resume(source);
            Self(source)
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for RepeatingTimer {
    fn drop(&mut self) {
        // SAFETY: this owns the create reference. Cancellation releases the context asynchronously.
        unsafe {
            dispatch_source_cancel(self.0);
            dispatch_release(self.0);
        }
    }
}

/// Runs `f` on a later turn of the main run loop, with the `Cx` free, for starting a modal loop
/// (`runModal`, a menu's `popUp`), which keeps every window drawing and handling input. It uses a
/// run loop timer rather than the main queue: the main queue is serial, so while one of its blocks
/// runs, every other main-queue block (inspector requests, timers, decodes) waits.
pub fn run_loop_soon<F: FnOnce() + 'static>(f: F) {
    run_loop_after(0.0, f);
}

/// Runs `f` `secs` seconds from now on the main run loop, in its common modes: also inside a
/// main-queue block that's waiting on AppKit, such as `terminate:` waiting for its reply.
pub fn run_loop_after<F: FnOnce() + 'static>(secs: f64, f: F) {
    extern "C" fn fire<F: FnOnce()>(_: *const c_void, info: *mut c_void) {
        run::<F>(info);
    }
    let timer = add_main_timer(secs, 0.0, context(f), fire::<F>, None);
    unsafe { CFRelease(timer) };
}

/// A wake of the main run loop, from `main_timer`. Dropped before it fires, it wakes nothing, as a
/// main-queue block can't promise.
pub struct MainTimer(*const c_void);

impl Drop for MainTimer {
    fn drop(&mut self) {
        // SAFETY: the timer `main_timer` created and this owns one reference to; invalidating one
        // that has fired does nothing. The run loop holds its own reference while one fires.
        unsafe {
            CFRunLoopTimerInvalidate(self.0);
            CFRelease(self.0);
        }
    }
}

/// Runs `f` once on the main run loop after `secs` seconds, in its common modes, so inside AppKit's
/// tracking loops too, unless the returned `MainTimer` is dropped first.
pub fn main_timer<F: Fn() + 'static>(secs: f64, f: F) -> MainTimer {
    main_timer_with_interval(secs, 0.0, f)
}

#[cfg(all(feature = "preheat", target_os = "macos"))]
pub(crate) const REST: f64 = 1e9;

#[cfg(all(feature = "preheat", target_os = "macos"))]
pub(crate) fn reusable_main_timer<F: Fn() + 'static>(secs: f64, f: F) -> MainTimer {
    main_timer_with_interval(secs, REST, f)
}

fn main_timer_with_interval<F: Fn() + 'static>(secs: f64, interval: f64, f: F) -> MainTimer {
    extern "C" fn fire<F: Fn()>(_: *const c_void, info: *mut c_void) {
        // SAFETY: from `context(f)` below, and freed only by `release`, when the timer is gone.
        unsafe { (*(info as *const F))() };
    }
    extern "C" fn release<F>(info: *const c_void) {
        // SAFETY: from `context(f)` below; the run loop calls this once, as the timer is freed.
        drop(unsafe { Box::from_raw(info as *mut F) });
    }
    MainTimer(add_main_timer(secs, interval, context(f), fire::<F>, Some(release::<F>)))
}

#[cfg(all(feature = "preheat", target_os = "macos"))]
impl MainTimer {
    /// Move a pending one-shot without replacing its context or run-loop registration.
    pub(crate) fn reset(&self, secs: f64) {
        // SAFETY: the timer is held by this MainTimer until Drop.
        unsafe { CFRunLoopTimerSetNextFireDate(self.0, CFAbsoluteTimeGetCurrent() + secs.max(0.0)) }
    }
}

#[cfg(all(feature = "preheat", target_os = "macos"))]
pub(crate) fn constrained_power() -> bool {
    // SAFETY: Foundation's singleton; the low-power selector arrived in macOS 12.
    unsafe {
        let info: Id = class!("NSProcessInfo").send(sel!("processInfo"), ());
        let thermal: isize = send(info, sel!("thermalState"), ());
        let low = sel!("isLowPowerModeEnabled");
        thermal >= 2
            || send::<_, bool>(info, sel!("respondsToSelector:"), (low,)) && send(info, low, ())
    }
}

/// Register a timer, returning its create reference. Only the callbacks
/// need to specialize for the closure type, not the CoreFoundation setup.
#[inline(never)]
fn add_main_timer(
    secs: f64,
    interval: f64,
    info: *mut c_void,
    fire: extern "C" fn(*const c_void, *mut c_void),
    release: Option<extern "C" fn(*const c_void)>,
) -> *const c_void {
    let mut ctx = TimerContext {
        version: 0,
        info,
        retain: std::ptr::null(),
        release,
        copy_description: std::ptr::null(),
    };
    // SAFETY: CF copies the context. Either `fire` consumes `info` once, or
    // `release` owns it and `fire` borrows it until the timer is invalidated.
    unsafe {
        let timer = CFRunLoopTimerCreate(std::ptr::null(), CFAbsoluteTimeGetCurrent() + secs.max(0.0), interval, 0, 0, fire, &mut ctx);
        CFRunLoopAddTimer(CFRunLoopGetMain(), timer, kCFRunLoopCommonModes);
        timer
    }
}

#[repr(C)]
struct SourceContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
    equal: *const c_void,
    hash: *const c_void,
    schedule: *const c_void,
    cancel: *const c_void,
    perform: extern "C" fn(*mut c_void),
}

/// Something any thread can signal, and the main run loop answers in its common modes, so in
/// AppKit's tracking loops too. Signals before it answers count as one, and nothing allocates.
pub struct MainSource(*const c_void);

// SAFETY: CFRunLoopSourceSignal and CFRelease may be called from any thread.
unsafe impl Send for MainSource {}
// SAFETY: as above; signals may race freely.
unsafe impl Sync for MainSource {}

impl MainSource {
    /// `perform(info)` runs on the main thread after each signal, until `invalidate`.
    pub fn new(info: *mut c_void, perform: extern "C" fn(*mut c_void)) -> MainSource {
        let null = std::ptr::null();
        let mut context = SourceContext {
            version: 0,
            info,
            retain: null,
            release: null,
            copy_description: null,
            equal: null,
            hash: null,
            schedule: null,
            cancel: null,
            perform,
        };
        // SAFETY: CFRunLoopSourceCreate copies the context, and the main run loop outlives everything.
        unsafe {
            let source = CFRunLoopSourceCreate(null, 0, &mut context);
            assert!(!source.is_null(), "CFRunLoopSourceCreate returned NULL");
            CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
            MainSource(source)
        }
    }

    /// Asks the main run loop to run it.
    pub fn signal(&self) {
        // SAFETY: a live source; both calls are thread-safe.
        unsafe {
            CFRunLoopSourceSignal(self.0);
            CFRunLoopWakeUp(CFRunLoopGetMain());
        }
    }

    /// `signal`, answered in the mode the main run loop is running now too: AppKit animates a window's
    /// zoom in a private mode that isn't a common one. Main thread only.
    #[cfg(target_os = "macos")]
    pub fn signal_in_current_mode(&self) {
        // SAFETY: a live source, on the main thread; adding it to a mode that has it does nothing, and the copied mode is released here.
        unsafe {
            let mode = CFRunLoopCopyCurrentMode(CFRunLoopGetMain());
            if !mode.is_null() {
                CFRunLoopAddSource(CFRunLoopGetMain(), self.0, mode);
                CFRelease(mode);
            }
        }
        self.signal();
    }

    /// It never runs again, and a later `signal` does nothing.
    pub fn invalidate(&self) {
        // SAFETY: a live source.
        unsafe { CFRunLoopSourceInvalidate(self.0) };
    }
}

impl Drop for MainSource {
    fn drop(&mut self) {
        // SAFETY: created by CFRunLoopSourceCreate, and this is its only reference besides the run loop's.
        unsafe { CFRelease(self.0) };
    }
}

/// Gives this thread the priority of work the user is waiting on the display for.
pub fn set_thread_interactive() {
    const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;
    // SAFETY: takes plain values and applies to the calling thread. It can only fail on a thread
    // that already set its priority some other way, which a new thread hasn't.
    unsafe { pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0) };
}

pub fn main_queue() -> *const c_void {
    unsafe { &_dispatch_main_q as *const c_void }
}

/// An autoreleased NSString copy of `s`.
pub fn nsstring(s: &str) -> Id {
    const UTF8: usize = 4;
    unsafe {
        let obj: Id = send(class!("NSString").0, sel!("alloc"), ());
        let obj: Id = send(obj, sel!("initWithBytes:length:encoding:"), (s.as_ptr(), s.len(), UTF8));
        send(obj, sel!("autorelease"), ())
    }
}

/// Copies an NSString into a Rust String. nil becomes "".
pub fn string_from(ns: Id) -> String {
    if ns == NIL {
        return String::new();
    }
    unsafe {
        let p: *const std::ffi::c_char = send(ns, sel!("UTF8String"), ());
        if p.is_null() {
            return String::new();
        }
        std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}
