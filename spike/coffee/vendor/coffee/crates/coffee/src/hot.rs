//! Hot updates: a running app loads its next build, a `cdylib` of the same app (`coffee build
//! --release --hot`), into the process and hands it the app, with no relaunch and no reload.
//!
//! The old build loads the new one beside itself (never unloaded), and on a background queue has
//! it open its GPU and warm its text system up while the old one keeps drawing. Before any of the
//! new build's code registers an Objective-C class, its import of `objc_allocateClassPair` is
//! pointed at one that names a class `<name>$g<N>` when an older build already has the name, so
//! both builds' objects keep their own ivars. Then, on the main thread, the old build snapshots
//! each window (its exported state, the frame nodes it painted, their styles, its scroll offsets
//! and fields, and its last frame as a texture), stops its display links and delegates, and calls
//! the new build's `coffee_hot_adopt` with that snapshot through a C ABI (`HotHandoff`): the two
//! builds each have their own copy of Coffee and std, so nothing Rust crosses, and the new build
//! copies what it needs before the call returns. The new build runs the app's setup with that
//! state, takes over the same `NSWindow`s (same process, same window numbers), and morphs what the
//! old build drew into what it renders: nodes that moved glide there, styles that changed spring
//! there, new nodes fade in, and the old pixels of nodes that are gone dissolve out. The old build
//! then retires: whatever of it still runs (a timer, a background result) finds no app, and what
//! it held is freed: its entities, text, images, views and `Cx`.
//!
//! One table hangs off `NSApp` for the whole process (`ProcessHotTable`), so the inspector socket
//! bound at launch answers through whichever build is current.

use crate::app::{Cx, Entity, KeyMap};
use crate::geom::{Point, Rect, Size};
use crate::style::Spring;
#[cfg(target_os = "macos")]
use crate::style::{Len, Style};
#[cfg(target_os = "macos")]
use std::collections::VecDeque;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, AtomicUsize};
#[cfg(target_os = "macos")]
use std::sync::OnceLock;

/// Starts every `HotHandoff` ("COFFHOT1").
pub const ABI_MAGIC: u64 = 0x434F_4646_484F_5431;
/// The layout of `HotHandoff` and what it points to.
pub const ABI_VERSION: u32 = 1;

/// A node's look as the old build drew it: what a morph starts from.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HotStyleSnap {
    pub bg: [f32; 4],
    pub color: [f32; 4],
    pub border_color: [f32; 4],
    pub border: [f32; 4],
    pub radius: [f32; 4],
    pub pad: [f32; 4],
    pub gap: [f32; 2],
    /// x, y, blur, spread.
    pub shadow: [f32; 4],
    pub shadow_color: [f32; 4],
    pub opacity: f32,
    pub font_size: f32,
    /// Width, height, min and max in points when they were fixed lengths, NaN when not.
    pub w: f32,
    pub h: f32,
    pub min_size: [f32; 2],
    pub max_size: [f32; 2],
}

/// One node the old build painted.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct HotNodeSnap {
    pub id: u64,
    /// The id of the node it was painted in, 0 for a window's root.
    pub parent_id: u64,
    pub key: u64,
    pub view_slot: u32,
    pub node_idx: u32,
    /// x, y, w, h in window points, as painted.
    pub rect: [f32; 4],
    pub clip: [f32; 4],
    /// It draws something itself: a fill, a border, a shadow, text, an image, a field.
    pub has_visual: bool,
    pub style: HotStyleSnap,
}

/// A scroll container's offset.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct HotScrollerSnap {
    pub id: u64,
    pub x: f32,
    pub y: f32,
}

/// A text field's text and selection. `cursor` and `anchor` are byte offsets.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct HotFieldSnap {
    pub id: u64,
    pub text_ptr: *const u8,
    pub text_len: usize,
    pub cursor: usize,
    pub anchor: usize,
    pub scroll_x: f32,
    pub scroll_y: f32,
}

/// One window the old build had open, in the order it opened them.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct HotWindowSnap {
    /// The `NSWindow`, retained by the old build until `coffee_hot_adopt` returns.
    pub ns_window: *mut c_void,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
    pub is_key: bool,
    pub headless: bool,
    /// The old build's last frame, an `MTLTexture` it holds until `coffee_hot_adopt` returns; null if none.
    pub prev_texture: *mut c_void,
    pub tex_w: u32,
    pub tex_h: u32,
    pub nodes_ptr: *const HotNodeSnap,
    pub nodes_len: usize,
    pub scrollers_ptr: *const HotScrollerSnap,
    pub scrollers_len: usize,
    pub fields_ptr: *const HotFieldSnap,
    pub fields_len: usize,
    pub active_field: u64,
    pub has_active_field: bool,
    pub focused_id: u64,
    pub has_focus: bool,
}

/// What the old build hands the new one. The old build owns every byte of it; the new one reads it
/// only during `coffee_hot_adopt` and writes back only `adopted` and `morphed`.
#[repr(C)]
#[derive(Debug)]
pub struct HotHandoff {
    pub abi_magic: u64,
    pub abi_version: u32,
    /// The new build's generation: 2 for the first hot update.
    pub generation: u64,
    pub state_ptr: *const u8,
    pub state_len: usize,
    pub windows_ptr: *const HotWindowSnap,
    pub windows_len: usize,
    /// A test run: windows hidden, nothing takes focus.
    pub headless: bool,
    /// Written by the new build: windows it took over, and nodes it morphs.
    pub adopted: usize,
    pub morphed: usize,
}

/// What every build of the app in this process shares, hung off `NSApp`.
#[repr(C)]
pub struct ProcessHotTable {
    pub magic: u64,
    pub version: u32,
    /// The current build's generation.
    pub generation: AtomicU64,
    /// The current build's `InspectorFn`, or 0.
    pub inspector: AtomicUsize,
}

/// Hands a reply's bytes to whoever asked, into memory of the asker's.
pub type ReplyFn = extern "C" fn(ctx: *mut c_void, bytes: *const u8, len: usize);
/// Answers one inspector request (UTF-8) through `reply`, from any thread.
pub type InspectorFn = extern "C" fn(request: *const u8, len: usize, ctx: *mut c_void, reply: ReplyFn);

#[cfg(target_os = "macos")]
type AdoptFn = unsafe extern "C" fn(*mut HotHandoff, *mut c_void) -> i32;
#[cfg(target_os = "macos")]
type PrewarmFn = unsafe extern "C" fn() -> *mut c_void;

/// The process's table, made by the first build that asks.
#[cfg(target_os = "macos")]
pub fn table() -> &'static ProcessHotTable {
    use crate::sys::objc::{self, objc_getAssociatedObject, objc_setAssociatedObject, Id, OBJC_ASSOCIATION_ASSIGN};
    use std::sync::atomic::{AtomicPtr, Ordering};
    static CACHED: AtomicPtr<ProcessHotTable> = AtomicPtr::new(std::ptr::null_mut());
    let p = CACHED.load(Ordering::Acquire);
    if !p.is_null() {
        // SAFETY: the owning build stays loaded for the lifetime of the process.
        return unsafe { &*p };
    }
    let key = objc::intern_sel("coffee_hot_process_state\0");
    // SAFETY: NSApp lives as long as the process; an ASSIGN association holds a bare pointer that
    // the runtime never messages. Builds are never unloaded, so the first build's static lives
    // through every swap. Subsequent builds use the association, not their own copy.
    let t = unsafe {
        let app: Id = objc::Class(objc::lookup_class("NSApplication\0")).send(objc::Sel(objc::intern_sel("sharedApplication\0")), ());
        let mut t = objc_getAssociatedObject(app, key) as *mut ProcessHotTable;
        if t.is_null() || (*t).magic != ABI_MAGIC || (*t).version != ABI_VERSION {
            static TABLE: ProcessHotTable = ProcessHotTable {
                magic: ABI_MAGIC,
                version: ABI_VERSION,
                generation: AtomicU64::new(1),
                inspector: AtomicUsize::new(0),
            };
            t = std::ptr::from_ref(&TABLE).cast_mut();
            objc_setAssociatedObject(app, key, t as Id, OBJC_ASSOCIATION_ASSIGN);
        }
        t
    };
    CACHED.store(t, Ordering::Release);
    // SAFETY: as above.
    unsafe { &*t }
}

