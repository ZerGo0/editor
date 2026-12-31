//! AppKit: the application, windows, and the CoffeeView that hosts the Metal layer
//! and turns NSEvents into `PlatformEvent`s.

use super::set_cursor;
use super::{cursor, native, tab_bar, textinput, Handler, MouseButton, PlatformEvent, WindowOptions, WillResize};
use crate::app::LoginItem;
use crate::event::{Mods, Phase};
use crate::geom::{Point, Rect};
use crate::style::Haptic;
use crate::sys::objc::{self, send, send_super, Class, ClassBuilder, Id, Sel, Strong, NIL};
use crate::sys::{nsstring, string_from, CGPoint, CGRect, CGSize, MainSource};
use std::cell::{Cell, RefCell};
use std::ffi::{c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, OnceLock, Weak};

/// Every type a drag can arrive as: files, a web link, image data, and promised files.
fn register_drag_types(view: Id) {
    if HEADLESS.get() {
        return;
    }
    static TYPES: OnceLock<usize> = OnceLock::new();
    // SAFETY: main thread only. The immutable copy owns its strings and is kept
    // for the life of the process, across windows and autorelease pools.
    unsafe {
        let types = *TYPES.get_or_init(|| {
            let names = ["NSFilenamesPboardType", "public.file-url", "public.url", "public.png", "public.tiff", "com.apple.pasteboard.promised-file-url", "com.apple.filepromise", "NSFilesPromisePboardType"];
            let types: Id = class!("NSMutableArray").send(sel!("array"), ());
            for name in names {
                let _: () = send(types, sel!("addObject:"), (nsstring(name),));
            }
            let promised: Id = class!("NSFilePromiseReceiver").send(sel!("readableDraggedTypes"), ());
            let _: () = send(types, sel!("addObjectsFromArray:"), (promised,));
            let array: Id = send(types, sel!("copy"), ());
            array as usize
        }) as Id;
        let _: () = send(view, sel!("registerForDraggedTypes:"), (types,));
    }
}

/// The paths in an array of file-path NSStrings or file NSURLs.
fn paths_in(list: Id, urls: bool) -> Vec<std::path::PathBuf> {
    // SAFETY: `list` is nil or an NSArray of those objects, on the main thread.
    unsafe {
        if list == NIL {
            return Vec::new();
        }
        let count: usize = send(list, sel!("count"), ());
        let mut paths = Vec::with_capacity(count);
        for i in 0..count {
            let item: Id = send(list, sel!("objectAtIndex:"), (i,));
            let path: Id = if urls { send(item, sel!("path"), ()) } else { item };
            if path != NIL {
                paths.push(std::path::PathBuf::from(string_from(path)));
            }
        }
        paths
    }
}

/// What a drag carries that can be named before it lands: the files, or failing that a web link as
/// an opaque path, which is how `on_drop` gets one. A promise's file may not exist yet, so a board
/// with one counts as naming nothing until it lands, whatever file URL it also lists.
#[inline(never)]
fn dragged_paths(info: Id) -> Vec<std::path::PathBuf> {
    // SAFETY: `info` is the NSDraggingInfo AppKit is calling about, on the main thread.
    unsafe {
        let pb: Id = send(info, sel!("draggingPasteboard"), ());
        let listed: Id = send(pb, sel!("propertyListForType:"), (nsstring("NSFilenamesPboardType"),));
        let paths = paths_in(listed, false);
        if !paths.is_empty() {
            return paths;
        }
        let types: Id = send(pb, sel!("types"), ());
        let has = |t: &str| -> bool { send(types, sel!("containsObject:"), (nsstring(t),)) };
        if has("com.apple.pasteboard.promised-file-url") || has("com.apple.filepromise") || has("NSFilesPromisePboardType") {
            return Vec::new();
        }
        let classes: Id = class!("NSArray").send(sel!("arrayWithObject:"), (class!("NSURL").0,));
        let yes: Id = class!("NSNumber").send(sel!("numberWithBool:"), (true,));
        let options: Id = class!("NSDictionary").send(sel!("dictionaryWithObject:forKey:"), (yes, NSPasteboardURLReadingFileURLsOnlyKey));
        let paths = paths_in(send(pb, sel!("readObjectsForClasses:options:"), (classes, options)), true);
        if !paths.is_empty() {
            return paths;
        }
        let link = string_from(send(pb, sel!("stringForType:"), (nsstring("public.url"),)));
        if link.starts_with("http://") || link.starts_with("https://") {
            return vec![link.into()];
        }
        Vec::new()
    }
}

