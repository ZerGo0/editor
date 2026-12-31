//! CoreGraphics: bitmap contexts that glyphs are rasterized into.

use super::cf::{Cf, CFTypeRef};
use super::ct::CtFont;
use super::CGFloat;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;

const ALPHA_ONLY: u32 = 7;
const PREMULTIPLIED_FIRST: u32 = 2;
const BYTE_ORDER_32_LITTLE: u32 = 2 << 12;
const TEXT_FILL_STROKE: i32 = 2;
const LINE_JOIN_ROUND: i32 = 1;
const BLEND_NORMAL: i32 = 0;
const BLEND_DESTINATION_OVER: i32 = 21;

#[cfg_attr(not(coffee_dev), link(name = "CoreGraphics", kind = "framework"))]
unsafe extern "C" {
    static kCGColorSpaceSRGB: CFTypeRef;
    fn CGColorSpaceCreateWithName(name: CFTypeRef) -> CFTypeRef;
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CFTypeRef,
        info: u32,
    ) -> CFTypeRef;
    fn CGContextSaveGState(ctx: CFTypeRef);
    fn CGContextRestoreGState(ctx: CFTypeRef);
    fn CGContextSetShouldSmoothFonts(ctx: CFTypeRef, v: bool);
    fn CGContextSetAllowsFontSubpixelPositioning(ctx: CFTypeRef, v: bool);
    fn CGContextSetShouldSubpixelPositionFonts(ctx: CFTypeRef, v: bool);
    fn CGContextSetAllowsFontSubpixelQuantization(ctx: CFTypeRef, v: bool);
    fn CGContextSetShouldSubpixelQuantizeFonts(ctx: CFTypeRef, v: bool);
    fn CGContextSetGrayFillColor(ctx: CFTypeRef, gray: CGFloat, alpha: CGFloat);
    fn CGContextSetGrayStrokeColor(ctx: CFTypeRef, gray: CGFloat, alpha: CGFloat);
    fn CGContextSetTextDrawingMode(ctx: CFTypeRef, mode: i32);
    fn CGContextSetLineWidth(ctx: CFTypeRef, width: CGFloat);
    fn CGContextSetLineJoin(ctx: CFTypeRef, join: i32);
    fn CGContextShowGlyphsAtPositions(ctx: CFTypeRef, glyphs: *const u16, positions: *const super::CGPoint, count: usize);
    fn CGContextScaleCTM(ctx: CFTypeRef, sx: CGFloat, sy: CGFloat);
    fn CGBitmapContextCreateImage(ctx: CFTypeRef) -> CFTypeRef;
    fn CGContextDrawImage(ctx: CFTypeRef, rect: crate::sys::CGRect, image: CFTypeRef);
    fn CGContextSetAlpha(ctx: CFTypeRef, alpha: CGFloat);
    fn CGContextSetBlendMode(ctx: CFTypeRef, mode: i32);
    fn CGWarpMouseCursorPosition(p: crate::sys::CGPoint) -> i32;
    fn CGAssociateMouseAndMouseCursorPosition(connected: u32) -> i32;
    fn CGEventCreate(source: CFTypeRef) -> CFTypeRef;
    fn CGEventGetLocation(event: CFTypeRef) -> crate::sys::CGPoint;
}

/// Main display's backing scale before AppKit starts. Unlike NSScreen this is safe on a worker.
#[cfg(target_os = "macos")]
pub(crate) fn main_display_scale() -> Option<f64> {
    unsafe extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayCopyDisplayMode(display: u32) -> *const c_void;
        fn CGDisplayModeGetWidth(mode: *const c_void) -> usize;
        fn CGDisplayModeGetPixelWidth(mode: *const c_void) -> usize;
        fn CGDisplayModeRelease(mode: *const c_void);
    }
    // SAFETY: CoreGraphics display queries only; we own the copied mode until Release.
    unsafe {
        let mode = CGDisplayCopyDisplayMode(CGMainDisplayID());
        if mode.is_null() {
            return None;
        }
        let width = CGDisplayModeGetWidth(mode);
        let pixels = CGDisplayModeGetPixelWidth(mode);
        CGDisplayModeRelease(mode);
        (width != 0 && pixels != 0).then_some(pixels as f64 / width as f64)
    }
}

