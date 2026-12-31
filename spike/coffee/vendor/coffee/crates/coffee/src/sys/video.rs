//! `coffee record PATH.mov`: a movie of a window as the window server composites it (glass, the
//! toolbar, traffic lights, AppKit views, and the app's own windows in front such as a popover),
//! which iOS has no counterpart for: there is no window server to composite another app's chrome
//! and no `CGWindowListCreateImageFromArray`. On iOS `Video::start` says so, and `coffee ios` takes
//! screenshots of the simulator instead. On macOS the movie is captured in-process with
//! CGWindowListCreateImageFromArray, which needs no screen recording permission for the app's own
//! windows, and encoded to H.264 with AVAssetWriter.
//!
//! Capture runs on a libdispatch worker and encoding on a second, never on the main thread, so the
//! app's frames go on as they would. Each frame is stamped with the time it was captured, so a
//! movie plays back at real speed even when the window server can't keep up with the rate asked
//! for, and the summary says what rate it managed. Reading a large window's pixels back can take
//! longer than a display frame, so a big window may record below the rate asked for. AVFoundation
//! is loaded when the first recording starts, so apps that never record don't pay for it at launch.
//!
//! ScreenCaptureKit isn't used: on macOS 27 the window server swaps the captured window's traffic
//! lights for a "shared" badge, so its frames aren't what the user sees.

