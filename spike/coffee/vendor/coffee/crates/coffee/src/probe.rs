//! Measurement hook for timing a launch and its frames from outside the process. Inert unless the process
//! runs with `COFFEE_PROBE=1`; when off, every hook is one cached bool check.
//!
//! - Prints `COFFEE_MARK <name> <epoch s> <footprint MB> <peak footprint MB>` at launch milestones
//!   (main, NSApplication created, will-finish-launching, GPU ready, setup done, first frame,
//!   flushed to the screen, did-finish-launching).
//! - Prints `COFFEE_FRAME_COMMIT <n> <epoch s> <instances>` for the first 30 committed frames and
//!   `COFFEE_FIRST_FRAME_GPU_DONE <epoch s>` when the first one finishes on the GPU, so a launcher
//!   on the same wall clock can time launch to first frame, and
//!   `COFFEE_FRAME_TIME <n> <render> <layout> <paint> <encode>` (ms) for the first 30 frames drawn.
//! - `COFFEE_PROBE_SCROLL=key,px_per_s,secs,settle` and `COFFEE_PROBE_OUT=file`: `settle` seconds
//!   after the first frame, sets the scroll container with `.key(key)` to `t × px_per_s` every
//!   display-link frame (a non-animated `cx.scroll_to`), for `secs`
//!   seconds. Each of
//!   those frames is recorded from the display-link callback to command-buffer commit: main-thread
//!   CPU, wall time, main-thread allocations, and CPU before `Gpu::draw`. Then it writes the
//!   samples to the file, `coffee perf`'s report to `file.perf`, and exits. With
//!   `COFFEE_PROBE_RENDER=1` each of those frames also re-renders the window's root view.
//! - `COFFEE_PROBE_IDLE=file`: after `COFFEE_PROBE_IDLE_SETTLE` s (default 10), counts display-link
//!   callbacks, committed frames, and process CPU over `COFFEE_PROBE_IDLE_SECS` s (default 30) from
//!   a background thread, and writes them to the file.
//! - `COFFEE_PROBE_WHY=1`: each frame a window starts prints `COFFEE_WHY <epoch s> <window>
//!   <places>`, every distinct source line that asked for it since its last frame (an app's
//!   `next_frame`, `update` or `refresh_windows`, or the framework's own: images landed, a hover
//!   repaint, a scroll moving), up to eight, `-` for a frame nothing asked for (drawn from an
//!   input event or a resize).
//! - `MAIN_ALLOCS`: a `#[global_allocator]` of the app's own can add main-thread allocations here.

use std::cell::{Cell, RefCell};
use std::fmt::Write;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub use crate::sys::clock::is_main_thread;

/// Main-thread allocations, counted by the app's own global allocator, if it has one.
pub static MAIN_ALLOCS: AtomicU64 = AtomicU64::new(0);
static STEPS: AtomicU64 = AtomicU64::new(0);
static COMMITS: AtomicU64 = AtomicU64::new(0);
static FRAMES: AtomicU64 = AtomicU64::new(0);
static GPU_FIRST: AtomicBool = AtomicBool::new(false);

static ENABLED: AtomicU8 = AtomicU8::new(0);
static WHY: AtomicU8 = AtomicU8::new(0);

#[inline(never)]
fn present(key: &str) -> bool {
    std::env::var_os(key).is_some()
}

fn publish(state: &AtomicU8, value: bool) -> bool {
    match state.compare_exchange(0, 1 + u8::from(value), Relaxed, Relaxed) {
        Ok(_) => value,
        Err(s) => s == 2,
    }
}

/// True when the process runs with `COFFEE_PROBE` set.
#[inline(always)]
pub fn enabled() -> bool {
    let s = ENABLED.load(Relaxed);
    if s != 0 { s == 2 } else { init_enabled() }
}

#[cold]
#[inline(never)]
fn init_enabled() -> bool {
    publish(&ENABLED, present("COFFEE_PROBE"))
}

#[inline(always)]
fn why() -> bool {
    let s = WHY.load(Relaxed);
    if s != 0 { s == 2 } else { init_why() }
}

#[cold]
#[inline(never)]
fn init_why() -> bool {
    publish(&WHY, enabled() && present("COFFEE_PROBE_WHY"))
}