/// A new folder for what a drop materializes.
fn drop_dir() -> Option<std::path::PathBuf> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("coffee-drop-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// Image data on the board, written to a file: an image dragged from a browser, say.
#[inline(never)]
fn dropped_image(info: Id) -> Vec<std::path::PathBuf> {
    // SAFETY: `info` as in `dragged_paths`; `bytes` is valid for `length` while `data` lives, which
    // is until the autorelease pool drains, after this returns.
    unsafe {
        let pb: Id = send(info, sel!("draggingPasteboard"), ());
        for (uti, filename) in [("public.png", "image.png"), ("public.tiff", "image.tiff")] {
            let data: Id = send(pb, sel!("dataForType:"), (nsstring(uti),));
            if data == NIL {
                continue;
            }
            let length: usize = send(data, sel!("length"), ());
            let bytes: *const u8 = send(data, sel!("bytes"), ());
            if length == 0 || bytes.is_null() {
                continue;
            }
            let Some(dir) = drop_dir() else { return Vec::new() };
            let path = dir.join(filename);
            if std::fs::write(&path, std::slice::from_raw_parts(bytes, length)).is_ok() {
                return vec![path];
            }
        }
        Vec::new()
    }
}

/// What's promised on the board, written to a new folder by its source. The drop arrives once every
/// file has: a file a drop handler reads has to be there. Until then the drag counts as still over
/// the window, so its targets' state stays for the drop. False if nothing's promised.
#[inline(never)]
fn receive_promises(view: Id, info: Id, pos: Point, mods: Mods) -> bool {
    // SAFETY: `info` as in `dragged_paths`; `view` is retained for the callback below; the reader
    // runs on the queue given and touches only values it owns until it's back on the main queue.
    unsafe {
        let pb: Id = send(info, sel!("draggingPasteboard"), ());
        let classes: Id = class!("NSArray").send(sel!("arrayWithObject:"), (class!("NSFilePromiseReceiver").0,));
        let receivers: Id = send(pb, sel!("readObjectsForClasses:options:"), (classes, NIL));
        let count: usize = if receivers == NIL { 0 } else { send(receivers, sel!("count"), ()) };
        if count == 0 {
            return false;
        }
        let Some(dir) = drop_dir() else { return false };
        let at: Id = class!("NSURL").send(sel!("fileURLWithPath:"), (nsstring(&dir.to_string_lossy()),));
        let options: Id = class!("NSDictionary").send(sel!("dictionary"), ());
        static QUEUE: OnceLock<usize> = OnceLock::new();
        let queue = *QUEUE.get_or_init(|| class!("NSOperationQueue").alloc_init() as usize) as Id;
        let receiver = |i: usize| -> Id { send(receivers, sel!("objectAtIndex:"), (i,)) };
        let files: usize = (0..count)
            .map(|i| {
                let names: Id = send(receiver(i), sel!("fileNames"), ());
                let n: usize = send(names, sel!("count"), ());
                n.max(1)
            })
            .sum();
        if let Some(s) = state(view) {
            s.drop_pending = true;
        }
        let view = objc::objc_retain(view) as usize;
        let landed = std::sync::Arc::new(std::sync::Mutex::new((files, Vec::new())));
        let reader = crate::sys::block::Callback::new2(move |url, error| {
            let mut landed = landed.lock().expect("drop lock poisoned");
            if error == NIL && url != NIL {
                let path: Id = send(url, sel!("path"), ());
                landed.1.push(std::path::PathBuf::from(string_from(path)));
            }
            landed.0 -= 1;
            if landed.0 == 0 {
                let paths: Vec<std::path::PathBuf> = std::mem::take(&mut landed.1);
                crate::sys::dispatch(crate::sys::main_queue(), move || {
                    let view = view as Id;
                    if let Some(s) = state(view) {
                        s.drop_pending = false;
                    }
                    emit(view, if paths.is_empty() { PlatformEvent::DragExited } else { PlatformEvent::Drop { pos, paths, mods } });
                    objc::objc_release(view);
                });
            }
        });
        let block = reader.block2();
        for i in 0..count {
            let _: () = send(receiver(i), sel!("receivePromisedFilesAtDestination:options:operationQueue:reader:"), (at, options, queue, block.as_ptr()));
        }
        true
    }
}

/// What a drag over this window does: copy, or what the source allows if it doesn't allow that.
fn drag_operation(info: Id) -> usize {
    const COPY: usize = 1;
    const LINK: usize = 2;
    const GENERIC: usize = 4;
    const MOVE: usize = 16;
    // SAFETY: `info` as in `dragged_paths`.
    let mask: usize = unsafe { send(info, sel!("draggingSourceOperationMask"), ()) };
    [COPY, MOVE, GENERIC, LINK].into_iter().find(|op| mask & op != 0).unwrap_or(0)
}

fn drag_pos(view: Id, info: Id) -> Point {
    unsafe {
        let p: CGPoint = send(info, sel!("draggingLocation"), ());
        let p: CGPoint = send(view, sel!("convertPoint:fromView:"), (p, NIL));
        Point { x: p.x as f32, y: p.y as f32 }
    }
}

thread_local! {
    /// The NSEvent being dispatched, so handlers can ask AppKit for event-bound behavior like window drags.
    static CURRENT_EVENT: std::cell::Cell<Id> = const { std::cell::Cell::new(NIL) };
}

/// The NSEvent being dispatched: nil outside one, and for input that didn't come from AppKit.
pub fn current_event() -> Id {
    CURRENT_EVENT.with(|c| c.get())
}

/// Starts dragging the window with the mouse-down being handled right now. No-op outside a mouse-down.
pub fn begin_window_drag(window: Id) {
    let e = CURRENT_EVENT.with(|c| c.get());
    if e != NIL {
        unsafe {
            let _: () = send(window, sel!("performWindowDragWithEvent:"), (e,));
        }
    }
}

/// Whether a mouse button is down right now, in any app.
pub fn buttons_down() -> bool {
    // SAFETY: a class method with no arguments, on the main thread.
    let held: usize = unsafe { class!("NSEvent").send(sel!("pressedMouseButtons"), ()) };
    held != 0
}

/// The modifier keys held right now, whoever has the keyboard.
pub fn current_mods() -> Mods {
    // SAFETY: a class method with no arguments, on the main thread.
    let flags: usize = unsafe { class!("NSEvent").send(sel!("modifierFlags"), ()) };
    mods_from(flags)
}

/// Before NSApp exists a worker can query the main display without AppKit.
pub(crate) fn before_app() -> bool {
    unsafe extern "C" {
        static NSApp: Id;
    }
    // SAFETY: read AppKit's global only on the main thread.
    unsafe { NSApp.is_null() }
}

/// The main screen's backing scale, for measuring before any window exists.
pub fn main_scale() -> f32 {
    // SAFETY: main thread only. The AppKit class and instance methods take no arguments; nil gives 0.
    let scale: f64 = unsafe {
        if before_app() && let Some(scale) = crate::sys::cg::main_display_scale() {
            return scale as f32;
        }
        let screen: Id = class!("NSScreen").send(sel!("mainScreen"), ());
        send(screen, sel!("backingScaleFactor"), ())
    };
    if scale > 0.0 { scale as f32 } else { 2.0 }
}

pub struct ViewState {
    handler: Handler,
    /// The app's index for this window, passed back on synchronous queries.
    pub index: usize,
    /// Where the close button's top-left sits, in points from the window's top-left.
    traffic_lights: Option<CGPoint>,
    /// The cursor the node under the pointer asks for.
    cursor: crate::style::Cursor,
    /// A drop is waiting for its promised files: the drag isn't over for the app yet.
    drop_pending: bool,
    /// A launch window waiting for its first flush before registering as a drop target.
    register_after_flush: bool,
    /// The app's say over each size a live resize proposes.
    will_resize: Option<WillResize>,
    /// The app has an `on_should_close` for this window, so AppKit asks it before closing.
    asks_close: bool,
    /// `WindowOptions::own_keys`.
    own_keys: bool,
    /// `WindowOptions::own_chords`.
    own_chords: Vec<String>,
    /// The accessibility elements last handed out, for the queries that come while the app is busy.
    elements: Option<Strong>,
}

/// Keeps `elements` (an NSArray) as the view's accessibility children for as long as the app is busy
/// when next asked, such as during an inspector command.
pub fn keep_elements(view: Id, elements: Id) {
    if let Some(s) = state(view) {
        s.elements = Some(Strong::retain(elements));
    }
}

pub const STATE: &std::ffi::CStr = c"coffeeState";

thread_local! {
    /// A test run: every window opens hidden and takes no focus, and the app has no Dock icon.
    pub static HEADLESS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// A test run's key window: a window that is not on screen is never key for AppKit, so the windows asked to take key are kept here, the newest last, as (NSWindow, its view).
    static KEYED: RefCell<Vec<(Id, Id)>> = const { RefCell::new(Vec::new()) };
    /// Setup draws and flushes the first frames itself, before AppKit returns to its event loop.
    pub(crate) static DRAWING_FIRST_FRAMES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static ON_LAUNCH: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    /// Whether finishing launch brings the app to the front: unless every window opened during
    /// launch said `activate: false`.
    static ACTIVATE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// A window opened during launch said `activate: true` out loud.
    static FORCE_ACTIVATE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether the app keeps running after its last window closes.
    static STAY_OPEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How long quitting waits after ordering the windows out, so their close animation plays.
    static QUIT_DELAY: std::cell::Cell<Option<f64>> = const { std::cell::Cell::new(None) };
    /// The windows are going out and the app is waiting to exit.
    static QUITTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// AppKit has finished launching.
    static LAUNCHED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Windows opened during launch that come on screen once it finishes, retained, with whether
    /// each takes key.
    static SHOW_AFTER_LAUNCH: std::cell::RefCell<Vec<(usize, bool)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Whether the app was started to open documents, which the notification's `NSApplicationLaunchIsDefaultLaunchKey` says by being NO.
fn opens_documents(note: Id) -> bool {
    // SAFETY: `userInfo` of an NSNotification, `objectForKey:` of the NSDictionary and `boolValue` of the NSNumber it holds; each may be nil, which answers nil or NO.
    unsafe {
        let info: Id = send(note, sel!("userInfo"), ());
        let flag: Id = send(info, sel!("objectForKey:"), (nsstring("NSApplicationLaunchIsDefaultLaunchKey"),));
        flag != NIL && !send::<_, bool>(flag, sel!("boolValue"), ())
    }
}

/// Quitting orders every window out first, playing its close animation, and exits `seconds` later.
pub fn quit_after(seconds: f64) {
    QUIT_DELAY.set(Some(seconds));
}

static ACCESSORY: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Runs the app as an accessory: no Dock icon, no app-switcher entry and no menu bar, the way a
/// background tool or a test run that shows nothing runs. Its windows work as usual, and
/// `cx.activate_window(id)` still brings one forward. Call it before `run`: in `main`, or in
/// `coffee::app!(before: || coffee::accessory(), |cx| ..)`.
pub fn accessory() {
    assert!(
        !RUNNING.load(Ordering::Relaxed),
        "coffee::accessory() was called after the app started, when its Dock icon is already up\n  help: call it first thing in main, or in `coffee::app!(before: || coffee::accessory(), |cx| ..)`"
    );
    ACCESSORY.store(true, Ordering::Relaxed);
}

thread_local! {
    /// `applicationShouldTerminate:` asked the app and got "later": AppKit waits for `reply_to_quit`.
    static QUIT_WAITING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The app is answering `applicationShouldTerminate:` right now, from its `on_should_quit`, so a
    /// `reply_to_quit` there is its answer rather than a late one.
    static QUIT_ASKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// What `reply_to_quit` said while the app was being asked.
    static QUIT_REPLY: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Keep one class and selector cache across all NSApplication messages.
#[inline(never)]
fn shared_app() -> Id {
    // SAFETY: NSApplication class method, on the main thread.
    unsafe { class!("NSApplication").send(sel!("sharedApplication"), ()) }
}

/// Answers a quit that `on_should_quit` put off (`Quit::Later`): `go` quits, otherwise the app
/// goes on running. Panics if no quit is waiting for an answer.
#[track_caller]
pub fn reply_to_quit(go: bool) {
    if QUIT_ASKING.get() {
        QUIT_REPLY.set(Some(go));
        return;
    }
    assert!(
        QUIT_WAITING.replace(false),
        "cx.reply_to_quit({go}) with no quit waiting for an answer\n  help: it answers a quit whose `on_should_quit` returned Quit::Later"
    );
    // SAFETY: NSApp lives as long as the process; on the main thread.
    unsafe {
        let app = shared_app();
        if go && finish_quit(app) == NS_TERMINATE_NOW {
            let _: () = send(app, sel!("replyToApplicationShouldTerminate:"), (true,));
        } else if !go {
            let _: () = send(app, sel!("replyToApplicationShouldTerminate:"), (false,));
        }
    }
}

/// Asks the app to quit as Cmd-Q does (`terminate:`), for `coffee quit`: it asks `on_should_quit`
/// first, and the quit may not happen. Asked from a handler it waits for a clean turn.
pub fn ask_to_quit() {
    // SAFETY: NSApp lives as long as the process; on the main thread.
    unsafe {
        let app = shared_app();
        let _: () = send(app, sel!("terminate:"), (NIL,));
    }
}

/// Whether the user asked the system to reduce motion (Accessibility ▸ Display ▸ Reduce
/// motion).
pub fn reduce_motion() -> bool {
    // SAFETY: `NSWorkspace.sharedWorkspace` and a documented BOOL property, on the main thread.
    unsafe {
        let workspace: Id = class!("NSWorkspace").send(sel!("sharedWorkspace"), ());
        send(workspace, sel!("accessibilityDisplayShouldReduceMotion"), ())
    }
}

const NS_TERMINATE_CANCEL: usize = 0;
const NS_TERMINATE_NOW: usize = 1;
const NS_TERMINATE_LATER: usize = 2;

/// An approved quit: now, or with `quit_after`'s delay once the windows are ordered out so their
/// close animation plays, when AppKit is told "later" and answered once the delay is up.
fn finish_quit(app: Id) -> usize {
    let Some(delay) = QUIT_DELAY.get() else { return NS_TERMINATE_NOW };
    if QUITTING.replace(true) {
        return NS_TERMINATE_LATER;
    }
    // SAFETY: NSApp's windows, on the main thread; orderOut: animates a titled window out.
    unsafe {
        let windows: Id = send(app, sel!("windows"), ());
        let count: usize = send(windows, sel!("count"), ());
        for i in 0..count {
            let w: Id = send(windows, sel!("objectAtIndex:"), (i,));
            let _: () = send(w, sel!("orderOut:"), (NIL,));
        }
    }
    let app = app as usize;
    crate::sys::run_loop_after(delay, move || {
        // SAFETY: NSApp lives as long as the process, which is waiting on this reply.
        unsafe {
            let _: () = send(app as Id, sel!("replyToApplicationShouldTerminate:"), (true,));
        }
    });
    NS_TERMINATE_LATER
}

/// Keeps the app running with no windows open.
pub fn stay_open_without_windows() {
    STAY_OPEN.set(true);
    // SAFETY: class and instance messages with the documented types, on the main thread.
    unsafe {
        let info: Id = class!("NSProcessInfo").send(sel!("processInfo"), ());
        let _: () = send(info, sel!("disableAutomaticTermination:"), (nsstring("no windows open"),));
    }
}

/// The app's windows that AppKit keeps in its front-to-back order.
pub fn ordered_windows() -> Vec<Id> {
    // SAFETY: as in `stay_open_without_windows`.
    unsafe {
        let app = shared_app();
        let windows: Id = send(app, sel!("orderedWindows"), ());
        let count: usize = send(windows, sel!("count"), ());
        (0..count).map(|i| send(windows, sel!("objectAtIndex:"), (i,))).collect()
    }
}

/// The main screen's backing scale, for when no window is open to ask.
pub fn main_screen_scale() -> f64 {
    // SAFETY: as in `stay_open_without_windows`.
    unsafe {
        let screen: Id = class!("NSScreen").send(sel!("mainScreen"), ());
        if screen == NIL { 1.0 } else { send(screen, sel!("backingScaleFactor"), ()) }
    }
}

/// How high the main screen's top is in AppKit's screen space, which goes up from its bottom-left.
pub(crate) fn screen_top() -> f64 {
    // SAFETY: as in `stay_open_without_windows`.
    unsafe {
        let screens: Id = class!("NSScreen").send(sel!("screens"), ());
        let main: Id = send(screens, sel!("firstObject"), ());
        if main == NIL {
            return 0.0;
        }
        let frame: CGRect = send(main, sel!("frame"), ());
        frame.size.height
    }
}

/// The AppKit screen-space frame for `r`, whose top-left is `r.x`, `r.y` from the main screen's top-left.
fn ns_frame(r: Rect) -> CGRect {
    let (w, h) = (r.w as f64, r.h as f64);
    CGRect::new(r.x as f64, screen_top() - r.y as f64 - h, w, h)
}

/// Makes every window open hidden and non-activating, and the app an `accessory()` with no Dock icon
/// or menu bar, so a test run shows nothing. Call it before `run`.
pub fn set_headless() {
    HEADLESS.set(true);
    crate::sys::pasteboard::keep_clipboard_private();
    accessory();
}

/// Whether this is a test run (`set_headless`).
pub(crate) fn headless() -> bool {
    HEADLESS.get()
}

thread_local! {
    /// The URLs a headless run was asked to open, oldest first.
    static OPENED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// The `NSURL` for `text`, or nil if it is not a URL.
fn url_for(text: &str) -> Id {
    // SAFETY: a Foundation class method with its documented argument type; the result is autoreleased.
    unsafe { class!("NSURL").send(sel!("URLWithString:"), (nsstring(text),)) }
}

/// Opens `url` with the system's handler for it: the default browser for a web page. A headless run opens nothing and keeps the URL for `take_opened`.
pub fn open_url(url: &str) {
    if HEADLESS.get() {
        OPENED.with_borrow_mut(|o| o.push(url.to_string()));
        return;
    }
    let target = url_for(url);
    if target == NIL {
        return;
    }
    // SAFETY: `NSWorkspace.sharedWorkspace` and `openURL:` with an NSURL, on the main thread.
    unsafe {
        let workspace: Id = class!("NSWorkspace").send(sel!("sharedWorkspace"), ());
        let _: bool = send(workspace, sel!("openURL:"), (target,));
    }
}

/// The URLs `open_url` kept, oldest first; the list is empty afterwards.
pub fn take_opened() -> Vec<String> {
    OPENED.with_borrow_mut(std::mem::take)
}

/// NSApplicationActivationPolicy.
const REGULAR: isize = 0;
/// No Dock icon, app-switcher entry or menu bar.
const ACCESSORY_POLICY: isize = 1;
/// The launch event's `keyAEPropData` value when the system opened the app as a login item.
const LAUNCHED_AS_LOGIN_ITEM: u32 = 0x6C67_6974;

thread_local! {
    /// The system opened the app as a login item.
    static OPENED_AT_LOGIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The Dock icon goes on the next turn of the main loop.
    static DOCK_HIDING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// A test run's login item and activation policy, kept here in place of the Mac's.
    static HEADLESS_LOGIN_ITEM: std::cell::Cell<LoginItem> = const { std::cell::Cell::new(LoginItem::Off) };
    static HEADLESS_POLICY: std::cell::Cell<isize> = const { std::cell::Cell::new(ACCESSORY_POLICY) };
}

/// Whether `event`, the Apple event the app is launching from, says a login item opened it. Nil says no.
fn is_login_launch(event: Id) -> bool {
    const OPEN_APPLICATION: u32 = u32::from_be_bytes(*b"oapp");
    const PROP_DATA: u32 = u32::from_be_bytes(*b"prdt");
    // SAFETY: an NSAppleEventDescriptor or nil, which answers 0 and nil; on the main thread.
    unsafe {
        if event == NIL || send::<_, u32>(event, sel!("eventID"), ()) != OPEN_APPLICATION {
            return false;
        }
        let data: Id = send(event, sel!("paramDescriptorForKeyword:"), (PROP_DATA,));
        send::<_, u32>(data, sel!("enumCodeValue"), ()) == LAUNCHED_AS_LOGIN_ITEM
    }
}

/// Whether the system opened the app as a login item, known once it has finished launching.
pub fn opened_at_login() -> bool {
    OPENED_AT_LOGIN.get()
}

/// `SMAppService.mainApp`: the app itself as a login item.
fn main_app_service() -> Id {
    // SAFETY: a class getter; ServiceManagement is linked below.
    unsafe { class!("SMAppService").send(sel!("mainAppService"), ()) }
}

/// An `SMAppServiceStatus`: not registered, enabled, requires approval, not found.
fn login_item_of(status: isize) -> LoginItem {
    match status {
        0 | 3 => LoginItem::Off,
        1 => LoginItem::On,
        2 => LoginItem::NeedsApproval,
        _ => LoginItem::Unavailable,
    }
}

/// Whether the process runs from an `.app` bundle, which is what can be a login item.
fn in_app_bundle() -> bool {
    // SAFETY: the main bundle's path, an NSString.
    let path = unsafe {
        let bundle: Id = class!("NSBundle").send(sel!("mainBundle"), ());
        string_from(send(bundle, sel!("bundlePath"), ()))
    };
    std::path::Path::new(&path).extension().is_some_and(|e| e.eq_ignore_ascii_case("app"))
}

/// Where the app stands as a login item, asked of the system each time.
pub fn login_item() -> LoginItem {
    if HEADLESS.get() {
        return HEADLESS_LOGIN_ITEM.get();
    }
    if !in_app_bundle() {
        return LoginItem::Unavailable;
    }
    // SAFETY: `status` of an SMAppService, an NSInteger.
    login_item_of(unsafe { send(main_app_service(), sel!("status"), ()) })
}

/// Registers or unregisters the app as a login item, unless it is so already.
pub fn set_login_item(on: bool) -> Result<LoginItem, String> {
    let now = login_item();
    if matches!((on, now), (true, LoginItem::On) | (false, LoginItem::Off)) {
        return Ok(now);
    }
    if !HEADLESS.get() && !in_app_bundle() {
        return if on { Err("this process isn't running from an .app bundle, so it can't open at login; build it with `coffee build --release`".into()) } else { Ok(now) };
    }
    if HEADLESS.get() {
        HEADLESS_LOGIN_ITEM.set(if on { LoginItem::On } else { LoginItem::Off });
        return Ok(login_item());
    }
    let change = if on { sel!("registerAndReturnError:") } else { sel!("unregisterAndReturnError:") };
    let mut error = NIL;
    // SAFETY: both methods take an NSError out-parameter and return BOOL; `error` is read only when one failed, and nil reads as "".
    unsafe {
        let done: bool = send(main_app_service(), change, (&mut error as *mut Id,));
        if !done {
            return Err(string_from(send(error, sel!("localizedDescription"), ())));
        }
    }
    Ok(login_item())
}

/// Whether the bundle's Info.plist has `LSUIElement`: an app that starts with no Dock icon.
fn starts_without_dock_icon() -> bool {
    // SAFETY: the main bundle's Info.plist value, a number or a string, both of which answer `boolValue`; nil answers NO.
    unsafe {
        let bundle: Id = class!("NSBundle").send(sel!("mainBundle"), ());
        let value: Id = send(bundle, sel!("objectForInfoDictionaryKey:"), (nsstring("LSUIElement"),));
        send(value, sel!("boolValue"), ())
    }
}

fn activation_policy() -> isize {
    if HEADLESS.get() {
        return HEADLESS_POLICY.get();
    }
    // SAFETY: NSApp lives as long as the process; on the main thread.
    unsafe {
        let app: Id = class!("NSApplication").send(sel!("sharedApplication"), ());
        send(app, sel!("activationPolicy"), ())
    }
}

/// Changes the activation policy only when it differs, as setting it again disturbs the app.
fn set_activation_policy(policy: isize) {
    if activation_policy() == policy {
        return;
    }
    if HEADLESS.get() {
        HEADLESS_POLICY.set(policy);
        return;
    }
    // SAFETY: as in `activation_policy`.
    unsafe {
        let app: Id = class!("NSApplication").send(sel!("sharedApplication"), ());
        if !send::<_, bool>(app, sel!("setActivationPolicy:"), (policy,)) {
            eprintln!("coffee: -[NSApplication setActivationPolicy:{policy}] was refused; the Dock icon stays as it is");
        }
    }
}

/// Whether the app activates itself when launch finishes: a window that asked to, or an app with a
/// Dock icon when nothing asked either way. A menu bar app opened at login keeps focus where it is.
fn activates_at_launch(asked: Option<bool>, regular: bool) -> bool {
    match asked {
        Some(activate) => activate,
        None => regular,
    }
}

/// Whether the app has a Dock icon, or is about to.
pub fn dock_icon() -> bool {
    !DOCK_HIDING.get() && activation_policy() == REGULAR
}

/// Shows the Dock icon now, or hides it on the next turn of the main loop: a window that is closing
/// is still closing when the app hears of it, and a later call to show it cancels the hide.
pub fn set_dock_icon(shown: bool) {
    if shown {
        DOCK_HIDING.set(false);
        set_activation_policy(REGULAR);
    } else if activation_policy() == REGULAR && !DOCK_HIDING.replace(true) {
        crate::sys::run_loop_soon(|| {
            if DOCK_HIDING.replace(false) {
                set_activation_policy(ACCESSORY_POLICY);
            }
        });
    }
}

/// Starts NSApplication and never returns. `started` runs as soon as NSApp exists. `on_launch`
/// runs when AppKit is about to finish launching (applicationWillFinishLaunching), before the
/// launch handshake that blocks the main thread until didFinishLaunching:
/// a window opened, drawn, and flushed there is on screen during the handshake instead of after.
pub fn run(started: impl FnOnce(), on_launch: Box<dyn FnOnce()>) -> ! {
    ON_LAUNCH.with(|l| *l.borrow_mut() = Some(on_launch));
    objc::autoreleasepool(|| unsafe {
        let app = shared_app();
        crate::probe::mark("app_created");
        started();
        RUNNING.store(true, Ordering::Relaxed);
        let policy = if ACCESSORY.load(Ordering::Relaxed) || starts_without_dock_icon() { ACCESSORY_POLICY } else { REGULAR };
        let _: bool = send(app, sel!("setActivationPolicy:"), (policy,));
        let delegate = app_delegate_class().alloc_init();
        let _: () = send(app, sel!("setDelegate:"), (delegate,));
        let _: () = send(app, sel!("run"), ());
    });
    std::process::exit(0)
}

/// Classes install each method once. Keep the selector names in the table instead of
/// generating a selector cache and a registration sequence at every call site.
#[inline(never)]
fn add_methods(mut builder: ClassBuilder, methods: &[(&CStr, *const c_void, &CStr)]) -> ClassBuilder {
    for &(name, imp, types) in methods {
        // SAFETY: the names are NUL-terminated literals; libobjc interns them for the process.
        let sel = Sel(unsafe { objc::sel_registerName(name.as_ptr()) });
        builder = builder.method(sel, imp, types);
    }
    builder
}

fn app_delegate_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let cls = *CLASS.get_or_init(|| {
        extern "C" fn will_finish(_this: Id, _sel: Sel, _note: Id) {
            if let Some(f) = ON_LAUNCH.with(|l| l.borrow_mut().take()) {
                DRAWING_FIRST_FRAMES.set(true);
                f();
                DRAWING_FIRST_FRAMES.set(false);
                crate::menu::finish_default();
                crate::task::with_cx_now(|cx| {
                    for i in 0..cx.windows.slots() {
                        if let Some(w) = cx.windows.get_mut(i) {
                            let view = w.platform.view.id();
                            if state(view).is_some_and(|s| std::mem::take(&mut s.register_after_flush)) {
                                register_drag_types(view);
                            }
                            w.platform.start_display_link();
                        }
                    }
                });
            }
        }
        extern "C" fn did_finish(_this: Id, _sel: Sel, note: Id) {
            crate::probe::mark("did_finish_launching");
            // SAFETY: the shared Apple event manager and its current event, which may be nil, on the main thread.
            let event: Id = unsafe {
                let events: Id = class!("NSAppleEventManager").send(sel!("sharedAppleEventManager"), ());
                send(events, sel!("currentAppleEvent"), ())
            };
            OPENED_AT_LOGIN.set(is_login_launch(event));
            LAUNCHED.set(true);
            let to_open = opens_documents(note);
            if activates_at_launch(ACTIVATE.get(), activation_policy() == REGULAR) {
                unsafe {
                    let app = shared_app();
                    if FORCE_ACTIVATE.get() {
                        let _: () = send(app, sel!("activateIgnoringOtherApps:"), (true,));
                    } else {
                        let _: () = send(app, sel!("activate"), ());
                    }
                }
            }
            for (window, key) in SHOW_AFTER_LAUNCH.take() {
                // SAFETY: retained when queued, released here, on the main thread.
                unsafe {
                    let window = window as Id;
                    let show = if key { sel!("makeKeyAndOrderFront:") } else { sel!("orderFront:") };
                    let _: () = send(window, show, (NIL,));
                    let _: () = send(window, sel!("release"), ());
                }
                crate::probe::mark("window_shown");
            }
            crate::task::with_cx(move |cx| cx.finished_launching(to_open));
        }
        extern "C" fn coffee_opened_at_login(_this: Id, _sel: Sel) -> bool {
            OPENED_AT_LOGIN.get()
        }
        extern "C" fn last_window_closed(_this: Id, _sel: Sel, _app: Id) -> bool {
            !STAY_OPEN.get()
        }
        extern "C" fn open_urls(_this: Id, _sel: Sel, _app: Id, urls: Id) {
            // SAFETY: AppKit hands us an NSArray of NSURLs, on the main thread.
            let urls: Vec<String> = unsafe {
                let count: usize = send(urls, sel!("count"), ());
                (0..count)
                    .map(|i| {
                        let url: Id = send(urls, sel!("objectAtIndex:"), (i,));
                        string_from(send(url, sel!("absoluteString"), ()))
                    })
                    .collect()
            };
            crate::task::with_cx(move |cx| cx.urls_opened(&urls));
        }
        extern "C" fn reopen(_this: Id, _sel: Sel, _app: Id, visible_windows: bool) -> bool {
            if !visible_windows {
                crate::task::with_cx(|cx| cx.reopened());
            }
            true
        }
        extern "C" fn should_terminate(_this: Id, _sel: Sel, app: Id) -> usize {
            if crate::task::is_busy() {
                let app = app as usize;
                crate::sys::run_loop_soon(move || {
                    // SAFETY: NSApp lives as long as the process.
                    unsafe {
                        let _: () = send(app as Id, sel!("terminate:"), (NIL,));
                    }
                });
                return NS_TERMINATE_CANCEL;
            }
            let asked = std::rc::Rc::new(std::cell::Cell::new(crate::app::Quit::Yes));
            let answer = asked.clone();
            QUIT_REPLY.set(None);
            QUIT_ASKING.set(true);
            crate::task::with_cx(move |cx| answer.set(cx.should_quit()));
            QUIT_ASKING.set(false);
            match (asked.get(), QUIT_REPLY.take()) {
                (crate::app::Quit::No, _) | (crate::app::Quit::Later, Some(false)) => return NS_TERMINATE_CANCEL,
                (crate::app::Quit::Later, None) => {
                    QUIT_WAITING.set(true);
                    return NS_TERMINATE_LATER;
                }
                _ => {}
            }
            finish_quit(app)
        }
        extern "C" fn will_terminate(_this: Id, _sel: Sel, _note: Id) {
            crate::task::with_cx(|cx| cx.quitting());
        }
        add_methods(ClassBuilder::new(c"CoffeeAppDelegate", class!("NSObject")), &[
            (c"applicationWillFinishLaunching:", will_finish as *const c_void, c"v@:@"),
            (c"applicationDidFinishLaunching:", did_finish as *const c_void, c"v@:@"),
            (c"applicationShouldTerminateAfterLastWindowClosed:", last_window_closed as *const c_void, c"B@:@"),
            (c"application:openURLs:", open_urls as *const c_void, c"v@:@@"),
            (c"applicationShouldHandleReopen:hasVisibleWindows:", reopen as *const c_void, c"B@:@B"),
            (c"applicationShouldTerminate:", should_terminate as *const c_void, c"Q@:@"),
            (c"applicationWillTerminate:", will_terminate as *const c_void, c"v@:@"),
            (c"coffeeOpenedAtLogin", coffee_opened_at_login as *const c_void, c"B@:"),
        ]).register().0 as usize
    });
    Class(cls as Id)
}

/// An NSPanel that can take key and main, whatever its style mask: a borderless panel otherwise
/// never could, so a text field in it could never edit.
fn panel_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let cls = *CLASS.get_or_init(|| {
        extern "C" fn yes(_: Id, _: Sel) -> bool {
            true
        }
        add_methods(ClassBuilder::new(c"CoffeePanel", class!("NSPanel")), &[
            (c"canBecomeKeyWindow", yes as *const c_void, c"B@:"),
            (c"canBecomeMainWindow", yes as *const c_void, c"B@:"),
        ]).register().0 as usize
    });
    Class(cls as Id)
}

/// Commits the current Core Animation transaction now instead of at the end of this run-loop
/// turn, so a window ordered front with its first frame drawn reaches the screen right away.
pub fn flush() {
    // SAFETY: a class method with no arguments, on the main thread.
    unsafe {
        let _: () = class!("CATransaction").send(sel!("flush"), ());
    }
}

/// Plays a system haptic tap. A Mac has none: the trackpad's own feedback is the system's to play,
/// so this does nothing.
pub fn haptic(_kind: Haptic) {}

/// The user's Dynamic Type text scale: a Mac has no Dynamic Type, so text is always its own size.
pub fn text_scale() -> f32 {
    1.0
}

/// Moves the close/minimize/zoom buttons so the close button's top-left is at `at`
/// (points from the window's top-left). AppKit resets them on every layout, including the one that comes
/// with the window's first display (the content view's resize does not see that one), so this runs when the
/// content view resizes and on every window update (`windowDidUpdate:`), and sets a frame only when it differs.
fn place_traffic_lights(window: Id, at: Option<CGPoint>) {
    let Some(at) = at else { return };
    unsafe {
        let close: Id = send(window, sel!("standardWindowButton:"), (0usize,));
        if close == NIL {
            return;
        }
        let container: Id = send(close, sel!("superview"), ());
        let container_frame: CGRect = send(container, sel!("frame"), ());
        let close_frame: CGRect = send(close, sel!("frame"), ());
        let spacing = {
            let mini: Id = send(window, sel!("standardWindowButton:"), (1usize,));
            let mf: CGRect = send(mini, sel!("frame"), ());
            mf.origin.x - close_frame.origin.x
        };
        for (i, kind) in [0usize, 1, 2].into_iter().enumerate() {
            let b: Id = send(window, sel!("standardWindowButton:"), (kind,));
            if b == NIL {
                continue;
            }
            let mut f: CGRect = send(b, sel!("frame"), ());
            let want = (at.x + spacing * i as f64, container_frame.size.height - at.y - f.size.height);
            if f.origin.x == want.0 && f.origin.y == want.1 {
                continue;
            }
            f.origin.x = want.0;
            f.origin.y = want.1;
            let _: () = send(b, sel!("setFrame:"), (f,));
        }
    }
}

/// A focused field's insertion point, composited above the window's drawing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NativeCaret {
    /// Clipped box in window points, from the top left.
    pub rect: Rect,
    /// The field's sRGB caret color, including opacity.
    pub rgba: [f32; 4],
    /// The visible phase of its blink.
    pub shown: bool,
}

/// An open window. `destroy` closes and frees it.
pub struct PlatformWindow {
    pub window: Strong,
    /// Style mask for the first time a hidden full-size window needs its titlebar.
    pending_style: std::cell::Cell<usize>,
    pub view: Strong,
    pub layer: Id,
    transparent: bool,
    caret_layer: Cell<Id>,
    caret_shown: Cell<Option<NativeCaret>>,
    /// The Metal device, for the upper layer's.
    device: Id,
    display_link: Option<Strong>,
    ticks: Arc<Ticks>,
    /// Kept so the window delegate lives as long as the window.
    pub _delegate: Strong,
}

impl Drop for PlatformWindow {
    fn drop(&mut self) {
        let layer = self.caret_layer.get();
        if layer != NIL {
            // SAFETY: set_caret retained this layer; the main thread still owns the view here,
            // both on normal destruction and when a hot update retires the window.
            unsafe {
                let _: () = send(layer, sel!("removeFromSuperlayer"), ());
                objc::objc_release(layer);
            }
        }
    }
}

impl PlatformWindow {
    pub fn open(opts: &WindowOptions, device: Id, index: usize, handler: Handler) -> PlatformWindow {
        let headless = HEADLESS.get();
        let hidden = headless || opts.hidden;
        let activate = !headless && opts.activate;
        unsafe {
            let titled = 1usize;
            let closable = 1 << 1;
            let miniaturizable = 1 << 2;
            let resizable = 1 << 3;
            let nonactivating = 1 << 7;
            let full_size_content = 1 << 15;
            let mut style = titled;
            if opts.closable {
                style |= closable;
            }
            if opts.resizable {
                style |= resizable;
            }
            if opts.minimizable {
                style |= miniaturizable;
            }
            if opts.transparent_titlebar {
                style |= full_size_content;
            }
            if opts.borderless {
                style = nonactivating;
            }
            let rect = CGRect::new(0.0, 0.0, opts.size.width, opts.size.height);
            let class = match opts.ns_class {
                Some(class) => Class(class as Id),
                None if opts.panel || opts.borderless => panel_class(),
                None if !opts.tab_bar => tab_bar::window_class(),
                None => class!("NSWindow"),
            };
            let _: () = class!("NSWindow").send(sel!("setAllowsAutomaticWindowTabbing:"), (opts.tabbing.is_some(),));
            let transparent = opts.borderless || opts.transparent || opts.vibrancy.is_some();
            let defer = hidden
                && DRAWING_FIRST_FRAMES.get()
                && !transparent
                && opts.ns_class.is_none()
                && class.send::<_, bool>(sel!("instancesRespondToSelector:"), (sel!("windowRef"),));
            let pending = defer && opts.hidden && opts.transparent_titlebar
                && !opts.panel && opts.tab_bar && opts.tabbing.is_none() && !opts.show_after_launch
                && opts.traffic_lights.is_none() && opts.will_resize.is_none();
            let window: Id = send(class.0, sel!("alloc"), ());
            let window: Id = send(
                window,
                sel!("initWithContentRect:styleMask:backing:defer:"),
                (rect, if pending { 0 } else { style }, 2usize, defer),
            );
            let _: () = send(window, sel!("setReleasedWhenClosed:"), (false,));
            if opts.transparent_titlebar && !pending {
                let _: () = send(window, sel!("setTitlebarAppearsTransparent:"), (true,));
                let _: () = send(window, sel!("setTitleVisibility:"), (1isize,));
            }
            let _: () = send(window, sel!("setTitle:"), (nsstring(&opts.title),));
            let _: () = send(window, sel!("setAcceptsMouseMovedEvents:"), (true,));
            if let Some(id) = &opts.tabbing {
                let _: () = send(window, sel!("setTabbingIdentifier:"), (nsstring(id),));
            }
            if opts.floating {
                let _: () = send(window, sel!("setLevel:"), (3isize,));
            }
            if opts.borderless {
                let _: () = send(window, sel!("setHasShadow:"), (false,));
                let _: () = send(window, sel!("setMovable:"), (false,));
                let _: () = send(window, sel!("setLevel:"), (101isize,));
                let _: () = send(window, sel!("setAnimationBehavior:"), (4isize,));
                let _: () = send(window, sel!("setCollectionBehavior:"), ((1usize << 0) | (1usize << 8),));
            }
            if let Some(min) = opts.min_size {
                let _: () = send(window, sel!("setContentMinSize:"), (min,));
            }

            let view: Id = send(view_class().0, sel!("alloc"), ());
            let view: Id = send(view, sel!("initWithFrame:"), (rect,));
            let state = Box::into_raw(Box::new(ViewState {
                handler,
                index,
                traffic_lights: None,
                cursor: crate::style::Cursor::Arrow,
                drop_pending: false,
                register_after_flush: !opts.borderless && !headless && DRAWING_FIRST_FRAMES.get(),
                will_resize: opts.will_resize.clone(),
                asks_close: false,
                own_keys: opts.own_keys,
                own_chords: opts.own_chords.clone(),
                elements: None,
            }));
            objc::ivar_set(view, STATE, state.cast());
            let _: () = send(view, sel!("setWantsLayer:"), (true,));
            if !opts.borderless && !(*state).register_after_flush {
                register_drag_types(view);
            }

            let layer: Id = send(view, sel!("layer"), ());
            let _: () = send(layer, sel!("setDevice:"), (device,));
            let _: () = send(layer, sel!("setPixelFormat:"), (if opts.wide_gamut { crate::sys::metal::RGBA16_FLOAT } else { crate::sys::metal::BGRA8_UNORM },));
            if opts.wide_gamut {
                crate::sys::metal::Layer::retain(layer).set_extended_srgb();
            }
            let _: () = send(layer, sel!("setFramebufferOnly:"), (true,));
            let _: () = send(layer, sel!("setMaximumDrawableCount:"), (2usize,));
            let delegate = window_delegate_class().alloc_init();
            objc::ivar_set(delegate, STATE, view);
            let _: () = send(window, sel!("setDelegate:"), (delegate,));
            if transparent {
                let _: () = send(layer, sel!("setOpaque:"), (false,));
                let _: () = send(window, sel!("setOpaque:"), (false,));
                let clear: Id = class!("NSColor").send(sel!("colorWithSRGBRed:green:blue:alpha:"), (0.0f64, 0.0f64, 0.0f64, 0.0001f64));
                let _: () = send(window, sel!("setBackgroundColor:"), (clear,));
            } else {
                let _: () = send(layer, sel!("setOpaque:"), (true,));
                let _: () = send(window, sel!("setOpaque:"), (true,));
                let _: () = send(layer, sel!("setBackgroundColor:"), (CGColorGetConstantColor(kCGColorBlack),));
            }
            match opts.vibrancy {
                None => {
                    let _: () = send(window, sel!("setContentView:"), (view,));
                }
                Some(material) => {
                    let container: Id = send(class!("NSView").0, sel!("alloc"), ());
                    let container: Id = send(container, sel!("initWithFrame:"), (rect,));
                    let _: () = send(container, sel!("setWantsLayer:"), (true,));
                    let effect: Id = send(class!("NSVisualEffectView").0, sel!("alloc"), ());
                    let effect: Id = send(effect, sel!("initWithFrame:"), (rect,));
                    let _: () = send(effect, sel!("setMaterial:"), (material as isize,));
                    let _: () = send(effect, sel!("setBlendingMode:"), (0isize,));
                    let _: () = send(effect, sel!("setState:"), (1isize,));
                    let _: () = send(effect, sel!("setAutoresizingMask:"), (18usize,));
                    let _: () = send(view, sel!("setAutoresizingMask:"), (18usize,));
                    let _: () = send(container, sel!("addSubview:"), (effect,));
                    let _: () = send(container, sel!("addSubview:"), (view,));
                    let _: () = send(window, sel!("setContentView:"), (container,));
                    let _: () = send(effect, sel!("release"), ());
                    let _: () = send(container, sel!("release"), ());
                }
            }
            (*state).traffic_lights = opts.traffic_lights;
            place_traffic_lights(window, opts.traffic_lights);
            match opts.position {
                None => {
                    let _: () = send(window, sel!("center"), ());
                }
                Some(p) => {
                    let _: () = send(window, sel!("setFrameTopLeftPoint:"), (CGPoint { x: p.x, y: screen_top() - p.y },));
                }
            }
            ACTIVATE.set(Some(ACTIVATE.get().unwrap_or(false) || activate));
            FORCE_ACTIVATE.set(FORCE_ACTIVATE.get() || (!headless && opts.force_activate));
            if !headless && opts.show_after_launch && !LAUNCHED.get() {
                let _: Id = send(window, sel!("retain"), ());
                let key = activate && !opts.borderless;
                SHOW_AFTER_LAUNCH.with(|s| s.borrow_mut().push((window as usize, key)));
            } else if hidden {
            } else if activate && !opts.borderless {
                let _: () = send(window, sel!("makeKeyAndOrderFront:"), (NIL,));
            } else {
                let _: () = send(window, sel!("orderFront:"), (NIL,));
            }
            let _: bool = send(window, sel!("makeFirstResponder:"), (view,));

            let mut pw = PlatformWindow {
                window: Strong::own(window),
                pending_style: std::cell::Cell::new(if pending { style } else { 0 }),
                view: Strong::own(view),
                layer,
                transparent,
                caret_layer: Cell::new(NIL),
                caret_shown: Cell::new(None),
                device,
                display_link: None,
                ticks: Ticks::new(index),
                _delegate: Strong::own(delegate),
            };
            if !DRAWING_FIRST_FRAMES.get() {
                pw.start_display_link();
            }
            sync_drawable(view);
            pw
        }
    }

    /// Whether the desktop or a material shows through this window.
    pub fn is_transparent(&self) -> bool {
        self.transparent
    }

    /// Moves, blinks or hides the insertion point without presenting another Metal frame.
    pub fn set_caret(&self, caret: Option<NativeCaret>) {
        let was = self.caret_shown.get();
        if was == caret {
            return;
        }
        let mut layer = self.caret_layer.get();
        if caret.is_none() && layer == NIL {
            self.caret_shown.set(None);
            return;
        }
        // SAFETY: main thread, live view and backing layer. CALayer retains its actions and
        // background color, and we keep our own reference to the sublayer until Drop.
        unsafe {
            let ca = class!("CATransaction");
            let _: () = ca.send(sel!("begin"), ());
            let _: () = ca.send(sel!("setDisableActions:"), (true,));
            if layer == NIL {
                layer = objc::objc_retain(class!("CALayer").send(sel!("layer"), ()));
                self.caret_layer.set(layer);
                let _: () = send(layer, sel!("setZPosition:"), (2.0f64,));
                let _: () = send(layer, sel!("setHidden:"), (true,));
                let null: Id = class!("NSNull").send(sel!("null"), ());
                let actions: Id = class!("NSMutableDictionary").send(sel!("dictionary"), ());
                for key in ["opacity", "hidden", "bounds", "position", "frame", "backgroundColor"] {
                    let _: () = send(actions, sel!("setObject:forKey:"), (null, nsstring(key)));
                }
                let _: () = send(layer, sel!("setActions:"), (actions,));
                let _: () = send(self.layer, sel!("addSublayer:"), (layer,));
            }
            if let Some(c) = caret {
                if was.is_none_or(|old| old.rect != c.rect) {
                    let r = c.rect;
                    let flipped = send::<_, bool>(self.layer, sel!("isGeometryFlipped"), ()) || send::<_, bool>(self.layer, sel!("contentsAreFlipped"), ());
                    let y = if flipped {
                        r.y as f64
                    } else {
                        let bounds: CGRect = send(self.layer, sel!("bounds"), ());
                        bounds.size.height - r.y as f64 - r.h as f64
                    };
                    let frame = CGRect::new(r.x as f64, y, r.w as f64, r.h as f64);
                    let _: () = send(layer, sel!("setFrame:"), (frame,));
                }
                if was.is_none_or(|old| old.rgba != c.rgba) {
                    let [r, g, b, a] = c.rgba;
                    let color: Id = class!("NSColor").send(sel!("colorWithSRGBRed:green:blue:alpha:"), (r as f64, g as f64, b as f64, 1.0f64));
                    let bg: Id = send(color, sel!("CGColor"), ());
                    let _: () = send(layer, sel!("setBackgroundColor:"), (bg,));
                    let _: () = send(layer, sel!("setOpaque:"), (a >= 1.0,));
                }
                let opacity = if c.shown { c.rgba[3] } else { 0.0 };
                let _: () = send(layer, sel!("setOpacity:"), (opacity,));
                let _: () = send(layer, sel!("setHidden:"), (false,));
            } else {
                let _: () = send(layer, sel!("setHidden:"), (true,));
            }
            self.caret_shown.set(caret);
            let _: () = ca.send(sel!("commit"), ());
        }
    }

    /// Views the app supplies can inspect their window on attachment. Field
    /// editors need a stable frame view for the lifetime of an edit.
    pub(crate) fn before_hosting(&self, controls: &[native::Placement]) {
        use native::Native;
        if self.pending_style.get() != 0 && controls.iter().any(|p| matches!(p.control,
            Native::View(_) | Native::Field { .. } | Native::SecureField { .. } | Native::Search { .. } | Native::DatePicker { .. }
        )) {
            self.ensure_titlebar();
        }
    }

    /// Realize the original style on this same, still hidden NSWindow. Take the
    /// mask first: AppKit can reenter synchronously while updating the frame.
    pub(crate) fn ensure_titlebar(&self) {
        let style = self.pending_style.take();
        if style == 0 { return; }
        // SAFETY: main thread, ordinary NSWindow with full-size content and no
        // custom frame callbacks. All messages use the documented AppKit types.
        unsafe {
            let window = self.window.id();
            let responder: Id = send(window, sel!("firstResponder"), ());
            let keep = (responder != NIL).then(|| Strong::retain(responder));
            let _: () = send(window, sel!("setStyleMask:"), (style,));
            let _: () = send(window, sel!("setHasShadow:"), (true,));
            let _: () = send(window, sel!("setRestorable:"), (true,));
            if let Some(first) = keep {
                let _: bool = send(window, sel!("makeFirstResponder:"), (first.id(),));
            }
            let _: () = send(window, sel!("setTitlebarAppearsTransparent:"), (true,));
            let _: () = send(window, sel!("setTitleVisibility:"), (1isize,));
        }
    }

    /// Current content size in points and backing scale.
    /// The refresh rate of the screen the window is on.
    pub fn refresh_hz(&self) -> f64 {
        unsafe {
            let screen: Id = send(self.live_window(), sel!("screen"), ());
            if screen == NIL {
                return 60.0;
            }
            let fps: isize = send(screen, sel!("maximumFramesPerSecond"), ());
            if fps > 0 { fps as f64 } else { 60.0 }
        }
    }

    /// The screen's pixel size, for the backing a live resize steps through.
    pub fn screen_pixels(&self) -> (usize, usize) {
        unsafe {
            let window = self.live_window();
            let screen: Id = send(window, sel!("screen"), ());
            if screen == NIL {
                return (0, 0);
            }
            let frame: CGRect = send(screen, sel!("frame"), ());
            let scale: f64 = send(window, sel!("backingScaleFactor"), ());
            ((frame.size.width * scale).round() as usize, (frame.size.height * scale).round() as usize)
        }
    }

    pub fn size_and_scale(&self) -> (CGSize, f64) {
        unsafe {
            let bounds: CGRect = send(self.view.id(), sel!("bounds"), ());
            let scale: f64 = send(self.live_window(), sel!("backingScaleFactor"), ());
            (bounds.size, scale)
        }
    }

    fn start_display_link(&mut self) {
        if self.display_link.is_some() {
            return;
        }
        // SAFETY: on the main thread. The view is live; the link retains its target, which
        // owns one reference to the ticks until dealloc. The first draw may have paused it.
        unsafe {
            let target = link_target_class().alloc_init();
            objc::ivar_set(target, STATE, Arc::into_raw(self.ticks.clone()) as *mut c_void);
            let link: Id = send(self.view.id(), sel!("displayLinkWithTarget:selector:"), (target, sel!("tick:")));
            let _: () = send(target, sel!("release"), ());
            if self.ticks.paused.load(Ordering::Relaxed) {
                let _: () = send(link, sel!("setPaused:"), (true,));
            }
            let _: () = send(link, sel!("addToRunLoop:forMode:"), (link_run_loop(), NSRunLoopCommonModes));
            self.display_link = Some(Strong::retain(link));
        }
    }

    /// Requests ticks, or stops waking the main thread while the link briefly lingers.
    pub fn set_frame_wanted(&self, wanted: bool) {
        if wanted {
            self.set_frames_paused(false);
        } else {
            self.ticks.wanted.store(false, Ordering::Release);
        }
    }

    /// Pauses or resumes frame callbacks immediately, without lingering.
    pub fn set_frames_paused(&self, paused: bool) {
        let ticks = &self.ticks;
        ticks.wanted.store(!paused, Ordering::SeqCst);
        if !paused {
            ticks.idle_ticks.store(0, Ordering::Relaxed);
            if ticks.take_declined(crate::sys::media_time()) {
                ticks.wake.signal();
            }
        }
        if ticks.paused.swap(paused, Ordering::AcqRel) == paused {
            return;
        }
        if let Some(link) = &self.display_link {
            // SAFETY: as in `is_key`; a CADisplayLink may be paused and resumed from any thread.
            unsafe { send::<_, ()>(link.id(), sel!("setPaused:"), (paused,)) };
        }
    }

    /// Supersedes both idle stages. A startup frame can finish before the link exists.
    pub fn frame_finished(&self) {
        self.ticks.draw_epoch.fetch_add(1, Ordering::Relaxed);
        if self.display_link.is_none() && !self.ticks.wanted.load(Ordering::Acquire) {
            self.set_frames_paused(true);
        }
        if self.ticks.paused.load(Ordering::Acquire) {
            self.ticks.settle_after(IDLE_SETTLE_DELAY);
        }
    }

    /// Sets the mouse cursor, and remembers it for a window AppKit keeps resetting it in.
    pub fn set_cursor(&self, cursor: crate::style::Cursor) {
        let view = self.view.id();
        if let Some(s) = state(view) {
            s.cursor = cursor;
        }
        set_cursor(cursor);
        // SAFETY: the view of an open window, on the main thread.
        unsafe {
            let window: Id = send(view, sel!("window"), ());
            let _: () = send(window, sel!("invalidateCursorRectsForView:"), (view,));
        }
    }

    /// Sets a cursor again that AppKit has replaced by the arrow since: it resets the cursor to the arrow when it rebuilds a window's cursor rects, which a layout can do after the cursor was set.
    pub fn restore_cursor(&self, cursor: crate::style::Cursor) {
        if cursor != crate::style::Cursor::Arrow && cursor::arrow_is_current() {
            set_cursor(cursor);
        }
    }

    /// Replaces the rects AppKit shows tooltips for. It asks the view for the text when one is due.
    pub fn set_tool_tips(&self, rects: &[crate::geom::Rect]) {
        let view = self.view.id();
        // SAFETY: `self` keeps the view alive, on the main thread; the view outlives its own rects.
        unsafe {
            let _: () = send(view, sel!("removeAllToolTips"), ());
            for r in rects {
                let rect = CGRect::new(r.x as f64, r.y as f64, r.w as f64, r.h as f64);
                let _: isize = send(view, sel!("addToolTipRect:owner:userData:"), (rect, view, std::ptr::null_mut::<c_void>()));
            }
        }
    }

    /// Whether the window draws in a dark appearance right now.
    pub fn is_dark(&self) -> bool {
        static NAMES: OnceLock<(usize, usize)> = OnceLock::new();
        // SAFETY: main thread only. The immutable array is kept for the life
        // of the process and retains both names, including the cached dark one.
        unsafe {
            let (array, dark) = *NAMES.get_or_init(|| {
                let names = [nsstring("NSAppearanceNameAqua"), nsstring("NSAppearanceNameDarkAqua")];
                let array: Id = class!("NSArray").send(sel!("arrayWithObjects:count:"), (names.as_ptr(), names.len()));
                let _: Id = send(array, sel!("retain"), ());
                (array as usize, names[1] as usize)
            });
            let appearance: Id = send(self.view.id(), sel!("effectiveAppearance"), ());
            let best: Id = send(appearance, sel!("bestMatchFromAppearancesWithNames:"), (array as Id,));
            best != NIL && send::<_, bool>(best, sel!("isEqualToString:"), (dark as Id,))
        }
    }

    /// The system's text insertion point colour, in sRGB, as it resolves in this window's appearance:
    /// the accent colour the user chose. Read once per appearance and kept until the appearance
    /// changes (`forget_system_colors`).
    pub fn insertion_point_color(&self) -> [f32; 3] {
        let dark = self.is_dark();
        if let Some(c) = SYSTEM_COLORS.with(|c| c.get()[usize::from(dark)]) {
            return c;
        }
        // SAFETY: AppKit messages on the main thread; the closure runs inside `performAsCurrentDrawingAppearance:`,
        // before the block (kept alive until the call returns) is dropped.
        let c = unsafe {
            let appearance: Id = send(self.view.id(), sel!("effectiveAppearance"), ());
            let got = std::sync::Arc::new(std::sync::Mutex::new([0.0f64, 0.478, 1.0]));
            let out = got.clone();
            let read = crate::sys::block::Callback::new(move |_| {
                let color: Id = class!("NSColor").send(sel!("textInsertionPointColor"), ());
                let space: Id = class!("NSColorSpace").send(sel!("sRGBColorSpace"), ());
                let srgb: Id = send(color, sel!("colorUsingColorSpace:"), (space,));
                if srgb != NIL {
                    *out.lock().expect("the colour slot") = [send(srgb, sel!("redComponent"), ()), send(srgb, sel!("greenComponent"), ()), send(srgb, sel!("blueComponent"), ())];
                }
            });
            let block = read.block();
            let _: () = send(appearance, sel!("performAsCurrentDrawingAppearance:"), (block.as_ptr(),));
            let c = *got.lock().expect("the colour slot");
            [c[0] as f32, c[1] as f32, c[2] as f32]
        };
        SYSTEM_COLORS.with(|s| {
            let mut all = s.get();
            all[usize::from(dark)] = Some(c);
            s.set(all);
        });
        c
    }

    /// The system's accent colour, in sRGB, as it resolves in this window's appearance: the colour
    /// the user chose in System Settings. Read once per appearance and kept until the appearance
    /// changes (`forget_system_colors`).
    pub fn accent_color(&self) -> [f32; 3] {
        let dark = self.is_dark();
        if let Some(c) = ACCENT_COLORS.with(|c| c.get()[usize::from(dark)]) {
            return c;
        }
        // SAFETY: AppKit messages on the main thread; the closure runs inside `performAsCurrentDrawingAppearance:`,
        // before the block (kept alive until the call returns) is dropped.
        let c = unsafe {
            let appearance: Id = send(self.view.id(), sel!("effectiveAppearance"), ());
            let got = std::sync::Arc::new(std::sync::Mutex::new([0.0f64, 0.478, 1.0]));
            let out = got.clone();
            let read = crate::sys::block::Callback::new(move |_| {
                let color: Id = class!("NSColor").send(sel!("controlAccentColor"), ());
                let space: Id = class!("NSColorSpace").send(sel!("sRGBColorSpace"), ());
                let srgb: Id = send(color, sel!("colorUsingColorSpace:"), (space,));
                if srgb != NIL {
                    *out.lock().expect("the colour slot") = [send(srgb, sel!("redComponent"), ()), send(srgb, sel!("greenComponent"), ()), send(srgb, sel!("blueComponent"), ())];
                }
            });
            let block = read.block();
            let _: () = send(appearance, sel!("performAsCurrentDrawingAppearance:"), (block.as_ptr(),));
            let c = *got.lock().expect("the colour slot");
            [c[0] as f32, c[1] as f32, c[2] as f32]
        };
        ACCENT_COLORS.with(|s| {
            let mut all = s.get();
            all[usize::from(dark)] = Some(c);
            s.set(all);
        });
        c
    }

    /// The window the view is in now: its own, unless the view was moved into another's hierarchy,
    /// such as a popover's.
    fn live_window(&self) -> Id {
        // SAFETY: `self` keeps the view alive, on the main thread.
        let w: Id = unsafe { send(self.view.id(), sel!("window"), ()) };
        if w == NIL { self.window.id() } else { w }
    }

    /// Whether the window is on screen: not hidden, ordered out or minimized.
    pub fn is_visible(&self) -> bool {
        // SAFETY: as in `live_window`.
        unsafe { send(self.live_window(), sel!("isVisible"), ()) }
    }

    /// Whether keystrokes go to this window right now.
    pub fn is_key(&self) -> bool {
        if HEADLESS.get() {
            return KEYED.with_borrow(|k| k.last().is_some_and(|w| w.0 == self.window.id()));
        }
        // SAFETY: as in `live_window`.
        unsafe { send(self.live_window(), sel!("isKeyWindow"), ()) }
    }

    /// In a test run: makes this window the key one, as `makeKeyAndOrderFront:` does, without ordering anything front, and tells the window that lost key and this one.
    fn take_key(&self) {
        let me = (self.window.id(), self.view.id());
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
            emit(b.1, PlatformEvent::Focus(false));
        }
        emit(me.1, PlatformEvent::Focus(true));
    }

    /// Whether this window is on screen as a child window of `parent`.
    pub fn is_shown_child_of(&self, parent: &PlatformWindow) -> bool {
        // SAFETY: as in `is_key`.
        unsafe {
            let above: Id = send(self.window.id(), sel!("parentWindow"), ());
            let visible: bool = send(self.window.id(), sel!("isVisible"), ());
            visible && above == parent.window.id()
        }
    }

    /// The corner radius the window server gives the window now, if macOS says (`_cornerRadius`).
    pub fn corner_radius(&self) -> Option<f64> {
        self.ensure_titlebar();
        // SAFETY: a private getter, only sent where the window answers to it, on the main thread.
        unsafe {
            let window = self.window.id();
            let known: bool = send(window, sel!("respondsToSelector:"), (sel!("_cornerRadius"),));
            known.then(|| send(window, sel!("_cornerRadius"), ()))
        }
    }

    /// Sets the corner radius the window server clips and shadows the window with, at once; 0 goes
    /// back to the system's. False where macOS has no `_setCornerRadius:`.
    pub fn set_corner_radius(&self, radius: f64) -> bool {
        self.ensure_titlebar();
        // SAFETY: as above, for the private setter.
        unsafe {
            let window = self.window.id();
            let known: bool = send(window, sel!("respondsToSelector:"), (sel!("_setCornerRadius:"),));
            if known {
                let _: () = send(window, sel!("_setCornerRadius:"), (radius,));
            }
            known
        }
    }

    /// The window server's number for this window, as `CGWindowListCopyWindowInfo` lists it.
    pub fn number(&self) -> isize {
        self.ensure_titlebar();
        // SAFETY: a live NSWindow on the main thread. The deprecated `windowRef` getter
        // wakes a deferred window without showing it; we never use the borrowed pointer.
        unsafe {
            let window = self.live_window();
            let number: isize = send(window, sel!("windowNumber"), ());
            if number <= 0 && send::<_, bool>(window, sel!("respondsToSelector:"), (sel!("windowRef"),)) {
                let _: *mut c_void = send(window, sel!("windowRef"), ());
                flush();
                return send(window, sel!("windowNumber"), ());
            }
            number
        }
    }

    /// How long a refresh takes, by this window's display link. 0 before its first tick.
    pub fn refresh_period(&self) -> f64 {
        f64::from_bits(self.ticks.period.load(Ordering::Relaxed))
    }

    /// When the refresh under way at `now` began, on this window's display link's own grid. None
    /// before its first tick, when there's no grid to read.
    pub fn refresh_began(&self, now: f64, period: f64) -> Option<f64> {
        let last = f64::from_bits(self.ticks.now.load(Ordering::Relaxed));
        (last > 0.0 && period > 0.0).then(|| last + ((now - last) / period).floor() * period)
    }

    /// Calls `Cx::turned` for this window once the main run loop next turns.
    pub fn notify_next_turn(&self) {
        self.ticks.turn.signal_in_current_mode();
    }

    /// Gives the layer a third drawable, a whole window of pixels, for frames every refresh or
    /// presented in the transaction.
    pub fn set_three_drawables(&self) {
        self.set_drawables(3);
    }

    /// How many drawables the layer may keep: 2 or 3.
    pub fn set_drawables(&self, count: usize) {
        // SAFETY: as in `is_key`.
        unsafe {
            let _: () = send(self.layer, sel!("setMaximumDrawableCount:"), (count,));
        }
        native::set_upper_drawables(self.view.id(), count);
    }

    /// The `.above_native()` layer at this pixel width, and whether its view changed.
    pub fn show_upper(&self, width: usize) -> (Id, bool) {
        native::show_upper(self.view.id(), self.device, width)
    }

    /// Hides that view and frees its drawables: nothing draws in it now.
    pub fn hide_upper(&self) {
        native::hide_upper(self.view.id());
    }

    /// Gives back the pixels of a window that is off screen until [`Self::restore_drawables`].
    pub fn free_drawables(&mut self) {
        self.layer = native::renew_layer(self.view.id());
        let caret = self.caret_layer.get();
        if caret != NIL {
            // SAFETY: a layer `set_caret` retained and the view's new one, on the main thread.
            let _: () = unsafe { send(self.layer, sel!("addSublayer:"), (caret,)) };
        }
        let upper = native::upper_of(self.view.id());
        if upper != NIL {
            native::renew_layer(upper);
        }
    }

    /// Gives the window its drawables back, at its view's size and scale, after [`Self::free_drawables`].
    pub fn restore_drawables(&self) {
        sync_drawable(self.view.id());
    }

    /// Sets the title the titlebar and the Window menu show.
    pub fn set_title(&self, title: &str) {
        // SAFETY: as in `is_key`.
        unsafe {
            let _: () = send(self.window.id(), sel!("setTitle:"), (nsstring(title),));
        }
        self.keep_traffic_lights();
    }

    /// AppKit lays the titlebar out again whenever its title or document mark changes and puts the traffic lights back at its own places; they go back where the app put them at
    /// once, not at the next window update, which a hidden window never gets and a change made outside an event (a finished save) does not wait for.
    fn keep_traffic_lights(&self) {
        place_traffic_lights(self.window.id(), state(self.view.id()).and_then(|s| s.traffic_lights));
    }

    /// Whether it and `other` are in one tab group.
    pub fn in_tab_group_with(&self, other: &PlatformWindow) -> bool {
        // SAFETY: `tabGroup` of two live NSWindows, on the main thread.
        unsafe {
            let group: Id = send(self.window.id(), sel!("tabGroup"), ());
            group != NIL && group == send::<_, Id>(other.window.id(), sel!("tabGroup"), ())
        }
    }

    /// Orders it to the front and makes it key, with the app active.
    pub fn activate(&self) {
        self.ensure_titlebar();
        if HEADLESS.get() {
            return self.take_key();
        }
        // SAFETY: as in `is_key`.
        unsafe {
            let app = shared_app();
            let _: () = send(app, sel!("activate"), ());
            let _: () = send(self.window.id(), sel!("makeKeyAndOrderFront:"), (NIL,));
        }
    }

    /// Brings the app to the front even from the app the user is in, and makes this window key:
    /// `coffee activate`, for driving an app from the terminal.
    pub fn activate_forced(&self) {
        self.ensure_titlebar();
        if HEADLESS.get() {
            return self.take_key();
        }
        // SAFETY: as in `is_key`; deprecated but what still takes the front from another app.
        unsafe {
            let app = shared_app();
            let _: () = send(app, sel!("activateIgnoringOtherApps:"), (true,));
            let _: () = send(self.window.id(), sel!("makeKeyAndOrderFront:"), (NIL,));
        }
    }

    /// Its frame, titlebar included, with the origin at its top-left, in points from the main
    /// screen's top-left.
    pub fn frame(&self) -> Rect {
        self.ensure_titlebar();
        // SAFETY: as in `is_key`.
        let f: CGRect = unsafe { send(self.window.id(), sel!("frame"), ()) };
        let top = screen_top() - (f.origin.y + f.size.height);
        Rect::new(f.origin.x as f32, top as f32, f.size.width as f32, f.size.height as f32)
    }

    /// Moves and sizes it, in the terms `frame` reads.
    pub fn set_frame(&self, r: Rect) {
        self.ensure_titlebar();
        let frame = ns_frame(r);
        // SAFETY: as in `is_key`.
        unsafe {
            let _: () = send(self.window.id(), sel!("setFrame:display:"), (frame, true));
        }
    }

    /// Moves and sizes it over `seconds`, eased by AppKit; laid out and drawn at every step.
    pub fn animate_frame(&self, r: Rect, seconds: f32) {
        self.ensure_titlebar();
        let frame = ns_frame(r);
        // SAFETY: as in `is_key`; the grouping is this resize's own.
        unsafe {
            let _: () = class!("NSAnimationContext").send(sel!("beginGrouping"), ());
            let context: Id = class!("NSAnimationContext").send(sel!("currentContext"), ());
            let _: () = send(context, sel!("setDuration:"), (seconds as f64,));
            let _: () = send(context, sel!("setAllowsImplicitAnimation:"), (false,));
            let default: Id = class!("CAMediaTimingFunction").send(sel!("functionWithName:"), (nsstring("default"),));
            let _: () = send(context, sel!("setTimingFunction:"), (default,));
            let animator: Id = send(self.window.id(), sel!("animator"), ());
            let _: () = send(animator, sel!("setFrame:display:"), (frame, false));
            let _: () = class!("NSAnimationContext").send(sel!("endGrouping"), ());
        }
    }

    /// Makes AppKit ask the app (`Cx::allows_close`) before it closes the window by its red button,
    /// Cmd-W or `performClose:`.
    pub fn ask_before_closing(&self) {
        if let Some(s) = state(self.view.id()) {
            s.asks_close = true;
        }
    }

    /// Sets the file the window stands for, shown as the icon in its title bar, and whether it has
    /// unsaved changes, shown as the dot in its close button.
    pub fn set_document(&self, path: Option<&str>, edited: bool) {
        self.ensure_titlebar();
        // SAFETY: as in `is_key`; a nil URL clears the file.
        unsafe {
            let url: Id = match path {
                Some(p) => class!("NSURL").send(sel!("fileURLWithPath:"), (nsstring(p),)),
                None => NIL,
            };
            let _: () = send(self.window.id(), sel!("setRepresentedURL:"), (url,));
            let _: () = send(self.window.id(), sel!("setDocumentEdited:"), (edited,));
        }
        self.keep_traffic_lights();
    }

    /// The file the window stands for and whether it has unsaved changes, as AppKit has them.
    pub fn document(&self) -> (Option<String>, bool) {
        // SAFETY: as in `is_key`.
        unsafe {
            let url: Id = send(self.window.id(), sel!("representedURL"), ());
            let path = (url != NIL).then(|| string_from(send(url, sel!("path"), ())));
            (path, send(self.window.id(), sel!("isDocumentEdited"), ()))
        }
    }

    /// Its tab group as AppKit has it, `[Untitled-, tabs2-, tabs3*+]`: each member's title, `*` after the selected one, `+` after one on screen, `-` after one that is not.
    /// `bar` is whether the group shows its tab bar.
    #[inline(never)]
    pub fn tab_group(&self) -> String {
        self.ensure_titlebar();
        // SAFETY: as in `is_key`; `tabGroup` is nil for a window with none.
        unsafe {
            let window = self.window.id();
            let group: Id = send(window, sel!("tabGroup"), ());
            if group == NIL {
                return "[]".to_string();
            }
            let members: Id = send(group, sel!("windows"), ());
            let selected: Id = send(group, sel!("selectedWindow"), ());
            let bar: bool = send(group, sel!("isTabBarVisible"), ());
            let count: usize = send(members, sel!("count"), ());
            use std::fmt::Write;
            let mut names = String::from("[");
            for i in 0..count {
                let member: Id = send(members, sel!("objectAtIndex:"), (i,));
                let on_screen: bool = send(member, sel!("isVisible"), ());
                let sep = if i == 0 { "" } else { ", " };
                let title = string_from(send(member, sel!("title"), ()));
                let mark = if member == selected { "*" } else { "" };
                let sign = if on_screen { "+" } else { "-" };
                let _ = write!(names, "{sep}{title}{mark}{sign}");
            }
            names.push_str(if bar { "] bar shown" } else { "] bar hidden" });
            names
        }
    }

    /// Enters or leaves full screen, as the green button does.
    pub fn toggle_full_screen(&self) {
        self.ensure_titlebar();
        const FULL_SCREEN_PRIMARY: usize = 1 << 7;
        // SAFETY: as in `is_key`. A window only enters full screen if it says it can.
        unsafe {
            let window = self.window.id();
            let behavior: usize = send(window, sel!("collectionBehavior"), ());
            if behavior & FULL_SCREEN_PRIMARY == 0 {
                let _: () = send(window, sel!("setCollectionBehavior:"), (behavior | FULL_SCREEN_PRIMARY,));
            }
            let _: () = send(window, sel!("toggleFullScreen:"), (NIL,));
        }
    }

    /// Whether the window is in full screen, or entering it.
    pub fn is_full_screen(&self) -> bool {
        const FULL_SCREEN: usize = 1 << 14;
        // SAFETY: as in `is_key`.
        let mask: usize = unsafe { send(self.window.id(), sel!("styleMask"), ()) };
        mask & FULL_SCREEN != 0
    }

    /// Closes the window the way its red button does.
    pub fn perform_close(&self) {
        self.ensure_titlebar();
        // SAFETY: as in `is_key`.
        unsafe {
            let _: () = send(self.window.id(), sel!("performClose:"), (NIL,));
        }
    }

    /// Closes the window and frees it. `closing` means AppKit is already closing it. Merely closed,
    /// an NSWindow someone still holds stays in the ordered list and in Mission Control, and a
    /// display link stays scheduled until it's invalidated.
    pub fn destroy(self, closing: bool) {
        if HEADLESS.get() {
            let next = KEYED.with_borrow_mut(|k| {
                let was_key = k.last().is_some_and(|w| w.0 == self.window.id());
                k.retain(|w| w.0 != self.window.id());
                was_key.then(|| k.last().copied()).flatten()
            });
            if let Some(next) = next {
                emit(next.1, PlatformEvent::Focus(true));
            }
        }
        let queued = SHOW_AFTER_LAUNCH.with(|s| forget_window(&mut s.borrow_mut(), self.window.id() as usize));
        // SAFETY: as in `is_key`. Clearing the delegate first: it holds a bare pointer to the view.
        unsafe {
            if queued {
                let _: () = send(self.window.id(), sel!("release"), ());
            }
            if let Some(link) = &self.display_link {
                let _: () = send(link.id(), sel!("invalidate"), ());
            }
            self.ticks.wake.invalidate();
            self.ticks.turn.invalidate();
            let _: () = send(self.view.id(), sel!("removeAllToolTips"), ());
            let _: () = send(self.window.id(), sel!("setDelegate:"), (NIL,));
            let parent: Id = send(self.window.id(), sel!("sheetParent"), ());
            if parent != NIL {
                let _: () = send(parent, sel!("endSheet:"), (self.window.id(),));
            }
            if !closing {
                let _: () = send(self.window.id(), sel!("close"), ());
            }
        }
        crate::sys::dispatch_main_after(0.0, move || {
            objc::autoreleasepool(|| {
                // SAFETY: as in `is_key`.
                unsafe {
                    let _: () = send(self.window.id(), sel!("setContentView:"), (NIL,));
                }
                drop(self);
            });
        });
    }
}