/// Moves the pointer to `p` in global display points (top-left of the main display), sending no
/// event, as `coffee drag` does so `NSEvent.mouseLocation` follows its events, and hands the
/// pointer straight back to the mouse rather than ignoring it for the quarter second a warp
/// otherwise does. The CGError if either fails.
pub fn warp_cursor(p: crate::sys::CGPoint) -> Result<(), i32> {
    // SAFETY: plain C calls with value arguments.
    match unsafe { (CGWarpMouseCursorPosition(p), CGAssociateMouseAndMouseCursorPosition(1)) } {
        (0, 0) => Ok(()),
        (0, e) | (e, _) => Err(e),
    }
}

/// Where the pointer is now, in global display points (top-left of the main display).
pub fn cursor_location() -> crate::sys::CGPoint {
    // SAFETY: a Create call (a null source is allowed), owned by `Cf` and released when it drops.
    let event = unsafe { Cf::own(CGEventCreate(std::ptr::null())) };
    // SAFETY: a live CGEvent.
    event.map_or(crate::sys::CGPoint { x: 0.0, y: 0.0 }, |e| unsafe { CGEventGetLocation(e.ptr()) })
}

/// False only if the user set `AppleFontSmoothing` to 0, which turns smoothing off for all text.
pub fn font_smoothing_allowed() -> bool {
    static ALLOWED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ALLOWED.get_or_init(|| super::cf::app_preference_i64("AppleFontSmoothing") != Some(0))
}

/// A CGBitmapContext drawing into pixels we own. Rows are top to bottom, tightly packed.
pub struct Bitmap {
    ctx: Cf,
    pixels: Vec<u8>,
    prepared: Cell<Option<(u64, u8, bool)>>,
    glyph_font: Cell<Option<CtFont>>,
    pub width: usize,
    pub height: usize,
}

#[derive(Clone, Copy)]
pub(crate) struct GlyphStyle {
    pub scale: f64,
    pub stroke: f64,
    pub level: u8,
    pub smoothing: bool,
}

const MAX_ALPHA_BYTES: usize = 4096;
const MAX_COLOR_BYTES: usize = 16384;

pub(crate) const GLYPH_SIDE: usize = 128;

const EXTRA_ALPHA: usize = 15;

/// A whole first frame can be drawn by workers. Prime the owner thread too so its first
/// single-glyph miss (often while scrolling) does not have to allocate a context backing.
pub(crate) fn prime_glyph_alpha() {
    GLYPH_ALPHA.with(|_| {});
    BATCH_ALPHA.with_borrow_mut(|spares| {
        if spares.capacity() == 0 {
            spares.reserve_exact(EXTRA_ALPHA);
        }
    });
}

thread_local! {
    static GLYPH_ALPHA: Cell<Option<Bitmap>> = Cell::new(Bitmap::alpha(GLYPH_SIDE, GLYPH_SIDE));
    static GLYPH_COLOR: Cell<Option<Bitmap>> = Cell::new(Bitmap::bgra(GLYPH_SIDE, GLYPH_SIDE));
    static BATCH_ALPHA: RefCell<Vec<Vec<u8>>> = const { RefCell::new(Vec::new()) };
    static SPARE_ALPHA: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
    static SPARE_COLOR: Cell<Vec<u8>> = const { Cell::new(Vec::new()) };
}

/// Frees the main thread's glyph buffers, for a build a hot update replaced.
#[cfg(target_os = "macos")]
pub(crate) fn retire() {
    drop(GLYPH_ALPHA.take());
    drop(GLYPH_COLOR.take());
    drop(BATCH_ALPHA.take());
    drop(SPARE_ALPHA.take());
    drop(SPARE_COLOR.take());
}