#[inline(never)]
fn epoch() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

struct Sample {
    commit_epoch: f64,
    wall_us: f64,
    cpu_us: f64,
    allocs: u64,
    pre_draw_cpu_us: f64,
    instances: usize,
}

struct Begin {
    wall: Instant,
    cpu_ns: u64,
    allocs: u64,
}

struct Drive {
    id: u64,
    px_per_s: f64,
    secs: f64,
    settle: f64,
    out: String,
    rerender: bool,
    first: Option<f64>,
    start: Option<f64>,
}

/// Places that asked a window for a frame since its last, per window, for `COFFEE_PROBE_WHY`.
type Asked = Vec<(usize, &'static std::panic::Location<'static>)>;

thread_local! {
    static ASKED: RefCell<Asked> = const { RefCell::new(Vec::new()) };
    static BEGIN: Cell<Option<Begin>> = const { Cell::new(None) };
    static DRAW_CPU_NS: Cell<u64> = const { Cell::new(0) };
    static RECORDING: Cell<bool> = const { Cell::new(false) };
    static SAMPLES: RefCell<Vec<Sample>> = const { RefCell::new(Vec::new()) };
    static DRIVE: RefCell<Option<Drive>> = const { RefCell::new(None) };
    static LAST_PAINT: Cell<(usize, bool)> = const { Cell::new((0, false)) };
}

/// Records what one paint walked and whether it culled (`debug_assertions` builds only).
#[cfg(debug_assertions)]
pub(crate) fn note_paint(nodes: usize, cull: bool) {
    LAST_PAINT.with(|p| p.set((nodes, cull)));
}

/// The nodes the last window paint visited and whether it culled subtrees off the clip;
/// `(0, false)` in release builds, which do not count.
pub fn last_paint() -> (usize, bool) {
    LAST_PAINT.with(|p| p.get())
}

/// What the scroll driver wants from this frame.
pub(crate) enum Step {
    /// No driver, or it already finished.
    Off,
    /// Waiting for the app to settle; keep frames coming.
    Settle,
    /// Set container `id`'s vertical offset to `y` this frame, and re-render the root if
    /// `rerender`. `first` is the first scrolled frame.
    Scroll { id: u64, y: f32, first: bool, rerender: bool },
    /// Done: write the samples and exit.
    Finish,
}

/// Prints `COFFEE_MARK <name> <epoch s> <footprint MB> <peak MB>`, a launch milestone.
#[inline(never)]
pub(crate) fn mark(name: &str) {
    if !enabled() {
        return;
    }
    let (now, peak) = crate::sys::clock::footprint();
    let mb = |b: u64| b as f64 / (1 << 20) as f64;
    println!("COFFEE_MARK {name} {:.6} {:.1} {:.1}", epoch(), mb(now), mb(peak));
}

/// Reads the env once, starts the idle sampler if asked. Called when the app starts.
#[inline(always)]
pub(crate) fn start() {
    if enabled() {
        start_slow();
    }
}