/// Runs an inspector command (`"tree"`, `"hot-swap /path/App.hot.dylib"`) in whichever build of
/// the app is current, as `coffee` does over the socket, and returns what it prints. From the main
/// thread outside any of the app's code (a test's run-loop callback), or from any other thread.
#[cfg(target_os = "macos")]
pub fn command(line: &str) -> String {
    use std::sync::atomic::Ordering;
    extern "C" fn push(ctx: *mut c_void, bytes: *const u8, len: usize) {
        // SAFETY: `ctx` is the String below, borrowed for the call; the bytes are the reply's.
        let (out, bytes) = unsafe { (&mut *(ctx as *mut String), std::slice::from_raw_parts(bytes, len)) };
        out.push_str(&String::from_utf8_lossy(bytes));
    }
    let f = table().inspector.load(Ordering::Acquire);
    if f == 0 {
        return "error: no build of the app has started its inspector\n".into();
    }
    // SAFETY: an `InspectorFn` a build stored, in an image that is never unloaded.
    let f = unsafe { std::mem::transmute::<usize, InspectorFn>(f) };
    let mut out = String::new();
    f(line.as_ptr(), line.len(), &mut out as *mut String as *mut c_void, push);
    out
}

/// Puts the process into headless test mode before `coffee::run` starts: every window opens
/// hidden without taking focus, and the app wears no Dock icon or menu bar.
#[cfg(target_os = "macos")]
pub fn set_headless() {
    crate::platform::set_headless();
}

/// Runs an app for a test of hot updates, its windows hidden and nothing taking focus, as
/// `run_test` does; `scenario` then runs from the run loop with no build's `Cx` lent out, so it can
/// drive whichever build is current through [`command`]. The process exits 0 when it returns.
#[cfg(target_os = "macos")]
pub fn run_headless(setup: fn(&mut Cx), scenario: extern "C" fn()) -> ! {
    crate::platform::set_headless();
    crate::run(move |cx| {
        setup(cx);
        cx.when_launched(u32::MAX, move |_, _| {
            crate::sys::run_loop_soon(move || {
                scenario();
                std::process::exit(0)
            })
        });
    })
}

/// What `on_hot_export` registered.
type Exporter = Rc<dyn Fn(&mut Cx) -> Vec<u8>>;
/// What `on_hot_swap` registered.
type Swapping = Rc<dyn Fn(&mut Cx)>;

/// A new build's callback once it has swapped; the reason when a swap failed.
#[cfg(target_os = "macos")]
type HotDone = Box<dyn FnOnce(&mut Cx, String)>;
/// `install_hot_update_or`'s callback when a build can't be loaded.
#[cfg(target_os = "macos")]
type HotFailed = Box<dyn FnOnce(String, &mut Cx)>;
/// A build that loaded while updates were held, with its `done` callback.
#[cfg(target_os = "macos")]
type HotWaiting = (Loaded, HotDone);

/// This build's part in hot updates: which build it is, what the last one handed over, and the
/// windows it left for this one.
#[derive(Default)]
pub(crate) struct HotCx {
    /// 0 until a hot update says otherwise: the build the process launched with.
    generation: u64,
    state: Option<Vec<u8>>,
    export: Option<Exporter>,
    swapping: Vec<Swapping>,
    /// The old build's windows, for `cx.window` to take over in order.
    #[cfg(target_os = "macos")]
    pub incoming: VecDeque<WindowSnap>,
    /// Those it took, to morph once setup has run.
    #[cfg(target_os = "macos")]
    adopted: Vec<(usize, WindowSnap)>,
    /// When this build's first frame went up after a hot update.
    #[cfg(target_os = "macos")]
    start: f64,
    /// A hot update is loading in the background.
    #[cfg(target_os = "macos")]
    installing: bool,
    /// Hot updates are held back: a loaded build waits in `waiting` instead of swapping.
    #[cfg(target_os = "macos")]
    held: bool,
    /// A build that loaded while updates were held, with its `done` callback.
    #[cfg(target_os = "macos")]
    waiting: Option<HotWaiting>,
    /// The failure callback for the update loading in the background.
    #[cfg(target_os = "macos")]
    failed: Option<HotFailed>,
}

#[cfg(target_os = "macos")]
/// A window the old build left, copied into this build's memory.
pub(crate) struct WindowSnap {
    pub ns_window: usize,
    key: bool,
    texture: Option<crate::sys::metal::Texture>,
    win: Size,
    nodes: Vec<HotNodeSnap>,
    scrollers: Vec<HotScrollerSnap>,
    /// (id, text, cursor, anchor, scroll x)
    fields: Vec<(u64, String, usize, usize, f32)>,
    focus: Option<u64>,
}

/// A window's hot-update morph while it plays: the glides of the nodes that moved, and the old
/// build's pixels where nodes are gone.
pub(crate) struct HotMorph {
    pub start: f64,
    pub spring: Spring,
    /// Node id to (paint order, initial slide relative to what its ancestors slide).
    glides: KeyMap<(usize, Point)>,
    pub exit: Option<HotExit>,
    /// The spring's progress at the last frame, 0 to 1.
    pub progress: f32,
}

/// The old build's last frame and the parts of it that dissolve: (rect, clip) in window points.
pub(crate) struct HotExit {
    pub image: crate::scene::ImageId,
    pub win: Size,
    pub crops: Vec<(Rect, Rect)>,
}

impl Cx {
    /// Bytes the previous build exported before a hot update, if this launch is one.
    pub fn hot_state(&self) -> Option<&[u8]> {
        self.hot.state.as_deref()
    }

    /// How many builds have run in this process: 1 at launch, 2 after the first hot update.
    pub fn hot_generation(&self) -> u64 {
        self.hot.generation.max(1)
    }