/// Keep the largest eligible buffer hot for single glyphs. A batch returns
/// many images together; keep its next-largest A8 buffers for the next run.
pub(crate) fn recycle_glyph_pixels(color: bool, mut pixels: Vec<u8>) {
    let (pool, limit) = if color { (&SPARE_COLOR, MAX_COLOR_BYTES) } else { (&SPARE_ALPHA, MAX_ALPHA_BYTES) };
    if (1..=limit).contains(&pixels.capacity()) {
        let _ = pool.try_with(|slot| {
            let mut spare = slot.take();
            if pixels.capacity() > spare.capacity() {
                std::mem::swap(&mut pixels, &mut spare);
            }
            slot.set(spare);
            if !color && pixels.capacity() != 0 {
                let _ = BATCH_ALPHA.try_with(|batch| {
                    let mut spares = batch.borrow_mut();
                    if spares.capacity() == 0 { return; }
                    if spares.len() == EXTRA_ALPHA {
                        if spares[0].capacity() >= pixels.capacity() { return; }
                        spares.remove(0);
                    }
                    let at = spares.partition_point(|s| s.capacity() < pixels.capacity());
                    spares.insert(at, pixels);
                });
            }
        });
    }
}

impl Bitmap {
    fn take_glyph_pixels(color: bool, len: usize) -> Vec<u8> {
        let (pool, limit) = if color { (&SPARE_COLOR, MAX_COLOR_BYTES) } else { (&SPARE_ALPHA, MAX_ALPHA_BYTES) };
        if len <= limit {
            let mut pixels = pool.try_with(Cell::take).unwrap_or_default();
            if !color && pixels.capacity() == 0 {
                pixels = BATCH_ALPHA.try_with(|batch| batch.borrow_mut().pop()).ok().flatten().unwrap_or_default();
            }
            pixels.clear();
            if !color && pixels.capacity() < len { pixels.reserve_exact(len.next_power_of_two()); }
            else { pixels.reserve(len); }
            pixels
        } else {
            Vec::with_capacity(len)
        }
    }

    /// One byte of coverage per pixel, cleared to 0. `None` if CoreGraphics refuses the size.
    pub fn alpha(width: usize, height: usize) -> Option<Bitmap> {
        let len = width * height;
        let mut pixels = Self::take_glyph_pixels(false, len);
        pixels.resize(len, 0);
        Bitmap::with_pixels(pixels, width, height, false)
    }

    /// Raster-only scratch. The bottom-left origin stays at (0,0), so the caller draws at the
    /// exact same pen in user space. Read out only the bottom rows, in top-to-bottom order.
    pub(crate) fn glyph_pixels(width: usize, height: usize, color: bool, style: GlyphStyle, draw: impl FnOnce(&Bitmap)) -> Option<Vec<u8>> {
        const SIDE: usize = GLYPH_SIDE;
        let fresh = false;
        let GlyphStyle { scale, stroke, level, smoothing } = style;
        let bitmap = |w, h| if color { Self::bgra(w, h) } else { Self::alpha(w, h) };
        if fresh || !(1..=SIDE).contains(&width) || !(1..=SIDE).contains(&height) {
            let b = bitmap(width, height)?;
            b.prepare_for_glyphs(scale, stroke, level, smoothing);
            draw(&b);
            return Some(b.into_pixels());
        }
        let slot = if color { &GLYPH_COLOR } else { &GLYPH_ALPHA };
        let mut b = slot.try_with(Cell::take).ok().flatten().or_else(|| bitmap(SIDE, SIDE))?;
        let bpp = if color { 4 } else { 1 };
        let stride = SIDE * bpp;
        let start = (SIDE - height) * stride;
        let row_bytes = width * bpp;
        let rows = &mut b.pixels[start..];
        if row_bytes <= 32 {
            for row in rows.chunks_exact_mut(stride) {
                row[..32].fill(0);
            }
        } else {
            for row in rows.chunks_exact_mut(stride) {
                row[..row_bytes].fill(0);
            }
        }
        let key = (scale.to_bits(), level, smoothing);
        if stroke > 0.0 || b.prepared.get() != Some(key) {
            b.reset_glyphs();
            // SAFETY: save the pristine state once per style. On unwind b drops rather
            // than returning to TLS. Restoring instead of inverting the CTM avoids drift.
            unsafe { CGContextSaveGState(b.ctx.ptr()) };
            b.prepare_for_glyphs(scale, stroke, level, smoothing);
            b.prepared.set(Some(key));
        }
        draw(&b);
        if stroke > 0.0 {
            b.reset_glyphs();
        }
        let len = height * row_bytes;
        let mut out = Self::take_glyph_pixels(color, len);
        let rows = &b.pixels[start..];
        // SAFETY: width and height are in 1..=SIDE, so each of these height rows
        // has stride >= row_bytes. Both constructors give an empty, separate Vec
        // with room for len bytes. Initialize each tight row before publishing len.
        unsafe {
            for y in 0..height {
                let src = rows.as_ptr().add(y * stride);
                let dst = out.as_mut_ptr().add(y * row_bytes);
                #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
                copy_glyph_row(src, dst, row_bytes);
                #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
                std::ptr::copy_nonoverlapping(src, dst, row_bytes);
            }
            out.set_len(len);
        }
        let _ = slot.try_with(|slot| slot.set(Some(b)));
        Some(out)
    }