#[inline(never)]
fn start_slow() {
    #[inline(never)]
    fn var(key: &str) -> Result<String, std::env::VarError> {
        std::env::var(key)
    }
    #[inline(never)]
    fn next(nums: &mut std::str::Split<'_, char>) -> Option<f64> {
        nums.next()?.trim().parse().ok()
    }
    if let Ok(spec) = var("COFFEE_PROBE_SCROLL") {
        let usage = "COFFEE_PROBE_SCROLL=key,px_per_s,secs,settle";
        let (key, nums) = spec.split_once(',').unwrap_or_else(|| panic!("{usage}, got {spec:?}"));
        let mut nums = nums.split(',');
        let [px_per_s, secs, settle] = std::array::from_fn(|_| next(&mut nums).unwrap_or_else(|| panic!("{usage}, got {spec:?}")));
        assert!(nums.next().is_none(), "{usage}, got {spec:?}");
        let out = var("COFFEE_PROBE_OUT").expect("COFFEE_PROBE_SCROLL needs COFFEE_PROBE_OUT=file");
        SAMPLES.with_borrow_mut(|s| s.reserve(100_000));
        DRIVE.set(Some(Drive {
            id: crate::node::key_hash(key.trim()),
            px_per_s,
            secs,
            settle,
            out,
            rerender: present("COFFEE_PROBE_RENDER"),
            first: None,
            start: None,
        }));
    }
    if let Ok(out) = var("COFFEE_PROBE_IDLE") {
        let num = |k: &str, d: f64| var(k).ok().and_then(|s| s.parse().ok()).unwrap_or(d);
        let (settle, secs) = (num("COFFEE_PROBE_IDLE_SETTLE", 10.0), num("COFFEE_PROBE_IDLE_SECS", 30.0));
        crate::sys::dispatch(crate::sys::background_queue(), move || {
            let dur = |s: f64| std::time::Duration::from_secs_f64(s);
            std::thread::sleep(dur(settle));
            let (s0, c0, p0) = (STEPS.load(Relaxed), COMMITS.load(Relaxed), crate::sys::clock::process_cpu_ns());
            let t0 = Instant::now();
            std::thread::sleep(dur(secs));
            let (s1, c1, p1) = (STEPS.load(Relaxed), COMMITS.load(Relaxed), crate::sys::clock::process_cpu_ns());
            let wall = t0.elapsed().as_secs_f64();
            let cpu = (p1 - p0) as f64 / 1e9;
            let report = format!(
                "secs\t{wall:.3}\nsteps\t{}\nframes_drawn\t{}\ncpu_s\t{cpu:.6}\ncpu_pct\t{:.4}\n",
                s1 - s0,
                c1 - c0,
                100.0 * cpu / wall
            );
            std::fs::write(&out, report).unwrap_or_else(|e| panic!("COFFEE_PROBE_IDLE: can't write {out}: {e}"));
        });
    }
}

/// `window` was asked for a frame from the caller's caller, for `COFFEE_PROBE_WHY`.
#[track_caller]
pub(crate) fn asked(window: usize) {
    if !why() {
        return;
    }
    let at = std::panic::Location::caller();
    ASKED.with_borrow_mut(|asked| {
        let mut count = 0;
        for &(w, place) in asked.iter() {
            if w == window {
                count += 1;
                if count == 8 || place == at {
                    return;
                }
            }
        }
        asked.push((window, at));
    });
}

/// `window` starts a frame: prints who asked for it, for `COFFEE_PROBE_WHY`.
#[inline(always)]
pub(crate) fn frame_starts(window: usize) {
    if why() {
        frame_starts_slow(window);
    }
}

#[inline(never)]
fn frame_starts_slow(window: usize) {
    let places = ASKED.with_borrow_mut(|asked| {
        let mut places = String::with_capacity(64 * asked.len().min(8));
        asked.retain(|&(w, at)| {
            if w == window {
                let _ = write!(places, " {}:{}", at.file(), at.line());
            }
            w != window
        });
        places
    });
    println!("COFFEE_WHY {:.6} {window}{}", epoch(), if places.is_empty() { " -" } else { &places });
}

/// `window`'s frame drew nothing: its scene was the one on screen. For `COFFEE_PROBE_WHY`.
#[inline(always)]
pub(crate) fn skipped(window: usize) {
    if why() {
        skipped_slow(window);
    }
}

#[inline(never)]
fn skipped_slow(window: usize) {
    println!("COFFEE_SKIP {:.6} {window}", epoch());
}

/// True while the scroll driver records frames (main thread). Safe inside a global allocator.
pub fn recording() -> bool {
    RECORDING.get()
}

/// The display link fired: a frame starts here.
#[inline(always)]
pub(crate) fn frame_begin() {
    if enabled() {
        frame_begin_slow();
    }
}

#[inline(never)]
fn frame_begin_slow() {
    if STEPS.fetch_add(1, Relaxed) == 0 {
        mark("first_frame");
    }
    BEGIN.set(Some(Begin { wall: Instant::now(), cpu_ns: crate::sys::clock::thread_cpu_ns(), allocs: MAIN_ALLOCS.load(Relaxed) }));
}

/// `Gpu::draw` was entered: everything before this is render, layout, and paint.
#[inline(always)]
pub(crate) fn draw_begin() {
    if enabled() {
        draw_begin_slow();
    }
}