impl PlatformWindow {
    /// Takes over `existing_window`, an `NSWindow` an older build of the app opened and retired for
    /// a hot update: no new window, and it stays where it is, as big as it is, shown or hidden, key
    /// or not. This build's view, Metal layer, window delegate and display link go into it in one
    /// Core Animation transaction without animations, so the old build's pixels stay on screen
    /// until this build's first frame lands with them. `opts.ns_class`'s methods go onto the
    /// window's own class (never `object_setClass`: AppKit observes a live window through an
    /// `NSKVONotifying_` subclass, and swapping that out breaks it when the window deallocates).
    pub fn adopt(existing_window: Id, opts: &WindowOptions, device: Id, index: usize, handler: Handler) -> PlatformWindow {
        // SAFETY: a live NSWindow the old build retained for us, on the main thread; every message
        // below is AppKit's or Core Animation's with its documented types.
        unsafe {
            let window = Strong::retain(existing_window);
            let win = window.id();
            let content: Id = send(win, sel!("contentView"), ());
            let old_view = coffee_view_in(content);
            let rect = if old_view != NIL {
                let b: CGRect = send(old_view, sel!("bounds"), ());
                b
            } else if content != NIL {
                send(content, sel!("bounds"), ())
            } else {
                let layout: CGRect = send(win, sel!("contentLayoutRect"), ());
                CGRect::new(0.0, 0.0, layout.size.width, layout.size.height)
            };
            if let Some(cls) = opts.ns_class {
                let live: Id = send(win, sel!("class"), ());
                objc::copy_methods_onto(Class(cls as Id), Class(live));
            }
            let title = string_from(send(win, sel!("title"), ()));
            if title != opts.title {
                let _: () = send(win, sel!("setTitle:"), (nsstring(&opts.title),));
            }
            if let Some(min) = opts.min_size {
                let _: () = send(win, sel!("setContentMinSize:"), (min,));
            }
            let view: Id = send(view_class().0, sel!("alloc"), ());
            let view: Id = send(view, sel!("initWithFrame:"), (rect,));
            let state = Box::into_raw(Box::new(ViewState {
                handler,
                index,
                traffic_lights: opts.traffic_lights,
                cursor: crate::style::Cursor::Arrow,
                drop_pending: false,
                register_after_flush: false,
                will_resize: opts.will_resize.clone(),
                asks_close: false,
                own_keys: opts.own_keys,
                own_chords: opts.own_chords.clone(),
                elements: None,
            }));
            objc::ivar_set(view, STATE, state.cast());
            let _: () = send(view, sel!("setWantsLayer:"), (true,));
            if !opts.borderless {
                register_drag_types(view);
            }
            let layer: Id = send(view, sel!("layer"), ());
            let _: () = send(layer, sel!("setDevice:"), (device,));
            let _: () = send(layer, sel!("setPixelFormat:"), (if opts.wide_gamut { crate::sys::metal::RGBA16_FLOAT } else { crate::sys::metal::BGRA8_UNORM },));
            if opts.wide_gamut {
                crate::sys::metal::Layer::retain(layer).set_extended_srgb();
            }
            let _: () = send(layer, sel!("setFramebufferOnly:"), (true,));
            let _: () = send(layer, sel!("setMaximumDrawableCount:"), (2usize,));
            let transparent = opts.borderless || opts.transparent || opts.vibrancy.is_some();
            let _: () = send(layer, sel!("setOpaque:"), (!transparent,));
            let _: () = send(win, sel!("setOpaque:"), (!transparent,));
            if !transparent {
                let _: () = send(layer, sel!("setBackgroundColor:"), (CGColorGetConstantColor(kCGColorBlack),));
            }
            let delegate = window_delegate_class().alloc_init();
            objc::ivar_set(delegate, STATE, view);
            let responder: Id = send(win, sel!("firstResponder"), ());
            let had_focus = responder == NIL || responder == win || (old_view != NIL && responder == old_view);
            let ca = class!("CATransaction");
            let _: () = ca.send(sel!("begin"), ());
            let _: () = ca.send(sel!("setDisableActions:"), (true,));
            let _: () = send(win, sel!("setDelegate:"), (delegate,));
            if opts.vibrancy.is_some() && old_view != NIL && old_view != content {
                let _: () = send(view, sel!("setAutoresizingMask:"), (18usize,));
                let _: () = send(content, sel!("replaceSubview:with:"), (old_view, view));
            } else {
                let _: () = send(win, sel!("setContentView:"), (view,));
            }
            if had_focus {
                let _: bool = send(win, sel!("makeFirstResponder:"), (view,));
            }
            let _: () = ca.send(sel!("commit"), ());
            place_traffic_lights(win, opts.traffic_lights);
            let mut pw = PlatformWindow {
                window,
                pending_style: std::cell::Cell::new(0),
                view: Strong::own(view),
                layer,
                transparent,
                caret_layer: Cell::new(NIL),
                caret_shown: Cell::new(None),
                device,
                display_link: None,
                ticks: Ticks::new(index),
                _delegate: Strong::own(delegate),
            };
            pw.start_display_link();
            sync_drawable(view);
            pw
        }
    }

