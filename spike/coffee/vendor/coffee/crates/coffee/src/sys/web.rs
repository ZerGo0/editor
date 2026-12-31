//! The browser host boundary: every function a `wasm32-unknown-unknown` Coffee build imports from
//! JavaScript (module `"coffee"`), behind safe wrappers of the same names, plus the one scratch
//! buffer JavaScript writes strings into before calling an export. The host side is `web/coffee.js`;
//! this file and it change together.
//!
//! Conventions, fixed for every import:
//! - `&str` crosses as UTF-8 `(ptr, len)` in bytes; `&[u8]` and `&[f32]` as `(ptr, element count)`;
//!   `&mut [f32; 4]` as `ptr` alone. Every integer is `u32` unless written otherwise.
//! - Calls are synchronous and borrow Wasm memory for the call only: JavaScript copies anything it
//!   keeps and never holds a memory view across calls (memory may grow and detach it).
//! - Positions are `f32` CSS logical pixels, top-left origin. Times are `f64` seconds.
//! - No import calls back into Wasm before it returns.
//!
//! Std only; no other crate. Native builds never compile this module.

#![allow(dead_code, clippy::missing_safety_doc)]

use std::cell::RefCell;

/// The raw imports. Private: the rest of the crate goes through the wrappers below.
mod raw {
    #[link(wasm_import_module = "coffee")]
    unsafe extern "C" {
        pub fn now() -> f64;
        pub fn request_frame();
        pub fn schedule(token: u32, delay_ms: f64);
        pub fn cancel(token: u32);
        pub fn cursor(css: *const u8, css_len: usize);
        pub fn title(s: *const u8, s_len: usize);
        pub fn report(s: *const u8, s_len: usize);
        pub fn present(commands: *const f32, count: usize, scale: f32);
        pub fn measure(s: *const u8, s_len: usize, font: *const u8, font_len: usize, tracking: f32, out: *mut f32);
        pub fn run(s: *const u8, s_len: usize, font: *const u8, font_len: usize, tracking: f32, scale: f32) -> u32;
        pub fn drop_run(id: u32);
        pub fn image(id: u32, kind: u32, w: u32, h: u32, data: *const u8, data_len: usize);
        pub fn drop_image(id: u32);
        pub fn edit(
            enabled: u32,
            multiline: u32,
            value: *const u8,
            value_len: usize,
            start: u32,
            end: u32,
            x: f32,
            y: f32,
            w: f32,
            h: f32,
            font: *const u8,
            font_len: usize,
            color: u32,
            selection_direction: u32,
        );
        pub fn semantics(json: *const u8, json_len: usize);
        pub fn clipboard(s: *const u8, s_len: usize);
        pub fn segment(text: *const u8, text_len: usize, offset: u32, mode: u32) -> u32;
    }
}

/// `image` kind: `w * h * 4` bytes of premultiplied BGRA, rows top to bottom.
pub const IMAGE_BGRA_PREMULTIPLIED: u32 = 0;
/// `image` kind: encoded file bytes (PNG, JPEG, ...) the browser decodes; `w`, `h` are 0.
pub const IMAGE_ENCODED: u32 = 1;
/// `image` kind: a UTF-8 URL the browser fetches and decodes; `w`, `h` are 0.
pub const IMAGE_URL: u32 = 2;

/// `segment` modes: the UTF-16 offset of the previous/next grapheme or word boundary.
pub const SEGMENT_PREV_GRAPHEME: u32 = 0;
pub const SEGMENT_NEXT_GRAPHEME: u32 = 1;
pub const SEGMENT_PREV_WORD: u32 = 2;
pub const SEGMENT_NEXT_WORD: u32 = 3;

/// `edit` selection direction.
pub const DIRECTION_FORWARD: u32 = 0;
pub const DIRECTION_BACKWARD: u32 = 1;

/// Modifier bits in `coffee_pointer`, `coffee_wheel` and `coffee_key`.
pub const MOD_CMD: u32 = 1;
pub const MOD_SHIFT: u32 = 2;
pub const MOD_ALT: u32 = 4;
pub const MOD_CTRL: u32 = 8;