#[inline(never)]
fn draw_begin_slow() {
    DRAW_CPU_NS.set(crate::sys::clock::thread_cpu_ns());
}

/// A frame's command buffer was committed.
#[inline(never)]
pub(crate) fn committed(instances: usize) {
    if !enabled() {
        return;
    }
    let n = COMMITS.fetch_add(1, Relaxed) + 1;
    if n <= 30 {
        println!("COFFEE_FRAME_COMMIT {n} {:.6} {instances}", epoch());
    }
    let Some(b) = BEGIN.take() else { return };
    if RECORDING.get() {
        let cpu = crate::sys::clock::thread_cpu_ns();
        let s = Sample {
            commit_epoch: epoch(),
            wall_us: b.wall.elapsed().as_secs_f64() * 1e6,
            cpu_us: (cpu - b.cpu_ns) as f64 / 1e3,
            allocs: MAIN_ALLOCS.load(Relaxed) - b.allocs,
            pre_draw_cpu_us: DRAW_CPU_NS.get().saturating_sub(b.cpu_ns) as f64 / 1e3,
            instances,
        };
        SAMPLES.with_borrow_mut(|v| v.push(s));
    }
}

/// A frame finished on the CPU: its phases in ms, as `coffee perf` records them.
#[inline(always)]
pub(crate) fn frame_time(f: &crate::perf::FrameTime) {
    if enabled() {
        frame_time_slow(f);
    }
}

#[inline(never)]
fn frame_time_slow(f: &crate::perf::FrameTime) {
    let n = FRAMES.fetch_add(1, Relaxed) + 1;
    if n <= 30 {
        println!("COFFEE_FRAME_TIME {n} {:.3} {:.3} {:.3} {:.3}", f.render, f.layout, f.paint, f.encode);
    }
}

/// A command buffer finished on the GPU (any thread).
#[inline(always)]
pub(crate) fn gpu_done() {
    if enabled() {
        gpu_done_slow();
    }
}

#[inline(never)]
fn gpu_done_slow() {
    if !GPU_FIRST.swap(true, Relaxed) {
        println!("COFFEE_FIRST_FRAME_GPU_DONE {:.6}", epoch());
    }
}

/// Advances the scroll driver for the frame at `now` (display-link seconds).
#[inline(always)]
pub(crate) fn step(now: f64) -> Step {
    if enabled() { step_slow(now) } else { Step::Off }
}

#[inline(never)]
fn step_slow(now: f64) -> Step {
    DRIVE.with_borrow_mut(|d| {
        let Some(d) = d else { return Step::Off };
        let first = *d.first.get_or_insert(now);
        if now - first < d.settle {
            return Step::Settle;
        }
        let start = *d.start.get_or_insert(now);
        if now - start > d.secs {
            RECORDING.set(false);
            return Step::Finish;
        }
        RECORDING.set(true);
        Step::Scroll { id: d.id, y: ((now - start) * d.px_per_s) as f32, first: now == start, rerender: d.rerender }
    })
}

/// Writes the recorded scroll samples and `perf` (the `coffee perf` report), then exits.
pub(crate) fn finish(perf: &str) -> ! {
    let out = DRIVE.with_borrow(|d| d.as_ref().map(|d| d.out.clone())).unwrap_or_default();
    const HEADER: &str = "commit_epoch\twall_us\tcpu_us\tallocs\tpre_draw_cpu_us\tinstances\n";
    let tsv = SAMPLES.with_borrow(|v| {
        let mut tsv = String::with_capacity(HEADER.len() + 64 * v.len());
        tsv.push_str(HEADER);
        for s in v {
            let _ = writeln!(
                tsv, "{:.6}\t{:.1}\t{:.1}\t{}\t{:.1}\t{}",
                s.commit_epoch, s.wall_us, s.cpu_us, s.allocs, s.pre_draw_cpu_us, s.instances
            );
        }
        tsv
    });
    std::fs::write(&out, tsv).unwrap_or_else(|e| panic!("COFFEE_PROBE_OUT: can't write {out}: {e}"));
    std::fs::write(format!("{out}.perf"), perf).unwrap_or_else(|e| panic!("COFFEE_PROBE_OUT: can't write {out}.perf: {e}"));
    std::process::exit(0)
}