#[cfg(target_os = "macos")]
use super::cf::{id_array, number_i64, Cf, CfArray, CfDict, CFTypeRef};
#[cfg(target_os = "macos")]
use super::dispatch::Semaphore;
#[cfg(target_os = "macos")]
use super::objc::{autoreleasepool, send, Id, Sel, Strong, NIL};
#[cfg(target_os = "macos")]
use super::{nsstring, string_from, CGRect};
#[cfg(target_os = "macos")]
use std::ffi::{c_void, CStr};
#[cfg(target_os = "macos")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "macos")]
use std::sync::{Arc, Mutex};
#[cfg(target_os = "macos")]
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
/// One lookup and error path for every signature, including the writer's NSString globals.
#[inline(never)]
fn resolve(names: &[&CStr], addresses: &mut [usize]) -> Result<(), String> {
    for (&name, slot) in names.iter().zip(addresses) {
        *slot = super::dyld::symbol(name).ok_or_else(|| format!("no {} on this macOS", name.to_string_lossy()))?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
macro_rules! recording_api {
    ($($field:ident: $signature:ty = $name:literal,)+) => {
        #[allow(clippy::type_complexity)]
        struct Fns {
            $($field: $signature,)+
            srgb: CFTypeRef,
            key_number: CFTypeRef,
            key_pid: CFTypeRef,
            key_bounds: CFTypeRef,
        }

        fn load_api() -> Result<Fns, String> {
            super::dyld::open("/System/Library/Frameworks/AVFoundation.framework/AVFoundation")?;
            static NAMES: &[&CStr] = &[
                c"kCGColorSpaceSRGB", c"CGColorSpaceCreateWithName", $($name,)+
                c"kCGWindowNumber", c"kCGWindowOwnerPID", c"kCGWindowBounds",
            ];
            let mut addresses = [0; NAMES.len()];
            resolve(NAMES, &mut addresses)?;
            let [srgb, create_space, $($field,)+ key_number, key_pid, key_bounds] = addresses;
            // SAFETY: the functions have the C signatures below, the four constants are globals
            // holding CFStringRefs, and the created color space is kept for the process's life.
            unsafe {
                let create: unsafe extern "C" fn(CFTypeRef) -> CFTypeRef = std::mem::transmute(create_space);
                Ok(Fns {
                    $($field: std::mem::transmute::<usize, $signature>($field),)+
                    srgb: create(*(srgb as *const CFTypeRef)),
                    key_number: *(key_number as *const CFTypeRef),
                    key_pid: *(key_pid as *const CFTypeRef),
                    key_bounds: *(key_bounds as *const CFTypeRef),
                })
            }
        }
    };
}

#[cfg(target_os = "macos")]
recording_api! {
    copy_window_info: unsafe extern "C" fn(u32, u32) -> CFTypeRef = c"CGWindowListCopyWindowInfo",
    create_image: unsafe extern "C" fn(CGRect, CFTypeRef, u32) -> CFTypeRef = c"CGWindowListCreateImageFromArray",
    rect_from_dict: unsafe extern "C" fn(CFTypeRef, *mut CGRect) -> bool = c"CGRectMakeWithDictionaryRepresentation",
    image_width: unsafe extern "C" fn(CFTypeRef) -> usize = c"CGImageGetWidth",
    image_height: unsafe extern "C" fn(CFTypeRef) -> usize = c"CGImageGetHeight",
    data_provider: unsafe extern "C" fn(CFTypeRef) -> CFTypeRef = c"CGImageGetDataProvider",
    copy_data: unsafe extern "C" fn(CFTypeRef) -> CFTypeRef = c"CGDataProviderCopyData",
    provider_with_data: unsafe extern "C" fn(CFTypeRef) -> CFTypeRef = c"CGDataProviderCreateWithCFData",
    bits_per_component: unsafe extern "C" fn(CFTypeRef) -> usize = c"CGImageGetBitsPerComponent",
    bits_per_pixel: unsafe extern "C" fn(CFTypeRef) -> usize = c"CGImageGetBitsPerPixel",
    image_bytes_per_row: unsafe extern "C" fn(CFTypeRef) -> usize = c"CGImageGetBytesPerRow",
    color_space: unsafe extern "C" fn(CFTypeRef) -> CFTypeRef = c"CGImageGetColorSpace",
    bitmap_info: unsafe extern "C" fn(CFTypeRef) -> u32 = c"CGImageGetBitmapInfo",
    image_create: unsafe extern "C" fn(usize, usize, usize, usize, usize, CFTypeRef, u32, CFTypeRef, *const f64, bool, i32) -> CFTypeRef = c"CGImageCreate",
    pool_buffer: unsafe extern "C" fn(CFTypeRef, CFTypeRef, *mut CFTypeRef) -> i32 = c"CVPixelBufferPoolCreatePixelBuffer",
    lock: unsafe extern "C" fn(CFTypeRef, u64) -> i32 = c"CVPixelBufferLockBaseAddress",
    unlock: unsafe extern "C" fn(CFTypeRef, u64) -> i32 = c"CVPixelBufferUnlockBaseAddress",
    base: unsafe extern "C" fn(CFTypeRef) -> *mut c_void = c"CVPixelBufferGetBaseAddress",
    bytes_per_row: unsafe extern "C" fn(CFTypeRef) -> usize = c"CVPixelBufferGetBytesPerRow",
    bitmap: unsafe extern "C" fn(*mut c_void, usize, usize, usize, usize, CFTypeRef, u32) -> CFTypeRef = c"CGBitmapContextCreate",
    draw: unsafe extern "C" fn(CFTypeRef, CGRect, CFTypeRef) = c"CGContextDrawImage",
}

// SAFETY: function pointers and immutable CF constants (strings, a color space), usable on any thread.
#[cfg(target_os = "macos")]
unsafe impl Send for Fns {}
// SAFETY: as above.
#[cfg(target_os = "macos")]
unsafe impl Sync for Fns {}

#[cfg(target_os = "macos")]
fn fns() -> Result<&'static Fns, String> {
    static FNS: std::sync::OnceLock<Result<Fns, String>> = std::sync::OnceLock::new();
    FNS.get_or_init(load_api).as_ref().map_err(Clone::clone)
}

/// `CMTime`, CoreMedia's rational timestamp.
#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

/// Timestamps count in these units per second.
#[cfg(target_os = "macos")]
const TIMESCALE: i32 = 60_000;

#[cfg(target_os = "macos")]
impl CMTime {
    fn at(secs: f64) -> CMTime {
        CMTime { value: (secs * TIMESCALE as f64).round() as i64, timescale: TIMESCALE, flags: 1, epoch: 0 }
    }
}

/// What a recording is asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub path: String,
    pub fps: f64,
    /// Stops by itself after this long; without it, at `coffee record stop`.
    pub seconds: Option<f64>,
}