    /// Saves state before a hot update replaces this build with a new one.
    pub fn on_hot_export<V: 'static>(&mut self, entity: &Entity<V>, f: impl Fn(&mut V, &mut Cx) -> Vec<u8> + 'static) {
        let entity = *entity;
        self.hot.export = Some(Rc::new(move |cx: &mut Cx| if entity.is_alive(cx) { entity.update(cx, |v, cx| f(v, cx)) } else { Vec::new() }));
    }

    /// Runs just before a hot update takes the app over, once nothing can delay it.
    pub fn on_hot_swap<V: 'static>(&mut self, entity: &Entity<V>, f: impl Fn(&mut V, &mut Cx) + 'static) {
        let entity = *entity;
        self.hot.swapping.push(Rc::new(move |cx: &mut Cx| if entity.is_alive(cx) { entity.update(cx, |v, cx| f(v, cx)) }));
    }

    /// Holds a ready hot update back until released, for while the app must not swap builds.
    pub fn hold_hot_updates(&mut self, hold: bool) {
        #[cfg(target_os = "macos")]
        {
            self.hot.held = hold;
            if !hold && let Some((loaded, done)) = self.hot.waiting.take() {
                crate::sys::dispatch_main_after(0.0, move || crate::task::with_cx(move |cx| swap_when_ready(cx, loaded, done)));
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = hold;
    }

    /// Loads a compiled app dylib in the background and swaps it into the live windows.
    #[track_caller]
    pub fn install_hot_update(&mut self, dylib_path: impl Into<String>) {
        let path = dylib_path.into();
        #[cfg(target_os = "ios")]
        panic!("cx.install_hot_update({path:?}): an iOS app can't load new code into itself\n  help: ship the update through the App Store or TestFlight");
        #[cfg(target_os = "macos")]
        self.install_hot_update_or(path.clone(), move |reason, _cx| eprintln!("coffee: hot update {path}: {reason}"));
        #[cfg(not(any(target_os = "ios", target_os = "macos")))]
        let _ = path;
    }

    /// Loads a compiled app dylib in the background and swaps it into the live windows; if it can't
    /// be loaded, or another is already loading or waiting, `failed` runs on the main thread with
    /// the reason. There is no success callback: on success the new build has taken over the app.
    #[track_caller]
    pub fn install_hot_update_or(&mut self, dylib_path: impl Into<String>, failed: impl FnOnce(String, &mut Cx) + 'static) {
        let path = dylib_path.into();
        #[cfg(target_os = "ios")]
        {
            let _ = failed;
            panic!("cx.install_hot_update_or({path:?}): an iOS app can't load new code into itself\n  help: ship the update through the App Store or TestFlight");
        }
        #[cfg(target_os = "macos")]
        self.load_hot_update(path, Box::new(failed));
        #[cfg(not(any(target_os = "ios", target_os = "macos")))]
        let _ = (path, failed);
    }

    #[cfg(target_os = "macos")]
    #[cold]
    fn load_hot_update(&mut self, path: String, failed: HotFailed) {
        if self.hot.installing || self.hot.waiting.is_some() {
            failed("another is already loading; this one is skipped".into(), self);
            return;
        }
        self.hot.installing = true;
        self.hot.failed = Some(failed);
        let generation = self.hot_generation() + 1;
        crate::sys::dispatch(crate::sys::background_queue(), move || {
            let loaded = Loaded::open(&path, generation);
            crate::sys::dispatch(crate::sys::main_queue(), move || {
                crate::task::with_cx(move |cx| {
                    cx.hot.installing = false;
                    let failed = cx.hot.failed.take().expect("a loading hot update has a failure callback");
                    match loaded {
                        Ok(l) => swap_when_ready(
                            cx,
                            l,
                            Box::new(move |cx: &mut Cx, r: String| {
                                if r.starts_with("error") {
                                    failed(r.strip_suffix('\n').unwrap_or(&r).to_string(), cx);
                                }
                            }),
                        ),
                        Err(e) => failed(e, cx),
                    }
                })
            });
        });
    }

    /// Advances `window`'s hot-update glides and dissolve to `now`; ends them once the spring has
    /// settled, giving back the old frame's texture. True while they still need frames.
    pub(crate) fn tick_hot_morph(&mut self, window: usize, now: f64) -> bool {
        let w = &mut self.windows[window];
        let Some(m) = w.hot_morph.as_deref_mut() else { return false };
        let t = (now - m.start).max(0.0) as f32;
        if crate::anim::settled(m.spring, t) {
            let m = w.hot_morph.take().expect("checked above");
            w.slides.retain(|s| !m.glides.contains_key(&s.0));
            if let Some(e) = m.exit {
                self.gpu.get_mut().free_image(e.image);
            }
            return false;
        }
        let p = crate::anim::spring_progress(m.spring, t);
        m.progress = p;
        for s in &mut w.slides {
            if let Some(&(_, d)) = m.glides.get(&s.0) {
                s.1 = Point { x: d.x * (1.0 - p), y: d.y * (1.0 - p) };
            }
        }
        true
    }
}

#[cfg(target_os = "macos")]
/// The new build's style with what the old build drew in the properties a morph animates.
fn from_snap(s: &HotStyleSnap, to: &Style) -> Style {
    use crate::style::{Color, Shadow};
    let c = |v: [f32; 4]| Color { r: v[0], g: v[1], b: v[2], a: v[3] };
    let len = |old: f32, new: Len| match new {
        Len::Px(_) if old.is_finite() => Len::Px(old),
        other => other,
    };
    Style {
        bg: c(s.bg),
        color: c(s.color),
        border_color: c(s.border_color),
        border: s.border,
        radius: s.radius,
        pad: s.pad,
        gap_x: s.gap[0],
        gap_y: s.gap[1],
        shadow: Shadow { x: s.shadow[0], y: s.shadow[1], blur: s.shadow[2], spread: s.shadow[3], color: c(s.shadow_color) },
        opacity: s.opacity,
        font_size: s.font_size,
        w: len(s.w, to.w),
        h: len(s.h, to.h),
        min_w: len(s.min_size[0], to.min_w),
        min_h: len(s.min_size[1], to.min_h),
        max_w: len(s.max_size[0], to.max_w),
        max_h: len(s.max_size[1], to.max_h),
        ..*to
    }
}

#[cfg(target_os = "macos")]
/// The style `s` as painted into a `w` by `h` box: a `.rounded_full()` radius, which is stored as
/// infinity, becomes the stadium radius the old build actually drew.
fn snap_style(s: &Style, w: f32, h: f32) -> HotStyleSnap {
    let c = |c: crate::style::Color| [c.r, c.g, c.b, c.a];
    let px = |l: Len| if let Len::Px(v) = l { v } else { f32::NAN };
    HotStyleSnap {
        bg: c(s.bg),
        color: c(s.color),
        border_color: c(s.border_color),
        border: s.border,
        radius: s.radius.map(|r| painted_radius(r, w, h)),
        pad: s.pad,
        gap: [s.gap_x, s.gap_y],
        shadow: [s.shadow.x, s.shadow.y, s.shadow.blur, s.shadow.spread],
        shadow_color: c(s.shadow.color),
        opacity: s.opacity,
        font_size: s.font_size,
        w: px(s.w),
        h: px(s.h),
        min_size: [px(s.min_w), px(s.min_h)],
        max_size: [px(s.max_w), px(s.max_h)],
    }
}

#[cfg(target_os = "macos")]
fn rect_of(r: [f32; 4]) -> Rect {
    Rect::new(r[0], r[1], r[2], r[3])
}

#[cfg(target_os = "macos")]
fn painted_radius(radius: f32, w: f32, h: f32) -> f32 {
    if radius.is_finite() { radius } else { 0.5 * w.min(h).max(0.0) }
}

/// `csops(2)` operations and flags, from XNU's `bsd/sys/codesign.h`: the code-signing status word and
/// the Team ID blob the kernel keeps for the running process.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const CS_OPS_STATUS: u32 = 0;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const CS_OPS_TEAMID: u32 = 14;
/// The process is signed ad hoc: no certificate, and so no team, behind its signature.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const CS_ADHOC: u32 = 0x0000_0002;

/// Reads the running process's whole embedded signature.
#[cfg(target_os = "macos")]
const CS_OPS_BLOB: u32 = 10;

/// What the kernel says about the running app's code signature: the Developer ID Team ID it carries,
/// `None` when it carries none (an ad-hoc or unsigned build: `coffee dev`, a bare binary, a test),
/// and an error when the kernel reports a certificate-signed process whose Team ID can't be read or
/// names something a Team ID can't be. Only the kernel's own status word saying the process is
/// unsigned or ad hoc is read as such: anything else that failed is a reason to load nothing, never
/// a licence to load anything.
///
/// `status` is what `csops(CS_OPS_STATUS)` wrote, and `team_blob` what `csops(CS_OPS_TEAMID)` wrote:
/// an 8-byte header (4 zero bytes, then a big-endian length) followed by the NUL-terminated Team ID.
/// The Team ID is 10 uppercase ASCII letters and digits.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn parse_csops_team(status: u32, team_blob: Option<&[u8]>) -> Result<Option<String>, String> {
    if status == 0 || (status & CS_ADHOC) != 0 {
        return Ok(None);
    }
    let Some(blob) = team_blob else {
        return Err("failed to read running app's TeamIdentifier from kernel".into());
    };
    if blob.len() < 8 {
        return Err("running app's code signature has an invalid TeamIdentifier".into());
    }
    let payload = &blob[8..];
    let end = payload.iter().position(|&b| b == 0).unwrap_or(payload.len());
    let Ok(team) = std::str::from_utf8(&payload[..end]) else {
        return Err("running app's code signature has an invalid TeamIdentifier".into());
    };
    if team.len() == 10 && team.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
        return Ok(Some(team.to_owned()));
    }
    Err("running app's code signature has an invalid TeamIdentifier".into())
}