    /// Draw filled glyphs in the bottom `height` rows. Only the main thread
    /// reuses its primed scratch; don't pin a full context to every dispatch
    /// worker for one short run.
    pub(crate) fn glyph_grid(height: usize, style: GlyphStyle, draw: impl FnOnce(&Bitmap)) -> Option<()> {
        debug_assert_eq!(style.stroke, 0.0);
        if crate::sys::is_main_thread() {
            return Self::pooled_glyph_grid(height, style, draw);
        }
        let b = Self::alpha(GLYPH_SIDE, height)?;
        b.prepare_for_glyphs(style.scale, 0.0, style.level, style.smoothing);
        draw(&b);
        Some(())
    }

    fn pooled_glyph_grid(height: usize, style: GlyphStyle, draw: impl FnOnce(&Bitmap)) -> Option<()> {
        const SIDE: usize = GLYPH_SIDE;
        let mut b = GLYPH_ALPHA.try_with(Cell::take).ok().flatten().or_else(|| Self::alpha(SIDE, SIDE))?;
        b.pixels[(SIDE - height) * SIDE..].fill(0);
        let key = (style.scale.to_bits(), style.level, style.smoothing);
        if b.prepared.get() != Some(key) {
            b.reset_glyphs();
            // SAFETY: keep the same single saved, unscaled state as glyph_pixels.
            unsafe { CGContextSaveGState(b.ctx.ptr()) };
            b.prepare_for_glyphs(style.scale, 0.0, style.level, style.smoothing);
            b.prepared.set(Some(key));
        }
        draw(&b);
        let _ = GLYPH_ALPHA.try_with(|slot| slot.set(Some(b)));
        Some(())
    }

    /// Tight A8 crop of one cell. `x` and `y` count from the bitmap's top left.
    pub(crate) fn grid_pixels(&self, x: usize, y: usize, width: usize, height: usize) -> Vec<u8> {
        let stride = GLYPH_SIDE;
        let rows = &self.pixels[y * stride + x..];
        assert!((1..=GLYPH_SIDE).contains(&height) && width <= stride && (height - 1) * stride + width <= rows.len());
        let len = height * width;
        let mut out = Self::take_glyph_pixels(false, len);
        // SAFETY: each source row has at least width accessible bytes, including
        // the last, possibly partial stride. Initialize each tight row in a separate
        // empty Vec with capacity for len bytes before publishing its length.
        unsafe {
            for y in 0..height {
                let src = rows.as_ptr().add(y * stride);
                let dst = out.as_mut_ptr().add(y * width);
                #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
                copy_glyph_row(src, dst, width);
                #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
                std::ptr::copy_nonoverlapping(src, dst, width);
            }
            out.set_len(len);
        }
        out
    }