impl Options {
    /// Reads `PATH.mov [--seconds N] [--fps N]`; the path must end in .mov or .mp4.
    pub fn parse(args: &[&str]) -> Result<Options, String> {
        let usage = "usage: record PATH.mov|PATH.mp4 [--seconds N] [--fps N]";
        let path = args.first().filter(|p| is_movie(p)).ok_or(usage)?;
        let mut o = Options { path: path.to_string(), fps: 60.0, seconds: None };
        let mut rest = args[1..].iter();
        while let Some(flag) = rest.next() {
            let value: f64 = rest.next().and_then(|v| v.parse().ok()).filter(|v: &f64| *v > 0.0).ok_or_else(|| format!("{flag} needs a number above 0; {usage}"))?;
            match *flag {
                "--fps" => o.fps = value.min(120.0),
                "--seconds" => o.seconds = Some(value),
                _ => return Err(format!("unknown {flag}; {usage}")),
            }
        }
        Ok(o)
    }
}

/// Whether a `coffee record` path names a movie rather than an input recording.
pub fn is_movie(path: &str) -> bool {
    path.ends_with(".mov") || path.ends_with(".mp4")
}

/// Of the windows on screen front to back as (number, owner pid), the ones to composite for
/// window `target`: it and the windows of process `pid` in front of it (a popover, a menu), never
/// another process's. Empty if `target` isn't on screen.
#[cfg(target_os = "macos")]
fn composite_list(on_screen: &[(u32, i64)], pid: i64, target: u32) -> Vec<u32> {
    match on_screen.iter().position(|&(n, _)| n == target) {
        Some(at) => on_screen[..=at].iter().filter(|&&(n, p)| p == pid || n == target).map(|&(n, _)| n).collect(),
        None => Vec::new(),
    }
}

/// The next capture tick after `elapsed` seconds at `fps`, as (tick number, its time), and how
/// many ticks were skipped since `last` because a capture ran long.
#[cfg(target_os = "macos")]
fn next_tick(last: u64, elapsed: f64, fps: f64) -> (u64, f64, u64) {
    let due = last + 1;
    if due as f64 / fps >= elapsed {
        return (due, due as f64 / fps, 0);
    }
    let tick = (elapsed * fps).floor() as u64 + 1;
    (tick, tick as f64 / fps, tick - due)
}

/// Whether a CGImage's pixels are laid out as the movie's buffers are: 32-bit BGRA (alpha or
/// padding first, little-endian words).
#[cfg(target_os = "macos")]
fn is_bgra(bits_per_pixel: usize, info: u32) -> bool {
    const ALPHA_MASK: u32 = 0x1f;
    const ORDER_MASK: u32 = 0x7000;
    const ORDER_32_LITTLE: u32 = 2 << 12;
    bits_per_pixel == 32 && info & ORDER_MASK == ORDER_32_LITTLE && matches!(info & ALPHA_MASK, 2 | 4 | 6)
}

/// Rounds a movie dimension down to even, as H.264's 4:2:0 needs.
#[cfg(target_os = "macos")]
fn even(n: usize) -> usize {
    n & !1
}

#[cfg(target_os = "macos")]
struct Shared {
    stop: AtomicBool,
    done: Semaphore,
    result: Mutex<Option<String>>,
}

/// A movie being recorded; [`Video::stop`] finishes the file.
#[cfg(target_os = "macos")]
pub struct Video {
    shared: Arc<Shared>,
    pub path: String,
}

/// The writer, its input and adaptor, handed to the capture worker.
#[cfg(target_os = "macos")]
struct Writer {
    writer: Strong,
    input: Strong,
    adaptor: Strong,
}