    /// Stops this window for a hot update and hands back its `NSWindow`, retained once more for
    /// the new build's `adopt`: the display link and run-loop sources stop, the tooltips and the
    /// delegate go, and the window stays open and on screen with this build's view still in it, so
    /// its last frame shows until the new build's first one replaces it.
    pub fn retire_for_hot_swap(&mut self) -> Id {
        self.ensure_titlebar();
        // SAFETY: as in `destroy`, on the main thread; the window outlives the retain handed out.
        unsafe {
            if let Some(link) = &self.display_link {
                let _: () = send(link.id(), sel!("invalidate"), ());
            }
            self.ticks.wake.invalidate();
            self.ticks.turn.invalidate();
            let _: () = send(self.view.id(), sel!("removeAllToolTips"), ());
            let _: () = send(self.window.id(), sel!("setDelegate:"), (NIL,));
            objc::objc_retain(self.window.id())
        }
    }

    /// In a test run, makes this window the key one as the old build had it, telling no one: a hot
    /// update moves the keyboard nowhere.
    pub fn adopt_key(&self) {
        if HEADLESS.get() {
            let me = (self.window.id(), self.view.id());
            KEYED.with_borrow_mut(|k| {
                k.retain(|w| w.0 != me.0);
                k.push(me);
            });
        }
    }
}