/// `coffee_pointer` kinds.
pub const POINTER_MOVE: u32 = 0;
pub const POINTER_DOWN: u32 = 1;
pub const POINTER_UP: u32 = 2;
pub const POINTER_EXIT: u32 = 3;
pub const POINTER_CANCEL: u32 = 4;

/// The browser host. A zero-sized handle: every method is a static call into an import.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Host;

/// The clock and the frame request.
pub(crate) trait Platform {
    /// Seconds on the host's monotonic clock (`performance.now() / 1000`), the clock frames carry.
    fn now() -> f64;
    /// Asks for one `coffee_frame` on the next animation frame; repeats before it coalesce.
    fn request_frame();
}

/// The one browser window: its title and its cursor.
pub(crate) trait Window {
    fn title(s: &str);
    /// A CSS `cursor` value.
    fn cursor(css: &str);
}

/// The scene renderer.
pub(crate) trait Renderer {
    /// Draws one frame from fixed 112-`f32` records; `scale` is the device pixel ratio.
    fn present(commands: &[f32], scale: f32);
}

/// Text measurement and shaped runs.
pub(crate) trait Text {
    /// Writes `[width, ascent, descent, line height]` in CSS logical pixels.
    fn measure(s: &str, font: &str, tracking: f32, out: &mut [f32; 4]);
    /// Shapes and rasterizes `s` at `scale`; returns a nonzero run handle.
    fn run(s: &str, font: &str, tracking: f32, scale: f32) -> u32;
    fn drop_run(id: u32);
}

/// The DOM text editor behind a focused text input.
pub(crate) trait Input {
    #[allow(clippy::too_many_arguments)]
    fn edit(
        enabled: u32,
        multiline: u32,
        value: &str,
        start: u32,
        end: u32,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        font: &str,
        color: u32,
        selection_direction: u32,
    );
}

impl Platform for Host {
    fn now() -> f64 {
        unsafe { raw::now() }
    }
    fn request_frame() {
        unsafe { raw::request_frame() }
    }
}

impl Window for Host {
    fn title(s: &str) {
        unsafe { raw::title(s.as_ptr(), s.len()) }
    }
    fn cursor(css: &str) {
        unsafe { raw::cursor(css.as_ptr(), css.len()) }
    }
}

impl Renderer for Host {
    fn present(commands: &[f32], scale: f32) {
        unsafe { raw::present(commands.as_ptr(), commands.len(), scale) }
    }
}

impl Text for Host {
    fn measure(s: &str, font: &str, tracking: f32, out: &mut [f32; 4]) {
        unsafe { raw::measure(s.as_ptr(), s.len(), font.as_ptr(), font.len(), tracking, out.as_mut_ptr()) }
    }
    fn run(s: &str, font: &str, tracking: f32, scale: f32) -> u32 {
        unsafe { raw::run(s.as_ptr(), s.len(), font.as_ptr(), font.len(), tracking, scale) }
    }
    fn drop_run(id: u32) {
        unsafe { raw::drop_run(id) }
    }
}

impl Input for Host {
    fn edit(
        enabled: u32,
        multiline: u32,
        value: &str,
        start: u32,
        end: u32,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        font: &str,
        color: u32,
        selection_direction: u32,
    ) {
        unsafe {
            raw::edit(
                enabled,
                multiline,
                value.as_ptr(),
                value.len(),
                start,
                end,
                x,
                y,
                w,
                h,
                font.as_ptr(),
                font.len(),
                color,
                selection_direction,
            )
        }
    }
}

/// Seconds on the host's monotonic clock.
pub fn now() -> f64 {
    <Host as Platform>::now()
}

/// Asks for one `coffee_frame` on the next animation frame.
pub fn request_frame() {
    <Host as Platform>::request_frame()
}

/// Calls `coffee_timer(token)` once after `delay_ms`; scheduling a live token again replaces it.
pub fn schedule(token: u32, delay_ms: f64) {
    unsafe { raw::schedule(token, delay_ms) }
}

/// Cancels a scheduled token; an unknown or fired token is ignored.
pub fn cancel(token: u32) {
    unsafe { raw::cancel(token) }
}

/// Sets the canvas's CSS `cursor`.
pub fn cursor(css: &str) {
    <Host as Window>::cursor(css)
}