// SAFETY: AVAssetWriter and its input may be used from any one thread at a time; after `start`
// hands them over, only the capture worker touches them.
#[cfg(target_os = "macos")]
unsafe impl Send for Writer {}

#[cfg(target_os = "macos")]
impl Video {
    /// Starts recording the window with window server number `window` per `o`. Errors if
    /// AVFoundation, the capture call or the writer refuse.
    pub fn start(window: u32, o: &Options) -> Result<Video, String> {
        let f = fns()?;
        let pid = std::process::id() as i64;
        let (list, bounds) = own_windows(f, pid, window).ok_or("the window isn't on screen")?;
        let image = capture(f, &list, bounds).ok_or("the window server gave no image of this window")?;
        // SAFETY: a live CGImage.
        let (w, h) = unsafe { (even((f.image_width)(image.ptr())), even((f.image_height)(image.ptr()))) };
        if w == 0 || h == 0 {
            return Err("the window is too small to record".into());
        }
        let writer = autoreleasepool(|| writer(&o.path, w, h, o.fps))?;
        let shared = Arc::new(Shared { stop: AtomicBool::new(false), done: Semaphore::new(0), result: Mutex::new(None) });
        let (s, o2) = (shared.clone(), o.clone());
        super::dispatch(super::background_queue(), move || {
            let summary = record(f, writer, window, bounds.size, (w, h), &o2, &s.stop);
            *s.result.lock().unwrap() = Some(summary);
            s.done.signal();
        });
        Ok(Video { shared, path: o.path.clone() })
    }

    /// Whether it stopped by itself (its seconds ran out, or the writer failed).
    pub fn finished(&self) -> bool {
        self.shared.result.lock().unwrap().is_some()
    }

    /// Stops recording, waits for the file to be finished, and says what it holds.
    pub fn stop(self) -> String {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.done.wait();
        self.shared.result.lock().unwrap().take().unwrap_or_default()
    }
}

/// `Video` where the macOS window server isn't: there is nothing to record with there, so `start` explains what to do instead and
/// `stop` has nothing to finish. The type exists so `inspect`'s `record` commands compile and answer
/// the same shape on both platforms.
#[cfg(not(target_os = "macos"))]
pub struct Video {
    pub path: String,
}

#[cfg(not(target_os = "macos"))]
impl Video {
    /// Always an error on iOS: the window-server capture this records from is macOS only.
    pub fn start(_window: u32, o: &Options) -> Result<Video, String> {
        Err(format!(
            "can't record {} on iOS: a movie is captured from the macOS window server (CGWindowListCreateImageFromArray), which iOS doesn't have\n  = help: take a screenshot with `coffee ios shot` instead",
            o.path
        ))
    }

    /// Never true: an iOS recording never starts, so it never finishes by itself.
    pub fn finished(&self) -> bool {
        false
    }

    /// Nothing to stop or finish on iOS.
    pub fn stop(self) -> String {
        String::new()
    }
}

/// The windows to composite for `target` and its bounds (global points from the main display's
/// top-left), if it's on screen.
#[cfg(target_os = "macos")]
fn own_windows(f: &Fns, pid: i64, target: u32) -> Option<(Cf, CGRect)> {
    const ON_SCREEN_ONLY: u32 = 1;
    // SAFETY: a CF-returning copy call; owned below.
    let info = CfArray::from(unsafe { Cf::own((f.copy_window_info)(ON_SCREEN_ONLY, 0)) }?)?;
    let mut on_screen = Vec::with_capacity(info.len());
    let mut bounds = None;
    for i in 0..info.len() {
        let Some(d) = CfDict::from(info.get(i)) else { continue };
        // SAFETY: the keys are CoreGraphics' CFString constants.
        let (number, owner) = unsafe { (d.get_raw(f.key_number), d.get_raw(f.key_pid)) };
        let (Some(n), Some(p)) = (number.as_ref().and_then(number_i64), owner.as_ref().and_then(number_i64)) else { continue };
        if n as u32 == target {
            let mut r = CGRect::default();
            // SAFETY: the bounds value is a CGRect dictionary; `r` is written on success.
            if let Some(b) = unsafe { d.get_raw(f.key_bounds) }
                && unsafe { (f.rect_from_dict)(b.ptr(), &mut r) }
            {
                bounds = Some(r);
            }
        }
        on_screen.push((n as u32, p));
    }
    let list = composite_list(&on_screen, pid, target);
    Some((id_array(&list), bounds?))
}