/// The Coffee view in a window's content view: the content view itself, or the one over a
/// vibrancy window's material. Nil if there's none.
pub(crate) fn coffee_view_in(content: Id) -> Id {
    if content == NIL {
        return NIL;
    }
    if !objc::ivar_get(content, STATE).is_null() {
        return content;
    }
    // SAFETY: an NSView's subviews, on the main thread.
    unsafe {
        let subviews: Id = send(content, sel!("subviews"), ());
        let count: usize = send(subviews, sel!("count"), ());
        (0..count).map(|i| send::<_, Id>(subviews, sel!("objectAtIndex:"), (i,))).find(|&v| !objc::ivar_get(v, STATE).is_null()).unwrap_or(NIL)
    }
}

/// Closes a window an older build retired for a hot update and the new build didn't open again.
pub fn close_retired(window: Id) {
    // SAFETY: a live NSWindow the old build still holds, on the main thread; it isn't released when closed.
    unsafe {
        let _: () = send(window, sel!("setDelegate:"), (NIL,));
        let _: () = send(window, sel!("close"), ());
    }
}

/// Takes over a running app for a hot update's new build: AppKit has finished launching, and the
/// app delegate is this build's from now on. Nothing about the app's activation changes.
pub fn adopt_app() {
    LAUNCHED.set(true);
    RUNNING.store(true, Ordering::Relaxed);
    // SAFETY: NSApp lives as long as the process; the delegate is kept for it, as `run` keeps its.
    unsafe {
        let app = shared_app();
        let old: Id = send(app, sel!("delegate"), ());
        if send::<_, bool>(old, sel!("respondsToSelector:"), (sel!("coffeeOpenedAtLogin"),)) {
            OPENED_AT_LOGIN.set(send(old, sel!("coffeeOpenedAtLogin"), ()));
        }
        let delegate = app_delegate_class().alloc_init();
        let _: () = send(app, sel!("setDelegate:"), (delegate,));
    }
}