/// The flags in the code directory of an embedded signature: a big-endian superblob, whose index
/// names each blob's type and offset, with the code directory as type 0.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn code_directory_flags(signature: &[u8]) -> Option<u32> {
    let word = |at: usize| Some(u32::from_be_bytes(signature.get(at..at.checked_add(4)?)?.try_into().ok()?));
    if word(0)? != 0xfade_0cc0 {
        return None;
    }
    let entry = signature.get(12..)?.as_chunks::<8>().0.iter().take(word(8)? as usize).find(|entry| entry[..4] == [0; 4])?;
    let directory = u32::from_be_bytes(entry[4..].try_into().ok()?) as usize;
    if word(directory)? != 0xfade_0c02 {
        return None;
    }
    word(directory.checked_add(12)?)
}

/// The requirement `codesign --verify -R` takes to accept only the builds `team` signed.
#[cfg(target_os = "macos")]
fn team_requirement(team: &str) -> String {
    format!("=anchor apple generic and certificate leaf[subject.OU] = \"{team}\"")
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn getpid() -> i32;
    fn csops(pid: i32, ops: u32, useraddr: *mut u8, usersize: usize) -> i32;
}

/// The signature the kernel holds for `pid`. A buffer with room for the header alone is refused, but
/// gets the signature's length in the header's second word.
#[cfg(target_os = "macos")]
fn kernel_signature(pid: i32) -> Option<Vec<u8>> {
    let mut header = [0u8; 8];
    // SAFETY: `header` is 8 live writable bytes for the synchronous call, which writes at most that.
    unsafe { csops(pid, CS_OPS_BLOB, header.as_mut_ptr(), header.len()) };
    let [_, _, _, _, length @ ..] = header;
    let mut signature = vec![0u8; u32::from_be_bytes(length) as usize];
    // SAFETY: `signature` is live and writable for the synchronous call, which writes at most its length.
    let rc = unsafe { csops(pid, CS_OPS_BLOB, signature.as_mut_ptr(), signature.len()) };
    (rc == 0).then_some(signature)
}

/// The Developer ID Team ID the kernel holds for the running process, or `None` when it holds none:
/// an ad-hoc or unsigned build (`coffee dev`, a bare binary, a test), which loads what it is pointed
/// at. An error when the running app's own signature can't be read: that isn't the same thing, and
/// such a build loads nothing, because it can't say what it is.
///
/// The kernel is asked about this process's own code signature rather than a file on disk, so
/// replacing the signed bundle's binary while the app runs can't change the answer, and no
/// subprocess is spawned to ask.
#[cfg(target_os = "macos")]
fn running_team() -> Result<Option<&'static str>, String> {
    static TEAM: OnceLock<Result<Option<String>, String>> = OnceLock::new();
    match TEAM.get_or_init(|| {
        // SAFETY: `getpid` takes no arguments and cannot fault.
        let pid = unsafe { getpid() };
        let mut status: u32 = 0;
        // SAFETY: `status` is a live `u32` for the synchronous call, which writes at most its size.
        if unsafe { csops(pid, CS_OPS_STATUS, (&mut status as *mut u32).cast::<u8>(), std::mem::size_of::<u32>()) } != 0 {
            return Err("failed to inspect running app's code signature".into());
        }
        if status == 0 || (status & CS_ADHOC) != 0 {
            return parse_csops_team(status, None);
        }
        let mut buf = [0u8; 64];
        // SAFETY: `buf` is 64 live writable bytes for the synchronous call, which writes at most that.
        let rc = unsafe { csops(pid, CS_OPS_TEAMID, buf.as_mut_ptr(), buf.len()) };
        if rc != 0 && kernel_signature(pid).and_then(|s| code_directory_flags(&s)).is_some_and(|flags| flags & CS_ADHOC != 0) {
            return Ok(None);
        }
        parse_csops_team(status, (rc == 0).then_some(&buf[..]))
    }) {
        Ok(team) => Ok(team.as_deref()),
        Err(e) => Err(e.clone()),
    }
}

/// Checks `path` carries an intact signature made by `team`, so a hot update only loads a build the
/// app's own Developer ID signed: the Team ID text alone proves nothing, a self-signed certificate
/// can claim any.
#[cfg(target_os = "macos")]
fn verify_signed_by(path: &str, team: &str) -> Result<(), String> {
    let output = std::process::Command::new("/usr/bin/codesign").args(["--verify", "--strict", "-R"]).arg(team_requirement(team)).arg(path).output();
    match output {
        Ok(o) if o.status.success() => Ok(()),
        _ => Err(format!("{path} failed code signature verification for team {team}")),
    }
}

/// A hot build's own copy of the dylib, in a fresh directory only this process can write to, made
/// before the signature is checked and loaded from afterwards: nothing can rename or symlink another
/// file over the one that passed the check between the check and the `dlopen`. Removed unless the
/// load succeeds: macOS keeps a loaded image mapped for the process's life, so a staged copy that
/// did load stays where it is, and one that didn't leaves nothing behind.
#[cfg(target_os = "macos")]
struct Staged {
    dir: std::path::PathBuf,
    file: std::path::PathBuf,
    /// The load went through: the file is the process's now.
    kept: bool,
}

