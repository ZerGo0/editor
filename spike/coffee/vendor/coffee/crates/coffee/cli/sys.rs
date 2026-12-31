//! Every foreign function the CLI calls: FSEvents to watch sources, and a few libc calls.

use std::ffi::{c_char, c_int, c_void};
use std::path::Path;

type CFRef = *const c_void;
type Callback = extern "C" fn(stream: *const c_void, info: *mut c_void, count: usize, paths: *const *const c_char, flags: *const u32, ids: *const u64);

#[repr(C)]
struct StreamContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn FSEventStreamCreate(alloc: CFRef, cb: Callback, ctx: *mut StreamContext, paths: CFRef, since: u64, latency: f64, flags: u32) -> *mut c_void;
    fn FSEventStreamSetExclusionPaths(stream: *mut c_void, paths: CFRef) -> u8;
    fn FSEventStreamSetDispatchQueue(stream: *mut c_void, queue: *mut c_void);
    fn FSEventStreamStart(stream: *mut c_void) -> u8;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithBytes(alloc: CFRef, bytes: *const u8, len: isize, encoding: u32, external: u8) -> CFRef;
    fn CFArrayCreate(alloc: CFRef, values: *const CFRef, count: isize, callbacks: *const c_void) -> CFRef;
    static kCFTypeArrayCallBacks: c_void;
}

unsafe extern "C" {
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
    fn kill(pid: c_int, sig: c_int) -> c_int;
    fn isatty(fd: c_int) -> c_int;
    fn flock(fd: c_int, op: c_int) -> c_int;
}

/// Takes an exclusive lock on `file` without waiting; the OS drops it when the process exits.
pub fn try_lock(file: &std::fs::File) -> bool {
    use std::os::fd::AsRawFd;
    const LOCK_EX: c_int = 2;
    const LOCK_NB: c_int = 4;
    // SAFETY: the descriptor is open for as long as `file` lives.
    unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) == 0 }
}

const NO_DEFER: u32 = 0x02;
const FILE_EVENTS: u32 = 0x10;
const SINCE_NOW: u64 = u64::MAX;
const UTF8: u32 = 0x0800_0100;

fn cf_paths(paths: &[&Path]) -> CFRef {
    let strings: Vec<CFRef> = paths
        .iter()
        .map(|p| {
            let s = p.to_string_lossy();
            // SAFETY: the bytes are valid UTF-8 for the duration of the call; CF copies them.
            unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, UTF8, 0) }
        })
        .collect();
    // SAFETY: `strings` holds `len` CFStrings; the array retains them. Both are leaked on purpose:
    // the stream lives as long as the process.
    unsafe { CFArrayCreate(std::ptr::null(), strings.as_ptr(), strings.len() as isize, &kCFTypeArrayCallBacks) }
}

/// Calls `on_event(path)` on a background queue for every file change under `root`, except under
/// `exclude`, for the rest of the process.
pub fn watch(root: &Path, exclude: &[&Path], on_event: Box<dyn Fn(&str) + Send>) -> Result<(), String> {
    watch_with_latency(root, exclude, 0.005, on_event)
}

/// As `watch`, with the FSEvents batch interval in seconds.
pub fn watch_with_latency(root: &Path, exclude: &[&Path], latency: f64, on_event: Box<dyn Fn(&str) + Send>) -> Result<(), String> {
    extern "C" fn callback(_: *const c_void, info: *mut c_void, count: usize, paths: *const *const c_char, _: *const u32, _: *const u64) {
        // SAFETY: `info` is the leaked Box below; `paths` holds `count` C strings for this call.
        let f = unsafe { &*(info as *const Box<dyn Fn(&str) + Send>) };
        for i in 0..count {
            let p = unsafe { std::ffi::CStr::from_ptr(*paths.add(i)) };
            f(&p.to_string_lossy());
        }
    }
    let info = Box::into_raw(Box::new(on_event)) as *mut c_void;
    let mut ctx = StreamContext { version: 0, info, retain: std::ptr::null(), release: std::ptr::null(), copy_description: std::ptr::null() };
    // SAFETY: arguments follow FSEvents.h; the context is copied by FSEventStreamCreate.
    unsafe {
        let stream = FSEventStreamCreate(std::ptr::null(), callback, &mut ctx, cf_paths(&[root]), SINCE_NOW, latency, NO_DEFER | FILE_EVENTS);
        if stream.is_null() {
            return Err(format!("can't watch {}", root.display()));
        }
        if !exclude.is_empty() {
            FSEventStreamSetExclusionPaths(stream, cf_paths(exclude));
        }
        FSEventStreamSetDispatchQueue(stream, dispatch_queue_create(c"coffee.watch".as_ptr(), std::ptr::null()));
        if FSEventStreamStart(stream) == 0 {
            return Err(format!("can't start watching {}", root.display()));
        }
    }
    Ok(())
}

/// Sends `signal` to process `pid`. Returns false if it's already gone.
pub fn signal(pid: u32, signal: i32) -> bool {
    // SAFETY: kill has no memory effects.
    unsafe { kill(pid as c_int, signal) == 0 }
}

pub const SIGKILL: i32 = 9;

/// True if stdout is a terminal (so colors are welcome).
pub fn stdout_is_tty() -> bool {
    // SAFETY: isatty only inspects the descriptor.
    unsafe { isatty(1) == 1 }
}