#[cfg_attr(not(coffee_dev), link(name = "Foundation", kind = "framework"))]
unsafe extern "C" {
    static NSRunLoopCommonModes: Id;
}

#[cfg_attr(not(coffee_dev), link(name = "CoreGraphics", kind = "framework"))]
unsafe extern "C" {
    static kCGColorBlack: *const c_void;
    fn CGColorGetConstantColor(name: *const c_void) -> *const c_void;
}

#[cfg_attr(not(coffee_dev), link(name = "AppKit", kind = "framework"))]
unsafe extern "C" {
    static NSPasteboardURLReadingFileURLsOnlyKey: Id;
}

#[cfg_attr(not(coffee_dev), link(name = "ServiceManagement", kind = "framework"))]
unsafe extern "C" {}

pub fn state(view: Id) -> Option<&'static mut ViewState> {
    let p = objc::ivar_get(view, STATE) as *mut ViewState;
    // SAFETY: set once in PlatformWindow::open, freed only in dealloc; AppKit calls us on the main thread.
    unsafe { p.as_mut() }
}

/// Whether `window` keeps `chord` from the menu bar: any chord named with `Window::own_key`, and every key without ⌘ for a window with `Window::own_keys`.
pub fn keeps_chord(window: Id, chord: &str, bare: bool) -> bool {
    // SAFETY: an open window of ours, whose content view is or holds the Coffee view that carries the state, on the main thread.
    state(coffee_view_in(unsafe { send(window, sel!("contentView"), ()) })).is_some_and(|s| (bare && s.own_keys) || s.own_chords.iter().any(|c| c == chord))
}

#[inline(never)]
pub fn emit(view: Id, event: PlatformEvent) {
    deliver(view, event);
}

#[inline(always)]
fn deliver(view: Id, event: PlatformEvent) {
    if let Some(s) = state(view) {
        (s.handler)(event);
    }
}

/// Tells the view's window it gained or lost key, for a view that lives in a window the delegate of
/// its own doesn't see, such as a popover's.
pub fn focus_changed(view: Id, key: bool) {
    emit(view, PlatformEvent::Focus(key));
}

/// Emits an event that came from `ns_event`, keeping it reachable for `current_event`.
#[inline(never)]
fn emit_from(view: Id, ns_event: Id, event: PlatformEvent) {
    deliver_from(view, ns_event, event);
}

#[inline(always)]
fn deliver_from(view: Id, ns_event: Id, event: PlatformEvent) {
    let prev = CURRENT_EVENT.with(|c| c.replace(ns_event));
    deliver(view, event);
    CURRENT_EVENT.with(|c| c.set(prev));
}

fn window_delegate_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let cls = *CLASS.get_or_init(|| {
        fn view_of(this: Id) -> Id {
            objc::ivar_get(this, STATE) as Id
        }
        extern "C" fn will_live_resize(this: Id, _: Sel, _: Id) {
            native::pin_contents(view_of(this), buttons_down());
            emit(view_of(this), PlatformEvent::LiveResize(true));
        }
        extern "C" fn did_live_resize(this: Id, _: Sel, _: Id) {
            emit(view_of(this), PlatformEvent::LiveResize(false));
        }
        extern "C" fn became_key(this: Id, _: Sel, _: Id) {
            emit(view_of(this), PlatformEvent::Focus(true));
        }
        extern "C" fn did_update(this: Id, _: Sel, note: Id) {
            let Some(at) = state(view_of(this)).and_then(|s| s.traffic_lights) else { return };
            let window: Id = unsafe { send(note, sel!("object"), ()) };
            if window != NIL {
                place_traffic_lights(window, Some(at));
            }
        }
        extern "C" fn resigned_key(this: Id, _: Sel, _: Id) {
            emit(view_of(this), PlatformEvent::Focus(false));
        }
        extern "C" fn will_close(this: Id, _: Sel, _: Id) {
            emit(view_of(this), PlatformEvent::Close);
        }
        extern "C" fn should_close(this: Id, _: Sel, _: Id) -> bool {
            let Some((index, asks)) = state(view_of(this)).map(|s| (s.index, s.asks_close)) else { return true };
            if !asks {
                return true;
            }
            if crate::task::is_busy() {
                crate::sys::dispatch_main_after(0.0, move || crate::task::with_cx(move |cx| cx.close_if_allowed(index)));
                return false;
            }
            let answer = std::rc::Rc::new(std::cell::Cell::new(true));
            let asked = answer.clone();
            crate::task::with_cx(move |cx| asked.set(cx.allows_close(index)));
            answer.get()
        }
        extern "C" fn will_resize(this: Id, _: Sel, _: Id, proposed: CGSize) -> CGSize {
            let Some(f) = state(view_of(this)).and_then(|s| s.will_resize.clone()) else { return proposed };
            let size = f(crate::geom::Size { w: proposed.width as f32, h: proposed.height as f32 });
            CGSize { width: size.w as f64, height: size.h as f64 }
        }
        add_methods(ClassBuilder::new(c"CoffeeWindowDelegate", class!("NSObject")).ivar_ptr(STATE), &[
            (c"windowWillStartLiveResize:", will_live_resize as *const c_void, c"v@:@"),
            (c"windowDidEndLiveResize:", did_live_resize as *const c_void, c"v@:@"),
            (c"windowDidBecomeKey:", became_key as *const c_void, c"v@:@"),
            (c"windowDidResignKey:", resigned_key as *const c_void, c"v@:@"),
            (c"windowDidUpdate:", did_update as *const c_void, c"v@:@"),
            (c"windowWillClose:", will_close as *const c_void, c"v@:@"),
            (c"windowShouldClose:", should_close as *const c_void, c"B@:@"),
            (c"windowWillResize:toSize:", will_resize as *const c_void, c"{CGSize=dd}@:@{CGSize=dd}"),
        ]).register().0 as usize
    });
    Class(cls as Id)
}

/// Matches the Metal layer's drawable to the view's size and backing scale.
fn sync_drawable(view: Id) -> (CGSize, f64) {
    // SAFETY: on the main thread, CoffeeView's backing layer is a CAMetalLayer.
    unsafe {
        let bounds: CGRect = send(view, sel!("bounds"), ());
        let window: Id = send(view, sel!("window"), ());
        let layer: Id = send(view, sel!("layer"), ());
        let scale: f64 = if window.is_null() { send(layer, sel!("contentsScale"), ()) } else { send(window, sel!("backingScaleFactor"), ()) };
        let _: () = send(layer, sel!("setContentsScale:"), (scale,));
        let drawable = CGSize { width: bounds.size.width * scale, height: bounds.size.height * scale };
        if send::<_, CGSize>(layer, sel!("drawableSize"), ()) != drawable {
            let _: () = send(layer, sel!("setDrawableSize:"), (drawable,));
        }
        (bounds.size, scale)
    }
}

fn emit_resize(view: Id) {
    let (size, scale) = sync_drawable(view);
    let window: Id = unsafe { send(view, sel!("window"), ()) };
    if window != NIL {
        emit(view, PlatformEvent::Resize { size, scale });
    }
}

pub fn mods_of(event: Id) -> Mods {
    let flags: usize = unsafe { send(event, sel!("modifierFlags"), ()) };
    mods_from(flags)
}

fn mods_from(flags: usize) -> Mods {
    Mods { shift: flags & (1 << 17) != 0, ctrl: flags & (1 << 18) != 0, alt: flags & (1 << 19) != 0, cmd: flags & (1 << 20) != 0 }
}

/// Where `event` is in `view`. AppKit also routes a parent window's moves to the text a popover is editing, and those come on to the view with the parent's coordinates.
fn pos_of(view: Id, event: Id) -> Point {
    unsafe {
        let mut p: CGPoint = send(event, sel!("locationInWindow"), ());
        let window: Id = send(view, sel!("window"), ());
        if send::<_, isize>(event, sel!("windowNumber"), ()) != send::<_, isize>(window, sel!("windowNumber"), ()) {
            let from: Id = send(event, sel!("window"), ());
            if from != NIL && window != NIL && from != window {
                p = send(from, sel!("convertPointToScreen:"), (p,));
                p = send(window, sel!("convertPointFromScreen:"), (p,));
            }
        }
        let p: CGPoint = send(view, sel!("convertPoint:fromView:"), (p, NIL));
        Point { x: p.x as f32, y: p.y as f32 }
    }
}

fn phase_of(bits: usize) -> Phase {
    match bits {
        0 => Phase::None,
        b if b & 32 != 0 => Phase::MayBegin,
        b if b & 1 != 0 => Phase::Began,
        b if b & 16 != 0 => Phase::Cancelled,
        b if b & 8 != 0 => Phase::Ended,
        _ => Phase::Changed,
    }
}

/// A stable name for the key in a key event, independent of modifiers and keyboard layout quirks
/// for the non-character keys.
pub fn key_name(event: Id) -> String {
    let code: u16 = unsafe { send(event, sel!("keyCode"), ()) };
    key_for(code, || {
        let chars: Id = unsafe { send(event, sel!("charactersByApplyingModifiers:"), (0usize,)) };
        string_from(chars)
    })
}

/// The name of the key with virtual key code `code`: the keys that type no character by their code, else
/// the character `typed` gives with no modifiers, lowercased, so shift-cmd-o reports "o". A character
/// outside the Latin script (Cyrillic, Greek, Hebrew, Arabic, kana) is replaced by the ANSI key at that
/// place, as the system matches command shortcuts on those layouts: the key that types я on a Russian
/// layout is "z".
pub fn key_for(code: u16, typed: impl FnOnce() -> String) -> String {
    let name = match code {
        0x24 | 0x4c => "enter",
        0x30 => "tab",
        0x31 => "space",
        0x33 => "backspace",
        0x75 => "delete",
        0x35 => "escape",
        0x7b => "left",
        0x7c => "right",
        0x7d => "down",
        0x7e => "up",
        0x73 => "home",
        0x77 => "end",
        0x74 => "pageup",
        0x79 => "pagedown",
        0x7a => "f1",
        0x78 => "f2",
        0x63 => "f3",
        0x76 => "f4",
        0x60 => "f5",
        0x61 => "f6",
        0x62 => "f7",
        0x64 => "f8",
        0x65 => "f9",
        0x6d => "f10",
        0x67 => "f11",
        0x6f => "f12",
        _ => {
            let mut typed = typed();
            if typed.is_ascii() {
                typed.make_ascii_lowercase();
                return typed;
            }
            let typed = typed.to_lowercase();
            return latin_place(code, &typed).map_or(typed, str::to_string);
        }
    };
    name.to_string()
}

/// The ANSI key (the ISO section key for 0x0a) at `code`, when `typed` starts with a character outside the Latin script.
fn latin_place(code: u16, typed: &str) -> Option<&'static str> {
    let first = typed.chars().next()?;
    if first.is_ascii() || matches!(first as u32, 0xa0..=0x24f | 0x1e00..=0x1eff) {
        return None;
    }
    Some(match code {
        0x00 => "a",
        0x01 => "s",
        0x02 => "d",
        0x03 => "f",
        0x04 => "h",
        0x05 => "g",
        0x06 => "z",
        0x07 => "x",
        0x08 => "c",
        0x09 => "v",
        0x0a => "§",
        0x0b => "b",
        0x0c => "q",
        0x0d => "w",
        0x0e => "e",
        0x0f => "r",
        0x10 => "y",
        0x11 => "t",
        0x12 => "1",
        0x13 => "2",
        0x14 => "3",
        0x15 => "4",
        0x16 => "6",
        0x17 => "5",
        0x18 => "=",
        0x19 => "9",
        0x1a => "7",
        0x1b => "-",
        0x1c => "8",
        0x1d => "0",
        0x1e => "]",
        0x1f => "o",
        0x20 => "u",
        0x21 => "[",
        0x22 => "i",
        0x23 => "p",
        0x25 => "l",
        0x26 => "j",
        0x27 => "'",
        0x28 => "k",
        0x29 => ";",
        0x2a => "\\",
        0x2b => ",",
        0x2c => "/",
        0x2d => "n",
        0x2e => "m",
        0x2f => ".",
        0x32 => "`",
        _ => return None,
    })
}

/// AppKit resets the cursor after every mouse event in a non-key window, so it's set again a turn
/// later. A window that's never key, like a preview pane, needs its cursors too.
fn cursor_later(view: Id) {
    // SAFETY: on the main thread; AppKit retains the view until the selector runs.
    unsafe {
        let window: Id = send(view, sel!("window"), ());
        let key: bool = send(window, sel!("isKeyWindow"), ());
        if !key {
            let _: () = send(view, sel!("performSelector:withObject:afterDelay:"), (sel!("coffeeApplyCursor"), NIL, 0.0f64));
        }
    }
}

const IDLE_SETTLE_DELAY: f64 = 0.100;
const IDLE_DEEP_TRIM_DELAY: f64 = 1.900;

#[derive(Clone, Copy)]
enum IdleStage {
    Settle,
    DeepTrim,
}