/// Sets `document.title`.
pub fn title(s: &str) {
    <Host as Window>::title(s)
}

/// Writes a diagnostic line to the console.
pub fn report(s: &str) {
    unsafe { raw::report(s.as_ptr(), s.len()) }
}

/// Draws one frame: `commands.len()` is a multiple of 112, `scale` the device pixel ratio.
pub fn present(commands: &[f32], scale: f32) {
    <Host as Renderer>::present(commands, scale)
}

/// Measures one line: `out` gets `[width, ascent, descent, line height]` in CSS logical pixels.
pub fn measure(s: &str, font: &str, tracking: f32, out: &mut [f32; 4]) {
    <Host as Text>::measure(s, font, tracking, out)
}

/// Shapes one line into a run the renderer draws by handle; nonzero.
pub fn run(s: &str, font: &str, tracking: f32, scale: f32) -> u32 {
    <Host as Text>::run(s, font, tracking, scale)
}

/// Frees a run handle.
pub fn drop_run(id: u32) {
    <Host as Text>::drop_run(id)
}

/// Uploads image `id`: `kind` 0 premultiplied BGRA (`w * h * 4` bytes), 1 encoded bytes, 2 a
/// UTF-8 URL. Kinds 1 and 2 answer later with `coffee_image(id, w, h)`, `w == 0` on failure.
pub fn image(id: u32, kind: u32, w: u32, h: u32, data: &[u8]) {
    unsafe { raw::image(id, kind, w, h, data.as_ptr(), data.len()) }
}

/// Frees image `id`.
pub fn drop_image(id: u32) {
    unsafe { raw::drop_image(id) }
}

/// Focuses and syncs (enabled 1) or blurs (0) the DOM editor: `start <= end` in UTF-16 units,
/// the rect in CSS pixels, `color` 0xRRGGBBAA, `selection_direction` 1 backward.
#[allow(clippy::too_many_arguments)]
pub fn edit(
    enabled: u32,
    multiline: u32,
    value: &str,
    start: u32,
    end: u32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    font: &str,
    color: u32,
    selection_direction: u32,
) {
    <Host as Input>::edit(enabled, multiline, value, start, end, x, y, w, h, font, color, selection_direction)
}

/// Replaces the accessibility mirror with this frame's JSON array of semantic records.
pub fn semantics(json: &str) {
    unsafe { raw::semantics(json.as_ptr(), json.len()) }
}

/// Writes `s` to the system clipboard.
pub fn clipboard(s: &str) {
    unsafe { raw::clipboard(s.as_ptr(), s.len()) }
}

/// The UTF-16 offset of the boundary before or after UTF-16 `offset` in `text`: `mode` 0/1
/// previous/next grapheme, 2/3 previous/next word.
pub fn segment(text: &str, offset: u32, mode: u32) -> u32 {
    unsafe { raw::segment(text.as_ptr(), text.len(), offset, mode) }
}

thread_local! {
    /// The one ingress buffer JavaScript writes UTF-8 into before an export that takes a `len`.
    static BUFFER: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Export: makes the ingress buffer at least `len` bytes and returns where JavaScript writes
/// them. The pointer is good until the next `coffee_buffer` call; take a fresh memory view after
/// this returns, since growing the buffer may grow memory.
#[unsafe(no_mangle)]
pub extern "C" fn coffee_buffer(len: u32) -> *mut u8 {
    BUFFER.with(|b| {
        let mut b = b.borrow_mut();
        let len = len as usize;
        if b.len() < len {
            b.resize(len, 0);
        }
        b.as_mut_ptr()
    })
}

/// The first `len` bytes JavaScript wrote into the ingress buffer, as a string. Checked: a `len`
/// past the buffer is clamped and invalid UTF-8 becomes U+FFFD.
pub fn incoming(len: u32) -> String {
    BUFFER.with(|b| {
        let b = b.borrow();
        let bytes = &b[..(len as usize).min(b.len())];
        match std::str::from_utf8(bytes) {
            Ok(s) => s.to_owned(),
            Err(_) => String::from_utf8_lossy(bytes).into_owned(),
        }
    })
}