#[cfg(target_os = "macos")]
impl Staged {
    /// `path` copied to a private directory of its own. `path` is opened with `O_NOFOLLOW` and
    /// `O_NONBLOCK` and must be a regular file, so neither a symlink nor a FIFO can stand in for the
    /// build that was asked for, and a FIFO can't hold the load open waiting for a writer.
    #[cold]
    fn copy(path: &str, generation: u64) -> Result<Staged, String> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        /// Darwin's `O_NOFOLLOW`: refuse a symlink where a build should be.
        const O_NOFOLLOW: i32 = 0x100;
        /// Darwin's `O_NONBLOCK`: open a FIFO or a device at once instead of waiting for the other
        /// end, which nothing on the other end of a build's path would ever be.
        const O_NONBLOCK: i32 = 0x4;
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("coffee-hot-{}-{generation}-{seq}", std::process::id()));
        let mut builder = std::fs::DirBuilder::new();
        builder.mode(0o700);
        builder.create(&dir).map_err(|e| format!("can't make a private directory for {path}: {e}"))?;
        let staged = Staged { file: dir.join("hot.dylib"), dir, kept: false };
        let mut src = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_NOFOLLOW | O_NONBLOCK)
            .open(path)
            .map_err(|e| format!("can't read {path}: {e}"))?;
        let meta = src.metadata().map_err(|e| format!("can't read {path}: {e}"))?;
        if !meta.is_file() {
            return Err(format!("{path} isn't a file"));
        }
        let mut dst = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&staged.file)
            .map_err(|e| format!("can't stage {path}: {e}"))?;
        std::io::copy(&mut src, &mut dst).map_err(|e| format!("can't copy {path}: {e}"))?;
        Ok(staged)
    }

    /// The copy's path as the tools that check and load it take it.
    fn path(&self) -> Result<String, String> {
        self.file.to_str().map(str::to_owned).ok_or_else(|| format!("{} isn't valid UTF-8", self.file.display()))
    }

    /// The load went through: the image is mapped, so its file stays.
    fn keep(mut self) {
        self.kept = true;
    }
}

#[cfg(target_os = "macos")]
impl Drop for Staged {
    fn drop(&mut self) {
        if self.kept {
            return;
        }
        let _ = std::fs::remove_file(&self.file);
        let _ = std::fs::remove_dir(&self.dir);
    }
}

/// A new build loaded and warmed up, waiting for the main thread to swap it in.
#[cfg(target_os = "macos")]
struct Loaded {
    adopt: usize,
    gpu: usize,
}

#[cfg(target_os = "macos")]
impl Loaded {
    /// Loads the build at `path`, checks it reads this build's handoff, points its class
    /// allocation at `hot_allocate_class_pair`, and has it open its GPU. Any thread.
    #[cold]
    fn open(path: &str, generation: u64) -> Result<Loaded, String> {
        use crate::sys::{dyld, objc};
        if !path.starts_with('/') {
            return Err(format!("{path} isn't an absolute path"));
        }
        let staged = match running_team()? {
            Some(team) => {
                let staged = Staged::copy(path, generation)?;
                verify_signed_by(&staged.path()?, team).map_err(|_| format!("{path} failed code signature verification for team {team}"))?;
                Some(staged)
            }
            None => None,
        };
        let load = match &staged {
            Some(staged) => staged.path()?,
            None => path.to_owned(),
        };
        let handle = dyld::open_local(&load)?;
        let adopt = dyld::symbol_in(handle, c"coffee_hot_adopt").map_err(|e| format!("{path} isn't a hot-update build of a Coffee app ({e}); build one with `coffee build --release --hot`"))?;
        let prewarm = dyld::symbol_in(handle, c"coffee_hot_prewarm").map_err(|e| format!("{path}: {e}"))?;
        // SAFETY: the functions `coffee::app!` defines under these names, with these signatures.
        let (adopt_fn, prewarm_fn) = unsafe { (std::mem::transmute::<usize, AdoptFn>(adopt), std::mem::transmute::<usize, PrewarmFn>(prewarm)) };
        // SAFETY: a null handoff only asks which version it reads.
        match unsafe { adopt_fn(std::ptr::null_mut(), std::ptr::null_mut()) } {
            v if v == ABI_VERSION as i32 => {}
            -2 => return Err(format!("{path} is already loaded in this process; a hot update needs each build at a path of its own")),
            v => return Err(format!("{path} reads hot-update handoff v{v}, and this build writes v{ABI_VERSION}; relaunch the app to update it")),
        }
        objc::HOT_GENERATION.store(generation, std::sync::atomic::Ordering::Relaxed);
        // SAFETY: none of the new build's code that registers a class has run; the replacement has
        // `objc_allocateClassPair`'s signature and lives in this image, which is never unloaded.
        unsafe { dyld::rebind_symbol(adopt, c"_objc_allocateClassPair", objc::hot_allocate_class_pair as *const c_void) };
        // SAFETY: `coffee_hot_prewarm`, which may run on any thread.
        let gpu = unsafe { prewarm_fn() } as usize;
        if let Some(staged) = staged {
            staged.keep();
        }
        Ok(Loaded { adopt, gpu })
    }
}

/// Whether the user is in the middle of something a swap would cut in half, in any window: an IME
/// composition, a press or drag (left or middle button), a drag and drop over it, or a live resize.
/// An update waits for it to end.
#[cfg(target_os = "macos")]
fn interacting(cx: &Cx) -> bool {
    cx.windows.open().any(|w| {
        let w = &cx.windows[w];
        let composing = w.active_field.and_then(|id| w.fields.get(&id)).is_some_and(|f| f.model.borrow().marked().is_some());
        composing || w.live_resize || w.input.pressed.is_some() || w.input.dragging.is_some() || w.input.middle.is_some() || w.input.drag_entered
    })
}

/// Swaps `loaded` in now, or in the first quiet moment after what the user is doing, and tells
/// `done` how it went.
#[cfg(target_os = "macos")]
#[cold]
fn swap_when_ready(cx: &mut Cx, loaded: Loaded, done: HotDone) {
    if cx.hot.held {
        cx.hot.waiting = Some((loaded, done));
        return;
    }
    if interacting(cx) {
        crate::sys::dispatch_main_after(0.05, move || crate::task::with_cx(move |cx| swap_when_ready(cx, loaded, done)));
        return;
    }
    let out = swap(cx, &loaded);
    done(cx, out)
}

/// `coffee hot-swap PATH`: loads the build at `path` here on the main thread and swaps it in,
/// telling `done` once it has (`swapped gen=N windows=W morphed=M`), after any press, drag, resize or
/// composition the swap waited for has ended.
#[cfg(target_os = "macos")]
#[cold]
pub(crate) fn install_sync_or_scheduled(cx: &mut Cx, path: &str, done: Box<dyn FnOnce(String)>) {
    if cx.hot.installing || cx.hot.waiting.is_some() {
        done("error: another hot update is already loading; this one is skipped\n".into());
        return;
    }
    match Loaded::open(path, cx.hot_generation() + 1) {
        Ok(l) => swap_when_ready(cx, l, Box::new(move |_cx, r| done(r))),
        Err(e) => done(format!("error: {e}\n")),
    }
}

/// What the old build keeps alive for the handoff while the new build reads it.
#[cfg(target_os = "macos")]
struct Kept {
    size: Size,
    scale: f64,
    key: bool,
    texture: Option<crate::sys::metal::Texture>,
    nodes: Vec<HotNodeSnap>,
    scrollers: Vec<HotScrollerSnap>,
    /// The text `fields` point into.
    _texts: Vec<String>,
    fields: Vec<HotFieldSnap>,
    active_field: Option<u64>,
    focus: Option<u64>,
}