/// The windows in `list` composited by the window server, cut to `rect`, at backing scale.
#[cfg(target_os = "macos")]
fn capture(f: &Fns, list: &Cf, rect: CGRect) -> Option<Cf> {
    const BEST_RESOLUTION: u32 = 1 << 3;
    // SAFETY: a CF-returning create call, owned below.
    unsafe { Cf::own((f.create_image)(rect, list.ptr(), BEST_RESOLUTION)) }
}

/// `image` again over `bytes`, the copy of its pixels, so drawing it reads plain memory.
#[cfg(target_os = "macos")]
fn realized(f: &Fns, image: &Cf, bytes: &Cf) -> Option<Cf> {
    let i = image.ptr();
    // SAFETY: CoreGraphics getters on a live image and create calls whose results are owned.
    unsafe {
        let provider = Cf::own((f.provider_with_data)(bytes.ptr()))?;
        Cf::own((f.image_create)(
            (f.image_width)(i),
            (f.image_height)(i),
            (f.bits_per_component)(i),
            (f.bits_per_pixel)(i),
            (f.image_bytes_per_row)(i),
            (f.color_space)(i),
            (f.bitmap_info)(i),
            provider.ptr(),
            std::ptr::null(),
            false,
            0,
        ))
    }
}

/// An autoreleased NSDictionary, reading both arrays directly from the writer's stack.
/// Use the shared selector cache for setup and teardown, keeping dedicated slots for the
/// messages sent on every frame. All four settings dictionaries take this same path.
#[cfg(target_os = "macos")]
#[inline(never)]
fn dict(keys: &[Id], values: &[Id]) -> Id {
    assert_eq!(keys.len(), values.len());
    // SAFETY: two arrays of `count` live objects.
    unsafe { class!("NSDictionary").send(Sel::named("dictionaryWithObjects:forKeys:count:"), (values.as_ptr(), keys.as_ptr(), keys.len())) }
}

#[cfg(target_os = "macos")]
#[inline(never)]
fn number(n: f64) -> Id {
    let class = class!("NSNumber");
    // SAFETY: NSNumber class methods; whole numbers as integers, as CoreVideo reads its keys.
    unsafe {
        if n.fract() == 0.0 { class.send(Sel::named("numberWithLongLong:"), (n as i64,)) } else { class.send(Sel::named("numberWithDouble:"), (n,)) }
    }
}

#[cfg(target_os = "macos")]
fn failure(what: &str, path: &str, e: Id) -> String {
    // SAFETY: an NSError's description.
    let reason = if e == NIL { "unknown error".into() } else { string_from(unsafe { send(e, Sel::named("localizedDescription"), ()) }) };
    format!("{what}{path}: {reason}")
}

#[cfg(target_os = "macos")]
#[inline(never)]
fn writer_error(writer: &Strong, what: &str, path: &str) -> String {
    // SAFETY: a getter on the live AVAssetWriter.
    failure(what, path, unsafe { send(writer.id(), Sel::named("error"), ()) })
}