/// A window's display link's latest tick, on its way from the link's thread to the main run loop.
struct Ticks {
    window: usize,
    /// The vsync it's for, as `f64` bits.
    now: AtomicU64,
    /// The refresh period its last tick reported, as `f64` bits: a paused link reports 0.
    period: AtomicU64,
    /// The link is paused, as last set.
    paused: AtomicBool,
    /// Only a requested frame wakes the main thread. Linger for four otherwise idle ticks.
    wanted: AtomicBool,
    /// The refresh the link last turned down for want of a request, as `f64` bits. A request a moment
    /// behind it takes it and ticks for it; zero once taken.
    declined: AtomicU64,
    idle_ticks: AtomicU8,
    /// Each frame supersedes pending idle work, without creating or cancelling a timer.
    draw_epoch: AtomicU64,
    /// Pending settle and deep trim deadlines, as `f64` bits; zero when no timer is installed.
    trim_deadline: AtomicU64,
    deep_trim_deadline: AtomicU64,
    /// A new draw may already have paused again when the previous deep trim comes due.
    settled_epoch: AtomicU64,
    weak: Weak<Ticks>,
    wake: MainSource,
    /// Runs once the main run loop turns, in whichever mode, after a frame in a transaction.
    turn: MainSource,
}

impl Ticks {
    fn new(window: usize) -> Arc<Ticks> {
        extern "C" fn ticked(info: *mut c_void) {
            // SAFETY: the window's `Arc<Ticks>` outlives this source, which it invalidates on the
            // main thread, where this runs, before letting go.
            let ticks = unsafe { &*(info as *const Ticks) };
            let (window, now) = (ticks.window, f64::from_bits(ticks.now.load(Ordering::Relaxed)));
            objc::autoreleasepool(|| crate::task::with_cx(move |cx| cx.ticked(window, now)));
        }
        extern "C" fn turned(info: *mut c_void) {
            // SAFETY: as in `ticked`.
            let window = unsafe { &*(info as *const Ticks) }.window;
            crate::task::with_cx(move |cx| cx.turned(window));
        }
        Arc::new_cyclic(|me| {
            let info = me.as_ptr() as *mut c_void;
            Ticks {
                window,
                now: AtomicU64::new(0),
                period: AtomicU64::new(0),
                paused: AtomicBool::new(false),
                wanted: AtomicBool::new(false),
                declined: AtomicU64::new(0),
                idle_ticks: AtomicU8::new(0),
                draw_epoch: AtomicU64::new(0),
                trim_deadline: AtomicU64::new(0),
                deep_trim_deadline: AtomicU64::new(0),
                settled_epoch: AtomicU64::new(0),
                weak: me.clone(),
                wake: MainSource::new(info, ticked),
                turn: MainSource::new(info, turned),
            }
        })
    }

    fn settle_after(&self, delay: f64) {
        self.idle_after(IdleStage::Settle, delay);
    }

    fn deep_trim_after(&self, delay: f64, epoch: u64) {
        self.settled_epoch.store(epoch, Ordering::Relaxed);
        self.idle_after(IdleStage::DeepTrim, delay);
    }

    fn idle_deadline(&self, stage: IdleStage) -> &AtomicU64 {
        match stage {
            IdleStage::Settle => &self.trim_deadline,
            IdleStage::DeepTrim => &self.deep_trim_deadline,
        }
    }

    fn still_idle(&self, epoch: u64) -> bool {
        self.paused.load(Ordering::Acquire) && self.draw_epoch.load(Ordering::Relaxed) == epoch
    }

    /// A later pause pushes the installed one-shot out, never adding a second one for that stage.
    fn arm_idle(&self, stage: IdleStage, deadline: f64) -> bool {
        self.idle_deadline(stage).fetch_max(deadline.to_bits(), Ordering::AcqRel) == 0
    }

    /// Take a timer's epoch and remaining delay, unless drawing has resumed since it settled.
    fn take_idle(&self, stage: IdleStage, now: f64) -> Option<(u64, f64)> {
        let deadline = f64::from_bits(self.idle_deadline(stage).swap(0, Ordering::AcqRel));
        let epoch = match stage {
            IdleStage::Settle => self.draw_epoch.load(Ordering::Relaxed),
            IdleStage::DeepTrim => self.settled_epoch.load(Ordering::Relaxed),
        };
        (deadline != 0.0 && self.still_idle(epoch)).then_some((epoch, deadline - now))
    }

    /// Takes the refresh the link just turned down, if it began less than `CLEARANCE` ago.
    fn take_declined(&self, now: f64) -> bool {
        let bits = self.declined.load(Ordering::SeqCst);
        bits != 0 && now - f64::from_bits(bits) < CLEARANCE
            && self.declined.compare_exchange(bits, 0, Ordering::SeqCst, Ordering::Relaxed).is_ok()
    }

    /// The link thread can install a one-shot on the main run loop without waking Cx to do it.
    fn idle_after(&self, stage: IdleStage, delay: f64) {
        if !self.arm_idle(stage, crate::sys::media_time() + delay) {
            return;
        }
        let (window, weak) = (self.window, self.weak.clone());
        crate::sys::run_loop_after(delay, move || {
            let Some(ticks) = weak.upgrade() else { return };
            let Some((epoch, remaining)) = ticks.take_idle(stage, crate::sys::media_time()) else { return };
            if remaining > 0.0 {
                ticks.idle_after(stage, remaining);
                return;
            }
            crate::task::with_cx(move |cx| {
                if cx.windows.get(window).is_some_and(|w| Arc::ptr_eq(&w.platform.ticks, &ticks))
                    && ticks.still_idle(epoch)
                {
                    match stage {
                        IdleStage::Settle => {
                            cx.settle_idle_window(window);
                            ticks.deep_trim_after(IDLE_DEEP_TRIM_DELAY, epoch);
                        }
                        IdleStage::DeepTrim => cx.trim_idle_window(window),
                    }
                }
            });
        });
    }
}

const CLEARANCE: f64 = 0.0005;

/// Waits out only the first 0.5 ms after vsync, including link delivery time. A frame lands on the same refresh
/// wherever in it it's drawn, and straight after vsync it collides with the compositor's work. Windows on
/// one display share a refresh, so only the first tick that wants a frame waits.
fn clear_of_the_compositor(refresh: f64) {
    thread_local! { static LAST: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) }; }
    if LAST.replace(refresh) != refresh {
        let remaining = (refresh + CLEARANCE - crate::sys::media_time()).clamp(0.0, CLEARANCE);
        if remaining > 0.0 {
            std::thread::sleep(std::time::Duration::from_secs_f64(remaining));
        }
    }
}

/// What a display link calls, on the link's thread. It owns one reference to its window's `Ticks`.
fn link_target_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let cls = *CLASS.get_or_init(|| {
        extern "C" fn tick(this: Id, _: Sel, link: Id) {
            // SAFETY: set before the link exists, and released only in dealloc, after the link
            // has let go of this object.
            let ticks = unsafe { &*(objc::ivar_get(this, STATE) as *const Ticks) };
            // SAFETY: a live CADisplayLink calling its target.
            let now: f64 = unsafe { send(link, sel!("timestamp"), ()) };
            // SAFETY: as above.
            let period: f64 = unsafe { send(link, sel!("duration"), ()) };
            ticks.period.store(period.to_bits(), Ordering::Relaxed);
            ticks.now.store(now.to_bits(), Ordering::Relaxed);
            let wanted = ticks.wanted.load(Ordering::SeqCst) || {
                ticks.declined.store(now.to_bits(), Ordering::SeqCst);
                ticks.wanted.load(Ordering::SeqCst) && ticks.declined.swap(0, Ordering::SeqCst) != 0
            };
            if wanted {
                ticks.idle_ticks.store(0, Ordering::Relaxed);
                clear_of_the_compositor(now);
                ticks.wake.signal();
            } else if ticks.idle_ticks.fetch_add(1, Ordering::Relaxed) >= 3 && !ticks.paused.swap(true, Ordering::AcqRel) {
                if !ticks.wanted.load(Ordering::Acquire) {
                    // SAFETY: the live CADisplayLink calling this target, on its own run loop.
                    unsafe { send::<_, ()>(link, sel!("setPaused:"), (true,)) };
                }
                if ticks.wanted.load(Ordering::Acquire) || !ticks.paused.load(Ordering::Acquire) {
                    ticks.paused.store(false, Ordering::Release);
                    // SAFETY: as above, balancing the pause if it overtook a main-thread resume.
                    unsafe { send::<_, ()>(link, sel!("setPaused:"), (false,)) };
                } else {
                    ticks.settle_after(IDLE_SETTLE_DELAY);
                }
            }
        }
        extern "C" fn dealloc(this: Id, _: Sel) {
            // SAFETY: from Arc::into_raw when the link was made, and given back once.
            drop(unsafe { Arc::from_raw(objc::ivar_get(this, STATE) as *const Ticks) });
            unsafe { send_super::<_, ()>(this, class!("NSObject"), sel!("dealloc"), ()) };
        }
        add_methods(ClassBuilder::new(c"CoffeeLinkTarget", class!("NSObject")).ivar_ptr(STATE), &[
            (c"tick:", tick as *const c_void, c"v@:@"),
            (c"dealloc", dealloc as *const c_void, c"v@:"),
        ]).register().0 as usize
    });
    Class(cls as Id)
}

/// The run loop every display link ticks on. A CADisplayLink on the main run loop, even paused,
/// makes AppKit hold mouse drags until the next refresh: they reach the app late,
/// and some are lost to coalescing.
static LINK_LOOP: crate::sys::StoppableLoop = crate::sys::StoppableLoop::new();

/// Ends the display-link thread of a build a hot update replaced, whose links are all invalidated: the
/// new build runs its own, so each update would otherwise leave one behind.
pub(crate) fn retire_link_thread() {
    LINK_LOOP.stop();
}

/// `LINK_LOOP`'s NSRunLoop, its thread started the first time.
fn link_run_loop() -> Id {
    static LOOP: OnceLock<usize> = OnceLock::new();
    *LOOP.get_or_init(|| {
        static READY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let caller = std::thread::current();
        std::thread::Builder::new()
            .name("coffee-display-link".into())
            .spawn(move || {
                crate::sys::set_thread_interactive();
                // SAFETY: documented messages on this thread's own run loop.
                let run_loop = unsafe {
                    let run_loop: Id = class!("NSRunLoop").send(sel!("currentRunLoop"), ());
                    let port: Id = class!("NSPort").send(sel!("port"), ());
                    let _: () = send(run_loop, sel!("addPort:forMode:"), (port, NSRunLoopCommonModes));
                    run_loop as usize
                };
                LINK_LOOP.run(|| {
                    READY.store(run_loop, Ordering::Release);
                    caller.unpark();
                    drop(caller);
                });
            })
            .expect("spawn display link thread");
        loop {
            let run_loop = READY.load(Ordering::Acquire);
            if run_loop != 0 {
                break run_loop;
            }
            std::thread::park();
        }
    }) as Id
}