/// Snapshots window `w` as it is on screen.
#[cfg(target_os = "macos")]
fn snapshot(cx: &mut Cx, w: usize) -> Kept {
    use crate::node::{Kind, NONE};
    let (size, scale) = (cx.windows[w].size, cx.windows[w].scale);
    let (pw, ph) = ((size.width * scale).round() as u32, (size.height * scale).round() as u32);
    let texture = if cx.windows[w].drawn.primitives.is_empty() { None } else { cx.gpu.get_mut().render_texture(&cx.windows[w].drawn, pw, ph, scale as f32) };
    let st = &cx.windows[w];
    let painted = &st.input.nodes;
    let frames = painted.as_slice();
    let nodes = frames
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let (key, style, draws) = match cx.painted_data(w, n) {
                Some((t, d, kind)) => (d.extra(t).key, &d.style, matches!(kind, Kind::Text(_) | Kind::Image(_) | Kind::Input { .. } | Kind::Canvas(_) | Kind::Native(_))),
                None => (0, &Style::DEFAULT, false),
            };
            let view_slot = painted.painted_tree(n.tree()).0.view();
            let parent = painted.parent_at(i as u32);
            let clip = painted.clip(n);
            let visual = draws || style.bg.paints() || style.gradient != 0 || style.border.iter().any(|b| *b > 0.0) || style.shadow.color.paints() || style.backdrop_blur > 0.0;
            HotNodeSnap {
                id: n.id,
                parent_id: if parent != NONE { frames[parent as usize].id } else { 0 },
                key,
                view_slot,
                node_idx: n.idx(),
                rect: [n.rect.x, n.rect.y, n.rect.w, n.rect.h],
                clip: [clip.x, clip.y, clip.w, clip.h],
                has_visual: visual,
                style: snap_style(style, n.rect.w, n.rect.h),
            }
        })
        .collect();
    let mut scrollers: Vec<HotScrollerSnap> = st
        .scroll_pending
        .iter()
        .map(|(&id, &(to, _))| HotScrollerSnap { id, x: to.x, y: to.y })
        .collect();
    scrollers.extend(
        st.scrollers
            .iter()
            .filter(|(id, _)| !st.scroll_pending.contains_key(id))
            .map(|(&id, s)| {
                let o = s.offset();
                HotScrollerSnap { id, x: o.x, y: o.y }
            }),
    );
    let mut texts = Vec::with_capacity(st.fields.len());
    let mut fields = Vec::with_capacity(st.fields.len());
    for (&id, f) in &st.fields {
        let (text, cursor, anchor, scroll_x) = f.hot_snapshot();
        fields.push(HotFieldSnap { id, text_ptr: text.as_ptr(), text_len: text.len(), cursor, anchor, scroll_x, scroll_y: 0.0 });
        texts.push(text);
    }
    Kept {
        size: Size { w: size.width as f32, h: size.height as f32 },
        scale,
        key: st.key,
        texture,
        nodes,
        scrollers,
        _texts: texts,
        fields,
        active_field: st.active_field,
        focus: st.input.focus,
    }
}

/// Hands the app to the build `loaded`, then retires this one. Main thread, with this build's `Cx`.
#[cfg(target_os = "macos")]
#[cold]
fn swap(cx: &mut Cx, loaded: &Loaded) -> String {
    use crate::sys::objc::{self, Class};
    for f in cx.hot.swapping.clone() {
        f(cx);
    }
    crate::popover::close_all(cx);
    crate::status_item::retire_all(cx);
    let generation = cx.hot_generation() + 1;
    let open: Vec<usize> = cx.windows.open().collect();
    for &w in &open {
        if cx.windows[w].frame_requested || cx.windows[w].drawn_at.is_none() {
            cx.windows[w].drawn_at = None;
            cx.frame(w, crate::sys::media_time());
            cx.turned(w);
        }
    }
    #[cfg(all(feature = "preheat", target_os = "macos"))]
    for &w in &open { cx.cancel_preloads(w); }
    let state = cx.hot.export.clone().map(|f| f(cx)).unwrap_or_default();
    let kept: Vec<Kept> = open.iter().map(|&w| snapshot(cx, w)).collect();
    let headless = crate::platform::headless();
    let snaps: Vec<HotWindowSnap> = kept
        .iter()
        .zip(&open)
        .map(|(k, &w)| HotWindowSnap {
            ns_window: cx.windows[w].platform.retire_for_hot_swap(),
            width: k.size.w as f64,
            height: k.size.h as f64,
            scale: k.scale,
            is_key: k.key,
            headless,
            prev_texture: k.texture.as_ref().map_or(std::ptr::null_mut(), |t| t.id()),
            tex_w: k.texture.as_ref().map_or(0, |t| t.width() as u32),
            tex_h: k.texture.as_ref().map_or(0, |t| t.height() as u32),
            nodes_ptr: k.nodes.as_ptr(),
            nodes_len: k.nodes.len(),
            scrollers_ptr: k.scrollers.as_ptr(),
            scrollers_len: k.scrollers.len(),
            fields_ptr: k.fields.as_ptr(),
            fields_len: k.fields.len(),
            active_field: k.active_field.unwrap_or(0),
            has_active_field: k.active_field.is_some(),
            focused_id: k.focus.unwrap_or(0),
            has_focus: k.focus.is_some(),
        })
        .collect();
    let mut handoff = HotHandoff {
        abi_magic: ABI_MAGIC,
        abi_version: ABI_VERSION,
        generation,
        state_ptr: state.as_ptr(),
        state_len: state.len(),
        windows_ptr: snaps.as_ptr(),
        windows_len: snaps.len(),
        headless,
        adopted: 0,
        morphed: 0,
    };
    // SAFETY: `coffee_hot_adopt`, checked in `Loaded::open`; the handoff and all it points to live
    // until it returns. One transaction around it: the new build's views and its first frame reach
    // the window server together, with nothing in between.
    let rc = unsafe {
        let ca = Class(objc::lookup_class("CATransaction\0"));
        let _: () = ca.send(objc::Sel(objc::intern_sel("begin\0")), ());
        let _: () = ca.send(objc::Sel(objc::intern_sel("setDisableActions:\0")), (true,));
        let rc = std::mem::transmute::<usize, AdoptFn>(loaded.adopt)(&mut handoff, loaded.gpu as *mut c_void);
        let _: () = ca.send(objc::Sel(objc::intern_sel("commit\0")), ());
        rc
    };
    for k in &snaps {
        // SAFETY: the retain `retire_for_hot_swap` handed out; the new build holds its own.
        unsafe { objc::objc_release(k.ns_window) };
    }
    drop(kept);
    assert!(rc == 0, "the hot update's new build failed to take the app over ({rc})");
    for w in open {
        crate::a11y::window_closed(w);
    }
    let windows = cx.windows.take_all();
    cx.retire_all_resources();
    crate::platform::retire_link_thread();
    crate::task::retire_cx(move || {
        for w in &windows {
            w.native.clear();
        }
        drop(windows);
        crate::sys::cg::retire();
    });
    format!("swapped gen={generation} windows={} morphed={}\n", handoff.adopted, handoff.morphed)
}

/// `coffee_hot_prewarm`: opens the GPU and warms the text system up, on whatever thread calls it,
/// and hands the GPU over as a pointer only this build's `adopt` reads.
#[cfg(target_os = "macos")]
pub fn prewarm() -> *mut c_void {
    let gpu = crate::gpu::Gpu::new();
    crate::text::warm_up();
    Box::into_raw(Box::new(gpu)).cast()
}