/// An AVAssetWriter writing an H.264 movie of `w` x `h` pixels to `path`, started.
#[cfg(target_os = "macos")]
#[cold]
fn writer(path: &str, w: usize, h: usize, fps: f64) -> Result<Writer, String> {
    let mp4 = path.ends_with(".mp4");
    let _ = std::fs::remove_file(path);
    // SAFETY: AVFoundation calls with live arguments, in an autorelease pool; the objects kept are retained.
    unsafe {
        let url: Id = class!("NSURL").send(Sel::named("fileURLWithPath:"), (nsstring(path),));
        let mut kind = [0];
        resolve(&[if mp4 { c"AVFileTypeMPEG4" } else { c"AVFileTypeQuickTimeMovie" }], &mut kind)?;
        let kind = *(kind[0] as *const Id);
        let mut err: Id = NIL;
        let writer: Id = send(class!("AVAssetWriter").0, Sel::named("alloc"), ());
        let writer: Id = send(writer, Sel::named("initWithURL:fileType:error:"), (url, kind, &mut err as *mut Id));
        if writer == NIL {
            return Err(failure("can't write ", path, err));
        }
        let writer = Strong::own(writer);
        static NAMES: &[&CStr] = &[
            c"AVVideoAverageBitRateKey", c"AVVideoExpectedSourceFrameRateKey",
            c"AVVideoCodecKey", c"AVVideoCodecTypeH264", c"AVVideoWidthKey", c"AVVideoHeightKey",
            c"AVVideoCompressionPropertiesKey", c"AVMediaTypeVideo", c"kCVPixelBufferPixelFormatTypeKey",
            c"kCVPixelBufferWidthKey", c"kCVPixelBufferHeightKey", c"kCVPixelBufferIOSurfacePropertiesKey",
            c"kCVPixelBufferCGBitmapContextCompatibilityKey",
        ];
        let mut globals = [0; NAMES.len()];
        resolve(NAMES, &mut globals)?;
        let [rate, frame_rate, codec, h264, width, height, props, video, format, pw, ph, surface, compatible] =
            globals.map(|addr| *(addr as *const Id));
        let bits = (w * h) as f64 * fps.min(60.0) * 0.1;
        let (w, h) = (number(w as f64), number(h as f64));
        let compression = dict(&[rate, frame_rate], &[number(bits), number(fps)]);
        let settings = dict(&[codec, width, height, props], &[h264, w, h, compression]);
        let input: Id = class!("AVAssetWriterInput").send(Sel::named("assetWriterInputWithMediaType:outputSettings:"), (video, settings));
        let _: () = send(input, Sel::named("setExpectsMediaDataInRealTime:"), (true,));
        const BGRA: f64 = 0x4247_5241 as f64;
        let attrs = dict(&[format, pw, ph, surface, compatible], &[number(BGRA), w, h, dict(&[], &[]), number(1.0)]);
        let adaptor: Id = class!("AVAssetWriterInputPixelBufferAdaptor")
            .send(Sel::named("assetWriterInputPixelBufferAdaptorWithAssetWriterInput:sourcePixelBufferAttributes:"), (input, attrs));
        if !send::<_, bool>(writer.id(), Sel::named("canAddInput:"), (input,)) {
            return Err("AVAssetWriter won't take an H.264 input of this size".into());
        }
        let _: () = send(writer.id(), Sel::named("addInput:"), (input,));
        if !send::<_, bool>(writer.id(), Sel::named("startWriting"), ()) {
            return Err(writer_error(&writer, "can't start writing ", path));
        }
        let _: () = send(writer.id(), Sel::named("startSessionAtSourceTime:"), (CMTime::at(0.0),));
        Ok(Writer { writer, input: Strong::retain(input), adaptor: Strong::retain(adaptor) })
    }
}

/// A captured frame on its way to the encoder: the window server's image, a copy of its bytes,
/// and when it was taken, in seconds from the start.
#[cfg(target_os = "macos")]
struct Frame(Cf, Cf, f64);

// SAFETY: a CGImage and a CFData are immutable once made, and CF retains are atomic.
#[cfg(target_os = "macos")]
unsafe impl Send for Frame {}