    /// Premultiplied BGRA in sRGB, cleared to 0.
    pub fn bgra(width: usize, height: usize) -> Option<Bitmap> {
        Bitmap::with_pixels(vec![0; width * height * 4], width, height, true)
    }

    /// Premultiplied BGRA in sRGB holding `pixels` (`width * height * 4` bytes).
    pub fn bgra_from(pixels: Vec<u8>, width: usize, height: usize) -> Option<Bitmap> {
        assert_eq!(pixels.len(), width * height * 4, "bgra_from: wrong pixel count");
        Bitmap::with_pixels(pixels, width, height, true)
    }

    fn with_pixels(mut pixels: Vec<u8>, width: usize, height: usize, color: bool) -> Option<Bitmap> {
        thread_local! {
            // SAFETY: CoreGraphics supplies the sRGB name. Cf owns the Create reference until thread exit.
            static SRGB: Cf = unsafe { Cf::own(CGColorSpaceCreateWithName(kCGColorSpaceSRGB)) }.expect("no sRGB color space");
        }
        if width == 0 || height == 0 {
            return None;
        }
        // SAFETY: The pixel buffer outlives the context, which retains the color space beyond the thread-local borrow.
        let ctx = unsafe {
            if color {
                SRGB.with(|space| {
                    CGBitmapContextCreate(
                        pixels.as_mut_ptr().cast(),
                        width,
                        height,
                        8,
                        width * 4,
                        space.ptr(),
                        PREMULTIPLIED_FIRST | BYTE_ORDER_32_LITTLE,
                    )
                })
            } else {
                CGBitmapContextCreate(pixels.as_mut_ptr().cast(), width, height, 8, width, std::ptr::null(), ALPHA_ONLY)
            }
        };
        let ctx = unsafe { Cf::own(ctx) }?;
        Some(Bitmap { ctx, pixels, prepared: Cell::new(None), glyph_font: Cell::new(None), width, height })
    }

    fn reset_glyphs(&self) {
        if self.prepared.take().is_some() {
            self.glyph_font.set(None);
            // SAFETY: paired with the single outstanding save in glyph_pixels or glyph_grid.
            unsafe { CGContextRestoreGState(self.ctx.ptr()) };
        }
    }

    /// CTFontDrawGlyphs leaves the font, size and text matrix installed. Reuse
    /// them for consecutive monochrome fills on the same prepared context.
    pub(crate) fn fill_glyph(&self, font: &CtFont, glyph: u16, at: super::CGPoint) {
        self.fill_glyphs(font, &[glyph], &[at]);
    }

    pub(crate) fn fill_glyphs(&self, font: &CtFont, glyphs: &[u16], at: &[super::CGPoint]) {
        assert_eq!(glyphs.len(), at.len());
        let last = self.glyph_font.take();
        if last.as_ref().is_some_and(|f| f.cf().ptr() == font.cf().ptr()) {
            // SAFETY: the context still has this font, both slices have the
            // same length and both drawing APIs take user-space positions.
            unsafe { CGContextShowGlyphsAtPositions(self.ctx.ptr(), glyphs.as_ptr(), at.as_ptr(), glyphs.len()) };
            self.glyph_font.set(last);
        } else {
            font.draw_glyphs(glyphs, at, self);
            if self.prepared.get().is_some() && crate::sys::is_main_thread() {
                self.glyph_font.set(Some(font.clone()));
            }
        }
    }

    /// A CGImage of the pixels as they are now, copied.
    pub fn image(&self) -> Option<Cf> {
        // SAFETY: a Create call on a live bitmap context, owned by `Cf` and released when it drops.
        unsafe { Cf::own(CGBitmapContextCreateImage(self.ctx.ptr())) }
    }

    /// Draws a CGImage over the pixels at `rect`, given in pixels from the top-left.
    pub fn draw_image(&self, image: CFTypeRef, rect: crate::sys::CGRect) {
        self.reset_glyphs();
        let flipped = crate::sys::CGRect::new(rect.origin.x, self.height as f64 - rect.origin.y - rect.size.height, rect.size.width, rect.size.height);
        unsafe { CGContextDrawImage(self.ctx.ptr(), flipped, image) };
    }