/// `coffee_hot_adopt`: this build takes the app over from the one running (see the module docs).
/// Returns 0 once it has; for a null `handoff`, the handoff version it reads (-2 if this build has
/// already run in this process); -1 for a handoff it can't read.
///
/// # Safety
/// `handoff` is null or the old build's live handoff, and `prewarmed_gpu` null or what this build's
/// `prewarm` returned, not used before.
#[cfg(target_os = "macos")]
pub unsafe fn adopt(handoff: *mut HotHandoff, prewarmed_gpu: *mut c_void, before: fn(), setup: fn(&mut Cx)) -> i32 {
    if crate::task::in_use() {
        return -2;
    }
    if handoff.is_null() {
        return ABI_VERSION as i32;
    }
    // SAFETY: the old build's handoff, live and ours to read until we return.
    let h = unsafe { &mut *handoff };
    if h.abi_magic != ABI_MAGIC || h.abi_version != ABI_VERSION {
        return -1;
    }
    crate::app::exit_on_panic();
    if h.headless {
        crate::platform::set_headless();
    }
    before();
    crate::platform::adopt_app();
    let gpu = if prewarmed_gpu.is_null() {
        crate::gpu::Gpu::new()
    } else {
        // SAFETY: what `prewarm` in this build boxed and leaked.
        *unsafe { Box::from_raw(prewarmed_gpu.cast::<crate::gpu::Gpu>()) }
    };
    let cx = crate::app::start_cx(gpu);
    cx.launched = Some(false);
    cx.hot.generation = h.generation;
    cx.hot.state = Some(unsafe { borrowed(h.state_ptr, h.state_len) }.to_vec());
    for s in unsafe { borrowed(h.windows_ptr, h.windows_len) } {
        let fields = unsafe { borrowed(s.fields_ptr, s.fields_len) }
            .iter()
            .map(|f| (f.id, String::from_utf8_lossy(unsafe { borrowed(f.text_ptr, f.text_len) }).into_owned(), f.cursor, f.anchor, f.scroll_x))
            .collect();
        cx.hot.incoming.push_back(WindowSnap {
            ns_window: s.ns_window as usize,
            key: s.is_key,
            texture: (!s.prev_texture.is_null()).then(|| crate::sys::metal::Texture::retain(s.prev_texture)),
            win: Size { w: s.width as f32, h: s.height as f32 },
            nodes: unsafe { borrowed(s.nodes_ptr, s.nodes_len) }.to_vec(),
            scrollers: unsafe { borrowed(s.scrollers_ptr, s.scrollers_len) }.to_vec(),
            fields,
            focus: s.has_focus.then_some(s.focused_id),
        });
    }
    crate::inspect::adopt(h.generation);
    let mut done = (0, 0);
    crate::task::busy(|| {
        setup(cx);
        crate::task::drain_waiting(cx);
        for snap in std::mem::take(&mut cx.hot.incoming) {
            crate::platform::close_retired(snap.ns_window as crate::sys::objc::Id);
        }
        done = finish_adopt(cx);
        cx.end_turn();
    });
    crate::platform::flush();
    (h.adopted, h.morphed) = done;
    0
}

/// `len` items at `p`, or none for a null or empty one.
///
/// # Safety
/// A non-null `p` points to `len` initialized items that outlive the borrow.
#[cfg(target_os = "macos")]
unsafe fn borrowed<'a, T>(p: *const T, len: usize) -> &'a [T] {
    if p.is_null() || len == 0 { &[] } else { unsafe { std::slice::from_raw_parts(p, len) } }
}

/// `cx.window` took over `index` from the old build's `snap`: the keyboard, the scroll offsets, the
/// fields and the focus go back as they were.
#[cfg(target_os = "macos")]
pub(crate) fn restore_window(cx: &mut Cx, index: usize, snap: WindowSnap) {
    let w = &mut cx.windows[index];
    w.key = snap.key;
    if snap.key {
        w.platform.adopt_key();
    }
    for s in &snap.scrollers {
        w.scroll_pending.insert(s.id, (Point { x: s.x, y: s.y }, false));
    }
    for (id, text, cursor, anchor, scroll_x) in &snap.fields {
        w.fields.insert(*id, crate::editing::Field::restored(text, *cursor, *anchor, *scroll_x));
    }
    w.input.focus = snap.focus;
    cx.opened.retain(|&o| o != index);
    cx.hot.adopted.push((index, snap));
}

/// Morphs every window this build took over from what the old build drew to what this one renders
/// and puts its first frame up. Returns (windows, nodes morphing).
#[cfg(target_os = "macos")]
fn finish_adopt(cx: &mut Cx) -> (usize, usize) {
    let adopted = std::mem::take(&mut cx.hot.adopted);
    let now = crate::sys::media_time();
    cx.hot.start = now;
    let (mut windows, mut morphed) = (0, 0);
    for (w, snap) in adopted {
        if cx.windows.get(w).is_some_and(|s| !s.closing) {
            windows += 1;
            morphed += morph_window(cx, w, snap, now);
        }
    }
    (windows, morphed)
}

/// Lays window `w` out as this build renders it, seeds the morph from the old build's `snap`, and
/// draws its first frame at `now`, the morph's start. Returns how many nodes morph.
#[cfg(target_os = "macos")]
fn morph_window(cx: &mut Cx, w: usize, snap: WindowSnap, now: f64) -> usize {
    use crate::input::TreeRef;
    use crate::node::NONE;
    cx.frame_now = now;
    cx.tick_scrolls(w, now);
    cx.render_window(w);
    cx.layout_if_needed(w);
    cx.paint_only(w);
    struct Prior<'a> {
        node: &'a HotNodeSnap,
        stays: bool,
        draws: bool,
    }
    let mut old: KeyMap<_> = snap.nodes.iter().map(|node| (node.id, Prior { node, stays: false, draws: false })).collect();
    let target = &cx.windows[w].input.nodes;
    let mut seeds = 0;
    let mut ids: KeyMap<Vec<u64>> = KeyMap::default();
    for (i, n) in target.iter().enumerate() {
        let prior = old.get_mut(&n.id).map(|p| {
            p.stays = true;
            p.node
        });
        let (TreeRef::View(view), _) = target.painted_tree(n.tree()) else { continue };
        let parent = target.parent_at(i as u32);
        let Some(tree) = cx.tree_of(w, n) else { continue };
        let d = &tree.nodes[n.idx() as usize];
        let ids = ids.entry(view as u64).or_insert_with(|| {
            let mut ids = Vec::new();
            crate::anim::node_ids(tree, &mut ids);
            ids
        });
        let (to, id) = (d.style, (view, ids[n.idx() as usize]));
        let from = match prior {
            Some(node) => from_snap(&node.style, &to),
            None if parent != NONE && old.contains_key(&target[parent as usize].id) && to.opacity > 0.0 => Style { opacity: 0.0, ..to },
            None => continue,
        };
        if from != to {
            cx.anims.seed_morph(id, from, to, now, Spring::SMOOTH);
            seeds += 1;
        }
    }
    if seeds != 0 {
        let (changed, _) = cx.animate(w, now);
        if changed {
            cx.windows[w].needs_layout = true;
        }
        cx.layout_if_needed(w);
        cx.paint_only(w);
    }
    let start = &cx.windows[w].input.nodes;
    let mut applied = vec![Point::default(); start.len()];
    let mut glides = KeyMap::default();
    let mut moved = 0;
    for (i, n) in start.iter().enumerate() {
        let parent = start.parent_at(i as u32);
        let inherited = if parent != NONE { applied[parent as usize] } else { Point::default() };
        applied[i] = inherited;
        if let Some(prior) = old.get(&n.id) {
            let o = &prior.node.rect;
            let want = Point { x: o[0] - n.rect.x, y: o[1] - n.rect.y };
            let local = Point { x: want.x - inherited.x, y: want.y - inherited.y };
            if local.x.abs() > 0.25 || local.y.abs() > 0.25 {
                glides.insert(n.id, (i, local));
                moved += 1;
                applied[i] = want;
            }
        }
    }
    let (mut visual, mut kept) = (0usize, 0usize);
    for n in snap.nodes.iter().rev() {
        let p = old.get_mut(&n.id).expect("all old ids indexed");
        if n.has_visual {
            visual += 1;
            kept += usize::from(p.stays);
        }
        if n.has_visual || p.draws {
            p.draws = true;
            if let Some(parent) = old.get_mut(&n.parent_id) {
                parent.draws = true;
            }
        }
    }
    let whole = Rect::new(0.0, 0.0, snap.win.w, snap.win.h);
    let crops: Vec<(Rect, Rect)> = if visual > 0 && kept * 4 < visual {
        vec![(whole, whole)]
    } else {
        snap.nodes
            .iter()
            .filter(|n| {
                let p = &old[&n.id];
                !p.stays && p.draws && (n.parent_id == 0 || old.get(&n.parent_id).is_some_and(|parent| parent.stays))
            })
            .map(|n| (rect_of(n.rect), rect_of(n.clip)))
            .filter(|(r, c)| !r.intersect(c).is_empty())
            .collect()
    };
    let exit = match (crops.is_empty(), snap.texture) {
        (false, Some(t)) => Some(HotExit { image: cx.gpu.get_mut().add_image(t), win: snap.win, crops }),
        _ => None,
    };
    let count = seeds + moved + exit.as_ref().map_or(0, |e| e.crops.len());
    let win = &mut cx.windows[w];
    if !glides.is_empty() {
        win.slides.retain(|s| !glides.contains_key(&s.0));
        win.slides.reserve(glides.len());
        for (i, n) in win.input.nodes.iter().enumerate() {
            if let Some(&(at, d)) = glides.get(&n.id) && at == i {
                win.slides.push((n.id, d, u64::MAX));
            }
        }
    }
    if !glides.is_empty() || exit.is_some() {
        win.hot_morph = Some(Box::new(HotMorph { start: now, spring: Spring::SMOOTH, glides, exit, progress: 0.0 }));
    }
    win.present_now = true;
    win.drawn_at = None;
    cx.frame(w, now);
    count
}