/// The capture loop, on a worker: a frame per tick until `stop` or the seconds run out, handed to
/// a second worker that encodes, so a capture and the previous frame's encoding overlap; then the
/// file is finished. Returns the summary `coffee record stop` prints.
#[cfg(target_os = "macos")]
fn record(f: &'static Fns, w: Writer, window: u32, size: super::CGSize, (pw, ph): (usize, usize), o: &Options, stop: &AtomicBool) -> String {
    let pid = std::process::id() as i64;
    let start = Instant::now();
    let (mut tick, mut late, mut behind, mut gone) = (0u64, 0u64, 0u64, 0u64);
    let mut costs: Vec<f64> = Vec::new();
    let (frames_in, frames_out) = std::sync::mpsc::sync_channel::<Frame>(3);
    let (result_in, result_out) = std::sync::mpsc::channel();
    super::dispatch(super::background_queue(), move || {
        let mut encoded = (0u64, 0u64, None);
        for frame in frames_out {
            if encoded.2.is_none() {
                autoreleasepool(|| encode(f, &w, frame, (pw, ph), &mut encoded));
            }
        }
        let finished = finish(&w);
        let _ = result_in.send((encoded, finished));
    });
    loop {
        let at = start.elapsed().as_secs_f64();
        if stop.load(Ordering::Relaxed) || o.seconds.is_some_and(|s| at >= s) {
            break;
        }
        let taken = autoreleasepool(|| {
            let t0 = Instant::now();
            let (list, bounds) = own_windows(f, pid, window)?;
            let image = capture(f, &list, CGRect { origin: bounds.origin, size })?;
            // SAFETY: a getter on a live image and a copy that's owned.
            let bytes = unsafe { Cf::own((f.copy_data)((f.data_provider)(image.ptr()))) }?;
            costs.push(t0.elapsed().as_secs_f64() * 1000.0);
            Some(Frame(image, bytes, t0.duration_since(start).as_secs_f64()))
        });
        match taken.map(|frame| frames_in.try_send(frame)) {
            None => gone += 1,
            Some(Err(std::sync::mpsc::TrySendError::Full(_))) => behind += 1,
            Some(Err(std::sync::mpsc::TrySendError::Disconnected(_))) => break,
            Some(Ok(())) => {}
        }
        let (next, next_at, skipped) = next_tick(tick, start.elapsed().as_secs_f64(), o.fps);
        tick = next;
        late += skipped;
        let wait = next_at - start.elapsed().as_secs_f64();
        if wait > 0.0 {
            std::thread::sleep(Duration::from_secs_f64(wait));
        }
    }
    let seconds = start.elapsed().as_secs_f64();
    drop(frames_in);
    let ((frames, dropped, error), finished) = result_out.recv().unwrap_or_else(|_| ((0, 0, Some("the encoder stopped".into())), Ok(())));
    costs.sort_by(f64::total_cmp);
    let pct = |p: f64| costs.get(((costs.len() as f64 - 1.0) * p).round() as usize).copied().unwrap_or(0.0);
    let mut out = match (error, finished) {
        (Some(e), _) | (None, Err(e)) => format!("error: {e}; "),
        (None, Ok(())) => String::new(),
    };
    use std::fmt::Write as _;
    let _ = write!(out,
        "wrote {}: {frames} frames over {seconds:.1} s, {:.1} fps of {} asked, {pw}x{ph} H.264; a capture took {:.1} ms (median), {:.1} ms (p90)",
        o.path,
        frames as f64 / seconds.max(0.001),
        o.fps,
        pct(0.5),
        pct(0.9),
    );
    if late > 0 {
        let _ = write!(out, "; {late} ticks missed while a capture ran long");
    }
    if behind + dropped > 0 {
        let _ = write!(out, "; {} frames dropped with the encoder behind", behind + dropped);
    }
    if gone > 0 {
        let _ = write!(out, "; {gone} ticks with the window off screen");
    }
    out + "\n"
}