    /// Draws a CGImage at `alpha` at `rect`, given in pixels from the top-left: over the pixels, or
    /// with `under`, beneath what's already there.
    pub fn composite(&self, image: CFTypeRef, rect: crate::sys::CGRect, alpha: f32, under: bool) {
        self.reset_glyphs();
        unsafe {
            CGContextSetAlpha(self.ctx.ptr(), alpha as CGFloat);
            CGContextSetBlendMode(self.ctx.ptr(), if under { BLEND_DESTINATION_OVER } else { BLEND_NORMAL });
        }
        self.draw_image(image, rect);
        unsafe {
            CGContextSetAlpha(self.ctx.ptr(), 1.0);
            CGContextSetBlendMode(self.ctx.ptr(), BLEND_NORMAL);
        }
    }

    /// Sets the context up for drawing glyphs the way AppKit draws text: grayscale antialiasing with
    /// the system's font smoothing at dilation `level` (0 none, 4 white ink's), exact subpixel
    /// positions (no quantization), user space scaled by `scale`. `stroke` > 0 also strokes outlines
    /// that many points wide (synthetic bold). `smoothing` off draws the outlines as they are, with
    /// no dilation, as AppKit does with `shouldSmoothFonts` off.
    pub fn prepare_for_glyphs(&self, scale: f64, stroke: f64, level: u8, smoothing: bool) {
        let c = self.ctx.ptr();
        let ink = level as CGFloat * 0.25;
        unsafe {
            if !smoothing {
                CGContextSetShouldSmoothFonts(c, false);
            } else if level > 0 {
                CGContextSetShouldSmoothFonts(c, true);
            }
            CGContextSetAllowsFontSubpixelPositioning(c, true);
            CGContextSetShouldSubpixelPositionFonts(c, true);
            CGContextSetAllowsFontSubpixelQuantization(c, false);
            CGContextSetShouldSubpixelQuantizeFonts(c, false);
            CGContextSetGrayFillColor(c, ink, 1.0);
            if scale != 1.0 {
                CGContextScaleCTM(c, scale, scale);
            }
            if stroke > 0.0 {
                CGContextSetGrayStrokeColor(c, ink, 1.0);
                CGContextSetLineWidth(c, stroke);
                CGContextSetLineJoin(c, LINE_JOIN_ROUND);
                CGContextSetTextDrawingMode(c, TEXT_FILL_STROKE);
            }
        }
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Releases the context and returns the pixels.
    pub fn into_pixels(self) -> Vec<u8> {
        let Bitmap { ctx, pixels, .. } = self;
        drop(ctx);
        pixels
    }

    pub(super) fn ctx(&self) -> CFTypeRef {
        self.glyph_font.set(None);
        self.ctx.ptr()
    }
}

/// Copy `n` bytes between disjoint glyph rows without a memcpy call per row.
#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[inline]
unsafe fn copy_glyph_row(src: *const u8, dst: *mut u8, n: usize) {
    use std::arch::aarch64::{vld1_u8, vld1q_u8, vst1_u8, vst1q_u8};
    // SAFETY: both rows have n bytes. The last unaligned copy can overlap
    // earlier copies of the same bytes, but always ends exactly at the edge.
    unsafe {
        if n >= 16 {
            let last = n - 16;
            let mut x = 0;
            while x < last {
                vst1q_u8(dst.add(x), vld1q_u8(src.add(x)));
                x += 16;
            }
            vst1q_u8(dst.add(last), vld1q_u8(src.add(last)));
        } else if n >= 8 {
            vst1_u8(dst, vld1_u8(src));
            vst1_u8(dst.add(n - 8), vld1_u8(src.add(n - 8)));
        } else if n >= 4 {
            std::ptr::copy_nonoverlapping(src, dst, 4);
            std::ptr::copy_nonoverlapping(src.add(n - 4), dst.add(n - 4), 4);
        } else {
            for x in 0..n {
                *dst.add(x) = *src.add(x);
            }
        }
    }
}