/// Probe arguments are comma-separated keys or x:y pairs. Only the two ASCII
/// separators are special, including when a key contains non-ASCII characters.
#[cfg(target_os = "macos")]
#[inline(never)]
fn split_arg(text: &str, delim: u8) -> (&str, Option<&str>) {
    let Some(at) = text.bytes().position(|b| b == delim) else { return (text, None) };
    (&text[..at], Some(&text[at + 1..]))
}

#[cfg(target_os = "macos")]
fn arg_list(mut list: Option<&str>) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        let (part, rest) = split_arg(list?, b',');
        list = rest;
        Some(part)
    })
}

/// The corner on a keyed wrapper, or the first non-zero corner inside it.
#[cfg(target_os = "macos")]
fn child_radius(cx: &Cx, window: usize, i: u32) -> f32 {
    let nodes = &cx.windows[window].input.nodes;
    for j in i + 1..nodes.len() as u32 {
        let parent = nodes.parent_at(j);
        if parent == crate::node::NONE || parent < i {
            break;
        }
        let n = nodes.node_at(j);
        if let Some((_, d, _)) = cx.painted_data(window, &n) {
            let r = painted_radius(d.style.radius[0], n.rect.w, n.rect.h);
            if r > 0.0 {
                return r;
            }
        }
    }
    0.0
}

/// `coffee hot-probe [--at SECONDS] [--keys K,..] [--pixels X:Y,..]`, to see what a hot update left
/// on screen: draws `window`'s frame at SECONDS after the last hot update's first frame, then prints the build,
/// the window, and the keyed nodes, scroll containers, fields and pixels asked about.
#[cfg(target_os = "macos")]
#[cold]
pub(crate) fn probe(cx: &mut Cx, window: usize, args: &[&str]) -> String {
    use std::fmt::Write;
    #[inline(never)]
    fn opt<'a>(args: &[&'a str], name: &str) -> Option<&'a str> {
        args.windows(2).find(|pair| pair[0] == name).map(|pair| pair[1])
    }
    if cx.windows.get(window).is_none() {
        return "error: no window\n".into();
    }
    if let Some(t) = opt(args, "--at").and_then(|t| t.parse::<f64>().ok()) {
        cx.frame(window, cx.hot.start + t);
        cx.turned(window);
    }
    let mut out = format!("gen {} pid {}\n", cx.hot_generation(), std::process::id());
    let st = &cx.windows[window];
    let _ = writeln!(
        out,
        "window {window} server {} ns {:#x} key {} morphing {} anims {} tracked {} requested {} slides {}",
        st.platform.number(),
        st.platform.window.id() as usize,
        st.key as u8,
        st.hot_morph.is_some() as u8,
        cx.anims.active() as u8,
        cx.anims.tracked(),
        st.frame_requested as u8,
        st.slides.len(),
    );
    for key in arg_list(opt(args, "--keys")) {
        let id = crate::node::key_hash(key);
        match st.input.find(id) {
            Some(i) => {
                let n = st.input.nodes.node_at(i);
                let (style, text) = match cx.painted_data(window, &n) {
                    Some((t, d, kind)) => {
                        let text = if let crate::node::Kind::Text(s) = kind { Some(crate::inspect::encode_text(t.str(s))) } else { None };
                        (&d.style, text)
                    }
                    None => (&Style::DEFAULT, None),
                };
                let text = text.as_deref().unwrap_or("-");
                let r = n.rect;
                let own_radius = painted_radius(style.radius[0], r.w, r.h);
                let child = if own_radius > 0.0 { own_radius } else { child_radius(cx, window, i) };
                let _ = writeln!(
                    out,
                    "node {key} {} {} {} {} bg {:.4} {:.4} {:.4} {:.4} radius {:.2} opacity {:.4} text {text} pad {:.2} {:.2} {:.2} {:.2} child_radius {:.2}",
                    r.x, r.y, r.w, r.h, style.bg.r, style.bg.g, style.bg.b, style.bg.a, own_radius, style.opacity,
                    style.pad[0], style.pad[1], style.pad[2], style.pad[3], child
                );
            }
            None => {
                let _ = writeln!(out, "node {key} none");
            }
        }
        if let Some(s) = st.scrollers.get(&id) {
            let o = s.state.offset();
            let _ = writeln!(out, "scroll {key} {} {}", o.x, o.y);
        }
        if let Some(f) = st.fields.get(&id) {
            let model = f.model.borrow();
            let (cursor, anchor) = (model.caret().0, model.anchor());
            let _ = writeln!(
                out,
                "field {key} cursor {cursor} anchor {anchor} focus {} active {} text {}",
                (st.input.focus == Some(id)) as u8,
                (st.active_field == Some(id)) as u8,
                crate::inspect::encode_text(model.text())
            );
        }
    }
    let scale = st.scale as f32;
    let mut shot = None;
    for xy in arg_list(opt(args, "--pixels")) {
        let (x, Some(y)) = split_arg(xy, b':') else { continue };
        let (Ok(x), Ok(y)) = (x.parse::<f32>(), y.parse::<f32>()) else { continue };
        let Some((pw, ph, bgra)) = shot.get_or_insert_with(|| cx.shot_pixels(window)) else { break };
        let (px, py) = (((x * scale) as u32).min(*pw - 1), ((y * scale) as u32).min(*ph - 1));
        let i = ((py * *pw + px) * 4) as usize;
        let _ = writeln!(out, "pixel {x} {y} {} {} {} {}", bgra[i + 2], bgra[i + 1], bgra[i], bgra[i + 3]);
    }
    out
}