pub fn view_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let cls = *CLASS.get_or_init(|| {
        extern "C" fn yes(_: Id, _: Sel) -> bool {
            true
        }
        extern "C" fn yes_for(_: Id, _: Sel, _: Id) -> bool {
            true
        }
        extern "C" fn make_backing_layer(_: Id, _: Sel) -> Id {
            unsafe { class!("CAMetalLayer").send(sel!("layer"), ()) }
        }
        extern "C" fn set_frame_size(this: Id, _: Sel, size: CGSize) {
            if let Some(window) = state(this).map(|s| s.index) {
                let _ = crate::task::try_with_cx(|cx| cx.finish_before_resize(window));
            }
            unsafe { send_super::<_, ()>(this, class!("NSView"), sel!("setFrameSize:"), (size,)) };
            if let Some(s) = state(this) {
                let window: Id = unsafe { send(this, sel!("window"), ()) };
                if window != NIL {
                    place_traffic_lights(window, s.traffic_lights);
                }
            }
            emit_resize(this);
        }
        extern "C" fn backing_changed(this: Id, sel: Sel) {
            unsafe { send_super::<_, ()>(this, class!("NSView"), sel, ()) };
            emit_resize(this);
        }
        extern "C" fn appearance_changed(this: Id, _: Sel) {
            unsafe { send_super::<_, ()>(this, class!("NSView"), sel!("viewDidChangeEffectiveAppearance"), ()) };
            emit(this, PlatformEvent::Appearance);
        }
        extern "C" fn dealloc(this: Id, _: Sel) {
            let p = objc::ivar_get(this, STATE) as *mut ViewState;
            if !p.is_null() {
                // SAFETY: created by Box::into_raw in PlatformWindow::open and not freed elsewhere.
                drop(unsafe { Box::from_raw(p) });
            }
            unsafe { send_super::<_, ()>(this, class!("NSView"), sel!("dealloc"), ()) };
        }
        #[inline(never)]
        fn button_down(this: Id, e: Id, button: MouseButton) {
            let clicks = if button == MouseButton::Middle {
                1
            } else {
                unsafe { send::<_, isize>(e, sel!("clickCount"), ()) as u32 }
            };
            emit_from(this, e, PlatformEvent::MouseDown { pos: pos_of(this, e), button, clicks, mods: mods_of(e) });
        }
        #[inline(never)]
        fn button_up(this: Id, e: Id, button: MouseButton) {
            emit_from(this, e, PlatformEvent::MouseUp { pos: pos_of(this, e), button, mods: mods_of(e) });
            cursor_later(this);
        }
        extern "C" fn mouse_down(this: Id, _: Sel, e: Id) {
            button_down(this, e, MouseButton::Left);
        }
        extern "C" fn mouse_up(this: Id, _: Sel, e: Id) {
            button_up(this, e, MouseButton::Left);
        }
        extern "C" fn right_down(this: Id, _: Sel, e: Id) {
            button_down(this, e, MouseButton::Right);
        }
        extern "C" fn right_up(this: Id, _: Sel, e: Id) {
            button_up(this, e, MouseButton::Right);
        }
        extern "C" fn mouse_moved(this: Id, _: Sel, e: Id) {
            deliver_from(this, e, PlatformEvent::MouseMove { pos: pos_of(this, e), mods: mods_of(e), dragging: false });
            cursor_later(this);
        }
        fn middle(e: Id) -> bool {
            unsafe { send::<_, isize>(e, sel!("buttonNumber"), ()) == 2 }
        }
        extern "C" fn other_down(this: Id, _: Sel, e: Id) {
            if middle(e) {
                button_down(this, e, MouseButton::Middle);
            }
        }
        extern "C" fn other_dragged(this: Id, sel: Sel, e: Id) {
            if middle(e) {
                mouse_dragged(this, sel, e);
            }
        }
        extern "C" fn other_up(this: Id, _: Sel, e: Id) {
            if middle(e) {
                button_up(this, e, MouseButton::Middle);
            } else {
                cursor_later(this);
            }
        }
        extern "C" fn apply_cursor(this: Id, _: Sel) {
            if let Some(s) = state(this) {
                set_cursor(s.cursor);
            }
        }
        extern "C" fn reset_cursor_rects(this: Id, _: Sel) {
            if let Some(s) = state(this).filter(|s| s.cursor != crate::style::Cursor::Arrow) {
                // SAFETY: the view asked by AppKit while it rebuilds the window's cursor rects, on the main thread.
                unsafe {
                    let visible: CGRect = send(this, sel!("visibleRect"), ());
                    let _: () = send(this, sel!("addCursorRect:cursor:"), (visible, cursor::ns_cursor(s.cursor)));
                }
            }
        }
        extern "C" fn tool_tip(this: Id, _: Sel, _view: Id, _tag: isize, point: CGPoint, _data: *mut c_void) -> Id {
            let tip = state(this)
                .and_then(|s| crate::task::try_with_cx(|cx| cx.tooltip_at(s.index, Point { x: point.x as f32, y: point.y as f32 })))
                .flatten();
            nsstring(tip.as_deref().unwrap_or(""))
        }
        #[inline(never)]
        extern "C" fn mouse_dragged(this: Id, _: Sel, e: Id) {
            deliver_from(this, e, PlatformEvent::MouseMove { pos: pos_of(this, e), mods: mods_of(e), dragging: true });
        }
        extern "C" fn mouse_exited(this: Id, _: Sel, e: Id) {
            emit_from(this, e, PlatformEvent::MouseExit);
        }
        extern "C" fn scroll_wheel(this: Id, _: Sel, e: Id) {
            let ev = unsafe {
                let dx: f64 = send(e, sel!("scrollingDeltaX"), ());
                let dy: f64 = send(e, sel!("scrollingDeltaY"), ());
                let precise: bool = send(e, sel!("hasPreciseScrollingDeltas"), ());
                let phase: usize = send(e, sel!("phase"), ());
                let momentum: usize = send(e, sel!("momentumPhase"), ());
                let time: f64 = send(e, sel!("timestamp"), ());
                PlatformEvent::Scroll {
                    pos: pos_of(this, e),
                    delta: Point { x: dx as f32, y: dy as f32 },
                    precise,
                    phase: phase_of(phase),
                    momentum: phase_of(momentum),
                    mods: mods_of(e),
                    time,
                    velocity: None,
                }
            };
            deliver_from(this, e, ev);
        }
        extern "C" fn magnify(this: Id, _: Sel, e: Id) {
            let ev = unsafe {
                let m: f64 = send(e, sel!("magnification"), ());
                let phase: usize = send(e, sel!("phase"), ());
                PlatformEvent::Magnify { pos: pos_of(this, e), delta: m as f32, phase: phase_of(phase) }
            };
            emit_from(this, e, ev);
        }
        extern "C" fn smart_magnify(this: Id, _: Sel, e: Id) {
            emit_from(this, e, PlatformEvent::SmartMagnify { pos: pos_of(this, e) });
        }
        extern "C" fn key_down(this: Id, _: Sel, e: Id) {
            if !native::holds_keys(this) {
                unsafe { send_super::<_, ()>(this, class!("NSView"), sel!("keyDown:"), (e,)) };
                return;
            }
            if textinput::key_down(this, e) {
                return;
            }
            let mods = mods_of(e);
            let name = key_name(e);
            if textinput::menu_may_take(textinput::is_active(this), &name, mods) {
                let chord = (mods != Mods::default()).then(|| crate::input::chord_string(&name, mods));
                // SAFETY: the view's window, on the main thread.
                let window: Id = unsafe { send(this, sel!("window"), ()) };
                if crate::menu::perform_shortcut(chord.as_deref().unwrap_or(&name), window, None) {
                    return;
                }
            }
            key(this, e, true, name, mods);
        }
        extern "C" fn perform_key_equivalent(this: Id, sel: Sel, e: Id) -> bool {
            let mods = mods_of(e);
            // SAFETY: as in keeps_chord, use the window's Coffee view even for a hosted view.
            let window: Id = unsafe { send(this, sel!("window"), ()) };
            let content: Id = unsafe { send(window, sel!("contentView"), ()) };
            let owned = state(coffee_view_in(content)).is_some_and(|s| !s.own_chords.is_empty())
                && keeps_chord(window, &crate::input::chord_string(&key_name(e), mods), false);
            let typing = || {
                let chars = unsafe { string_from(send(e, sel!("characters"), ())) };
                textinput::keeps_typing(this, &chars, mods)
            };
            if owned || (!mods.cmd && !mods.ctrl && textinput::is_active(this) && typing()) {
                key_down(this, sel, e);
                return true;
            }
            unsafe { send_super::<_, bool>(this, class!("NSView"), sel!("performKeyEquivalent:"), (e,)) }
        }
        extern "C" fn key_up(this: Id, _: Sel, e: Id) {
            if !native::holds_keys(this) {
                unsafe { send_super::<_, ()>(this, class!("NSView"), sel!("keyUp:"), (e,)) };
                return;
            }
            key(this, e, false, key_name(e), mods_of(e));
        }
        fn key(this: Id, e: Id, down: bool, key: String, mods: Mods) {
            let (text, repeat) = unsafe {
                let chars: Id = send(e, sel!("characters"), ());
                let repeat: bool = send(e, sel!("isARepeat"), ());
                (string_from(chars), repeat)
            };
            emit_from(this, e, PlatformEvent::Key { down, key, text: crate::input::typed_text(text), mods, repeat });
        }
        extern "C" fn flags_changed(this: Id, _: Sel, e: Id) {
            emit_from(this, e, PlatformEvent::ModsChanged(mods_of(e)));
        }
        extern "C" fn update_tracking_areas(this: Id, _: Sel) {
            unsafe {
                let areas: Id = send(this, sel!("trackingAreas"), ());
                let count: usize = send(areas, sel!("count"), ());
                let kept = (0..count).any(|i| {
                    let a: Id = send(areas, sel!("objectAtIndex:"), (i,));
                    send::<_, Id>(a, sel!("owner"), ()) == this
                });
                if !kept {
                    let options: usize = 0x01 | 0x02 | 0x80 | 0x200;
                    let area: Id = send(class!("NSTrackingArea").0, sel!("alloc"), ());
                    let area: Id = send(
                        area,
                        sel!("initWithRect:options:owner:userInfo:"),
                        (CGRect::default(), options, this, NIL),
                    );
                    let _: () = send(this, sel!("addTrackingArea:"), (area,));
                    let _: () = send(area, sel!("release"), ());
                }
                send_super::<_, ()>(this, class!("NSView"), sel!("updateTrackingAreas"), ());
            }
        }
        extern "C" fn dragging_entered(this: Id, _: Sel, info: Id) -> usize {
            emit(this, PlatformEvent::DragEntered { pos: drag_pos(this, info), paths: dragged_paths(info), mods: current_mods() });
            drag_operation(info)
        }
        extern "C" fn dragging_updated(this: Id, _: Sel, info: Id) -> usize {
            emit(this, PlatformEvent::DragOver { pos: drag_pos(this, info), mods: current_mods() });
            drag_operation(info)
        }
        extern "C" fn dragging_exited(this: Id, _: Sel, _info: Id) {
            emit(this, PlatformEvent::DragExited);
        }
        extern "C" fn dragging_ended(this: Id, _: Sel, _info: Id) {
            if !state(this).is_some_and(|s| s.drop_pending) {
                emit(this, PlatformEvent::DragExited);
            }
        }
        extern "C" fn perform_drag(this: Id, _: Sel, info: Id) -> bool {
            let (pos, mods) = (drag_pos(this, info), current_mods());
            let mut paths = dragged_paths(info);
            if paths.is_empty() {
                if receive_promises(this, info, pos, mods) {
                    return true;
                }
                paths = dropped_image(info);
            }
            if paths.is_empty() {
                return false;
            }
            emit(this, PlatformEvent::Drop { pos, paths, mods });
            true
        }
        extern "C" fn a11y_children(this: Id, _: Sel) -> Id {
            let Some(index) = state(this).map(|s| s.index) else { return NIL };
            crate::task::try_with_cx(|cx| crate::a11y::children(cx, index, this)).unwrap_or_else(|| {
                match state(this).and_then(|s| s.elements.as_ref().map(Strong::id)) {
                    Some(kept) => kept,
                    None => unsafe { class!("NSArray").send(sel!("array"), ()) },
                }
            })
        }
        extern "C" fn a11y_hit_test(this: Id, _: Sel, p: CGPoint) -> Id {
            match native::accessibility_hit(this, p) {
                NIL => {
                    let Some(index) = state(this).map(|s| s.index) else { return this };
                    let elements = crate::task::try_with_cx(|cx| crate::a11y::children(cx, index, this))
                        .or_else(|| state(this).and_then(|s| s.elements.as_ref().map(Strong::id)))
                        .unwrap_or(NIL);
                    // SAFETY: the NSArray just made, and its elements, on the main thread.
                    match unsafe { crate::a11y::hit_in(elements, p) } {
                        NIL => unsafe { send_super(this, class!("NSView"), sel!("accessibilityHitTest:"), (p,)) },
                        hit => hit,
                    }
                }
                hit => hit,
            }
        }
        extern "C" fn a11y_focused_element(this: Id, _: Sel) -> Id {
            let el = match state(this).map(|s| s.index) {
                Some(index) => crate::task::try_with_cx(|cx| crate::a11y::focused(cx, index, this))
                    .unwrap_or_else(|| crate::a11y::focused_while_busy(index)),
                None => NIL,
            };
            if el == NIL {
                // SAFETY: NSView's own answer, on the main thread.
                unsafe { send_super::<_, Id>(this, class!("NSView"), sel!("accessibilityFocusedUIElement"), ()) }
            } else {
                el
            }
        }
        extern "C" fn no(_: Id, _: Sel) -> bool {
            false
        }
        extern "C" fn group_role(_: Id, _: Sel) -> Id {
            nsstring("AXGroup")
        }
        let builder = add_methods(ClassBuilder::new(c"CoffeeView", class!("NSView")), &[
            (c"accessibilityChildren", a11y_children as *const c_void, c"@@:"),
            (c"accessibilityHitTest:", a11y_hit_test as *const c_void, c"@@:{CGPoint=dd}"),
            (c"accessibilityFocusedUIElement", a11y_focused_element as *const c_void, c"@@:"),
            (c"isAccessibilityElement", no as *const c_void, c"B@:"),
            (c"accessibilityRole", group_role as *const c_void, c"@@:"),
            (c"draggingEntered:", dragging_entered as *const c_void, c"Q@:@"),
            (c"draggingUpdated:", dragging_updated as *const c_void, c"Q@:@"),
            (c"draggingExited:", dragging_exited as *const c_void, c"v@:@"),
            (c"draggingEnded:", dragging_ended as *const c_void, c"v@:@"),
            (c"performDragOperation:", perform_drag as *const c_void, c"B@:@"),
        ]);
        add_methods(textinput::add_methods(builder).ivar_ptr(STATE), &[
            (c"mouseDown:", mouse_down as *const c_void, c"v@:@"),
            (c"mouseUp:", mouse_up as *const c_void, c"v@:@"),
            (c"rightMouseDown:", right_down as *const c_void, c"v@:@"),
            (c"rightMouseUp:", right_up as *const c_void, c"v@:@"),
            (c"otherMouseDown:", other_down as *const c_void, c"v@:@"),
            (c"otherMouseDragged:", other_dragged as *const c_void, c"v@:@"),
            (c"otherMouseUp:", other_up as *const c_void, c"v@:@"),
            (c"mouseMoved:", mouse_moved as *const c_void, c"v@:@"),
            (c"mouseDragged:", mouse_dragged as *const c_void, c"v@:@"),
            (c"rightMouseDragged:", mouse_dragged as *const c_void, c"v@:@"),
            (c"mouseExited:", mouse_exited as *const c_void, c"v@:@"),
            (c"scrollWheel:", scroll_wheel as *const c_void, c"v@:@"),
            (c"magnifyWithEvent:", magnify as *const c_void, c"v@:@"),
            (c"smartMagnifyWithEvent:", smart_magnify as *const c_void, c"v@:@"),
            (c"keyDown:", key_down as *const c_void, c"v@:@"),
            (c"performKeyEquivalent:", perform_key_equivalent as *const c_void, c"B@:@"),
            (c"keyUp:", key_up as *const c_void, c"v@:@"),
            (c"flagsChanged:", flags_changed as *const c_void, c"v@:@"),
            (c"updateTrackingAreas", update_tracking_areas as *const c_void, c"v@:"),
            (c"wantsUpdateLayer", yes as *const c_void, c"B@:"),
            (c"isFlipped", yes as *const c_void, c"B@:"),
            (c"acceptsFirstResponder", yes as *const c_void, c"B@:"),
            (c"needsPanelToBecomeKey", no as *const c_void, c"B@:"),
            (c"acceptsFirstMouse:", yes_for as *const c_void, c"B@:@"),
            (c"makeBackingLayer", make_backing_layer as *const c_void, c"@@:"),
            (c"setFrameSize:", set_frame_size as *const c_void, c"v@:{CGSize=dd}"),
            (c"viewDidChangeBackingProperties", backing_changed as *const c_void, c"v@:"),
            (c"viewDidMoveToWindow", backing_changed as *const c_void, c"v@:"),
            (c"viewDidChangeEffectiveAppearance", appearance_changed as *const c_void, c"v@:"),
            (c"coffeeApplyCursor", apply_cursor as *const c_void, c"v@:"),
            (c"resetCursorRects", reset_cursor_rects as *const c_void, c"v@:"),
            (c"view:stringForToolTip:point:userData:", tool_tip as *const c_void, c"@@:@q{CGPoint=dd}^v"),
            (c"dealloc", dealloc as *const c_void, c"v@:"),
        ]).register().0 as usize
    });
    Class(cls as Id)
}

/// Takes `window` off a list of windows waiting to come on screen; true if it was there.
fn forget_window(waiting: &mut Vec<(usize, bool)>, window: usize) -> bool {
    let before = waiting.len();
    waiting.retain(|&(w, _)| w != window);
    waiting.len() != before
}

thread_local! {
    /// The system colours read so far, for the light and the dark appearance.
    static SYSTEM_COLORS: std::cell::Cell<[Option<[f32; 3]>; 2]> = const { std::cell::Cell::new([None; 2]) };
    /// The accent colours read so far, for the light and the dark appearance.
    static ACCENT_COLORS: std::cell::Cell<[Option<[f32; 3]>; 2]> = const { std::cell::Cell::new([None; 2]) };
}

/// Forgets the system colours read so far: the appearance (or the accent colour) changed.
pub fn forget_system_colors() {
    SYSTEM_COLORS.with(|s| s.set([None; 2]));
    ACCENT_COLORS.with(|s| s.set([None; 2]));
}

/// Sets the whole app's appearance, as `NSApp.appearance`: "dark", "light", or "system" to follow
/// the system again. For `coffee appearance`, so both looks can be checked from the terminal.
pub fn set_app_appearance(look: &str) {
    // SAFETY: NSApp and NSAppearance class methods, on the main thread.
    unsafe {
        let name = match look {
            "dark" => Some("NSAppearanceNameDarkAqua"),
            "light" => Some("NSAppearanceNameAqua"),
            _ => None,
        };
        let appearance: Id = name.map_or(NIL, |name| class!("NSAppearance").send(sel!("appearanceNamed:"), (nsstring(name),)));
        let app = shared_app();
        let _: () = send(app, sel!("setAppearance:"), (appearance,));
    }
}

/// `coffee shot --composited`: the window as the window server composites it (materials, glass,
/// toolbar, corners and shadow edge included), with the app's own windows over it such as a
/// popover in a child window (never another app's), captured in-process: a process may always read its
/// own windows, so this needs no screen recording permission.
#[inline(never)]
pub fn shoot_window(number: isize, path: &str) -> String {
    type Capture = unsafe extern "C" fn(CGRect, *const c_void, u32) -> *const c_void;
    let Some(capture) = crate::sys::dyld::symbol(c"CGWindowListCreateImageFromArray") else {
        return "error: CoreGraphics has no CGWindowListCreateImageFromArray on this macOS\n".into();
    };
    // SAFETY: the symbol is CoreGraphics' CGWindowListCreateImageFromArray, with its C signature.
    let capture: Capture = unsafe { std::mem::transmute(capture) };
    // SAFETY: an NSWindow class method and NSArray/NSNumber reads, on the main thread.
    let ordered: Vec<isize> = unsafe {
        let numbers: Id = class!("NSWindow").send(sel!("windowNumbersWithOptions:"), (0usize,));
        let count: usize = if numbers == NIL { 0 } else { send(numbers, sel!("count"), ()) };
        let app = shared_app();
        let mut ordered = Vec::with_capacity(count);
        for i in 0..count {
            let value: Id = send(numbers, sel!("objectAtIndex:"), (i,));
            let n: isize = send(value, sel!("integerValue"), ());
            if send::<_, Id>(app, sel!("windowWithWindowNumber:"), (n,)) != NIL {
                ordered.push(n);
            }
        }
        ordered
    };
    let windows = at_and_above(&ordered, number);
    let list = crate::sys::cf::id_array(&windows);
    const BEST_RESOLUTION: u32 = 1 << 3;
    let null = CGRect::new(f64::INFINITY, f64::INFINITY, 0.0, 0.0);
    // SAFETY: a CF-returning create call; the image is released below.
    let image = unsafe { capture(null, list.ptr(), BEST_RESOLUTION) };
    if image.is_null() {
        return "error: the window server gave no image of this window\n".into();
    }
    // SAFETY: AppKit calls on the main thread; `image` is a live CGImage, released once wrapped.
    let written: bool = crate::sys::objc::autoreleasepool(|| unsafe {
        let rep: Id = send(class!("NSBitmapImageRep").0, sel!("alloc"), ());
        let rep: Id = send(rep, sel!("initWithCGImage:"), (image,));
        crate::sys::CFRelease(image);
        if rep == NIL {
            return false;
        }
        let dict: Id = class!("NSDictionary").send(sel!("dictionary"), ());
        let png: Id = send(rep, sel!("representationUsingType:properties:"), (4usize, dict));
        let ok = png != NIL && send::<_, bool>(png, sel!("writeToFile:atomically:"), (nsstring(path), true));
        let _: () = send(rep, sel!("release"), ());
        ok
    });
    if !written {
        return format!("error: can't write {path}\n");
    }
    use std::fmt::Write;
    let mut reply = String::with_capacity(path.len() + "wrote  (windows)\n".len() + 11 * windows.len());
    let _ = write!(reply, "wrote {path} (windows");
    for n in windows {
        let _ = write!(reply, " {n}");
    }
    reply.push_str(")\n");
    reply
}

/// Of the app's windows in front-to-back order, `ours` and those in front of it; just `ours` if
/// it isn't listed.
fn at_and_above(ordered: &[isize], ours: isize) -> Vec<u32> {
    match ordered.iter().position(|&n| n == ours) {
        Some(at) => ordered[..=at].iter().map(|&n| n as u32).collect(),
        None => vec![ours as u32],
    }
}