/// Writes one captured frame into a pixel buffer from the writer's pool and appends it, counting
/// it in `done` as (appended, dropped, error).
#[cfg(target_os = "macos")]
fn encode(f: &Fns, w: &Writer, Frame(image, bytes, at): Frame, (pw, ph): (usize, usize), done: &mut (u64, u64, Option<String>)) {
    // SAFETY: a getter on the live adaptor, inside this frame's autorelease pool.
    let pool: CFTypeRef = unsafe { send::<_, Id>(w.adaptor.id(), sel!("pixelBufferPool"), ()) } as CFTypeRef;
    let mut buffer: CFTypeRef = std::ptr::null();
    // SAFETY: a live pool; the buffer is created +1 and released below.
    if pool.is_null() || unsafe { (f.pool_buffer)(std::ptr::null(), pool, &mut buffer) } != 0 || buffer.is_null() {
        done.2 = Some("the writer's pixel buffer pool gave no buffer".to_string());
        return;
    }
    // SAFETY: the buffer is locked while its pixels are written, through a bitmap context over its
    // own memory that's released before the unlock, or by copying rows that fit.
    unsafe {
        (f.lock)(buffer, 0);
        let (base, row) = ((f.base)(buffer) as *mut u8, (f.bytes_per_row)(buffer));
        let i = image.ptr();
        let (iw, ih, irow) = ((f.image_width)(i), (f.image_height)(i), (f.image_bytes_per_row)(i));
        let src = super::cf::data_bytes(&bytes);
        if is_bgra((f.bits_per_pixel)(i), (f.bitmap_info)(i)) && iw >= pw && ih >= ph && src.len() >= irow * ph {
            for y in 0..ph {
                std::ptr::copy_nonoverlapping(src.as_ptr().add(y * irow), base.add(y * row), pw * 4);
            }
        } else if let Some(plain) = realized(f, &image, &bytes) {
            const PREMULTIPLIED_FIRST_32_LITTLE: u32 = 2 | (2 << 12);
            let ctx = (f.bitmap)(base.cast(), pw, ph, 8, row, f.srgb, PREMULTIPLIED_FIRST_32_LITTLE);
            if !ctx.is_null() {
                (f.draw)(ctx, CGRect::new(0.0, 0.0, pw as f64, ph as f64), plain.ptr());
                super::CFRelease(ctx);
            }
        }
        (f.unlock)(buffer, 0);
    }
    let pts = CMTime::at(at);
    // SAFETY: AVFoundation calls on objects only this worker uses; the buffer is released after.
    unsafe {
        if send::<_, bool>(w.input.id(), sel!("isReadyForMoreMediaData"), ()) {
            if send::<_, bool>(w.adaptor.id(), sel!("appendPixelBuffer:withPresentationTime:"), (buffer as Id, pts)) {
                done.0 += 1;
            } else {
                done.2 = Some(writer_error(&w.writer, "the writer failed", ""));
            }
        } else {
            done.1 += 1;
        }
        super::CFRelease(buffer);
    }
}

/// Ends the movie and waits until the file is complete.
#[cfg(target_os = "macos")]
#[cold]
fn finish(w: &Writer) -> Result<(), String> {
    let done = Arc::new(Semaphore::new(0));
    let d = done.clone();
    let callback = super::block::Callback::new(move |_| d.signal());
    let block = callback.block();
    // SAFETY: AVFoundation calls on objects this worker owns; the block is copied by the writer.
    unsafe {
        let _: () = send(w.input.id(), Sel::named("markAsFinished"), ());
        let _: () = send(w.writer.id(), Sel::named("finishWritingWithCompletionHandler:"), (block.as_ptr(),));
    }
    done.wait();
    const COMPLETED: isize = 2;
    // SAFETY: plain reads of the finished writer.
    match unsafe { send::<_, isize>(w.writer.id(), Sel::named("status"), ()) } {
        COMPLETED => Ok(()),
        _ => Err(writer_error(&w.writer, "the movie didn't finish", "")),
    }
}
