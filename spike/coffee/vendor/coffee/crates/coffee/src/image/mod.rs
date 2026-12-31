//! Images: files and bytes decoded by ImageIO at the size they're drawn, SF Symbols drawn by
//! AppKit, raw pixels the app made, and the cache that keeps them on the GPU.
//!
//! Everything here produces BGRA8 premultiplied sRGB pixels (`Decoded`). The cache decides
//! what to decode and when; the renderer's `upload_image`/`add_image`/`free_image` move pixels
//! to and from the GPU, called through closures the cache is handed. Given the GPU device, a
//! decode thread also makes the texture, so the main thread only registers it; `cache` drives that
//! from a frame.

mod cache;
mod decode;
mod part;
mod symbol;

pub(crate) use cache::{DEFAULT_BUDGET, ImageCache, default_concurrency};
pub(crate) use decode::image_size as read_image_size;
pub(crate) use symbol::prewarm_symbols;

/// An image file's size in pixels (orientation applied), read from its header without decoding.
/// `None` if it isn't an image ImageIO can read. `~/` is expanded.
pub fn image_size(path: &str) -> Option<(u32, u32)> {
    read_image_size(path).ok()
}

use crate::style::Fit;
use crate::sys::metal::Texture;
use part::View;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};

/// The renderer's handle for an uploaded texture (`Gpu::upload_image`).
pub(crate) use crate::scene::ImageId;

/// Decoded pixels: BGRA8, premultiplied alpha, sRGB, rows top to bottom, `width * 4` bytes a row.
pub(crate) struct Decoded {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    /// The pixels already in a texture, made on the decode thread; `pixels` is then empty.
    pub texture: Option<Texture>,
}

/// What the cache hands the renderer's upload closure: bytes to put in a new texture, or a
/// texture a decode thread already filled (`Gpu::add_image`).
pub(crate) enum Upload<'a> {
    Bytes(&'a [u8]),
    Texture(Texture),
}

impl std::fmt::Debug for Decoded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Decoded({}×{})", self.width, self.height)
    }
}

/// Something an image node shows. Borrowed for one request, so a cache hit copies nothing.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Source<'a> {
    /// An image file. `~/` is expanded.
    Path(&'a str),
    /// Encoded image bytes that live for the whole program, like `include_bytes!`. Identity is
    /// the slice's address and length.
    Bytes(&'static [u8]),
    /// Pixels the app made.
    Pixels(&'a Pixels),
}

/// What to draw for an image this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lookup {
    /// Draw this texture scaled into the node's rect. It can be another size of the same
    /// source while the requested size decodes; `width`/`height` are the texture's pixels.
    Ready {
        id: ImageId,
        width: u32,
        height: u32,
    },
    /// Nothing decoded yet. Draw nothing; the image lands in a later frame.
    Loading,
    /// The source can't be decoded (missing file, bad data). Draw nothing. Logged once.
    Failed,
}

/// Pixels you made yourself, premultiplied BGRA8 in sRGB, shown by an image node.
/// Cloning is cheap and shares the texture, which is freed after the last clone drops.
#[derive(Clone)]
pub struct Pixels(Arc<PixelsData>, View);

struct PixelsData {
    id: NonZeroU64,
    scale: f32,
    /// Display-P3 rather than sRGB.
    p3: bool,
    /// The texture `new` made on the caller's thread, which every frame that draws the pixels
    /// samples. No CPU copy stays behind. `update` writes into it.
    texture: Filled,
    /// One `update` at a time.
    writing: std::sync::Mutex<()>,
    /// The cache that drew these pixels, told when they drop so it lets the texture go, and when
    /// they change so the window shows it.
    owner: OnceLock<Weak<cache::Inbox>>,
}

/// The texture `Pixels::new` made and `Pixels::update` writes into.
struct Filled(Texture);

// SAFETY: `Filled` hands out clones (a retain, which Metal allows from any thread) and reads its
// size and contents. The only writes after `Pixels::new` fills the texture are `Pixels::update`'s,
// which hold `PixelsData::writing` and wait out the frames being drawn first.
unsafe impl Sync for Filled {}

/// Bumped by every `Pixels::update`, so a window whose scene hasn't changed still draws what did.
static EPOCH: AtomicU64 = AtomicU64::new(0);

/// How many times any `Pixels` has been updated: what a window's last frame showed is stale if it moved.
pub(crate) fn epoch() -> u64 {
    EPOCH.load(Ordering::Acquire)
}

static NEXT_PIXELS: AtomicU64 = AtomicU64::new(1);

/// Panics unless a texture can have this size, naming the function the app called.
macro_rules! check_shape {
    ($who:ident, $width:ident, $height:ident, $scale:ident) => {
        assert!(
            $width > 0 && $height > 0,
            "{}({}, {}, ..): an image needs at least one pixel", $who, $width, $height
        );
        assert!(
            $scale > 0.0,
            "{}: scale is pixels per point and must be positive, e.g. 2.0, got {}", $who, $scale
        );
        assert!(
            $width <= MAX_PX && $height <= MAX_PX,
            "{}({}, {}, ..): a GPU texture is at most {MAX_PX} pixels a side; scale the image down to fit first", $who, $width, $height
        );
    };
}

impl Pixels {
    /// `data` is `width * height * 4` bytes of premultiplied BGRA in sRGB, rows top to bottom.
    /// `scale` is pixels per point (2.0 for Retina), which sets the size the image lays out at.
    /// Copies `data` to the GPU on the calling thread and frees it, so make big ones off the main thread.
    pub fn new(width: u32, height: u32, scale: f32, data: Vec<u8>) -> Pixels {
        Pixels::make("Pixels::new", width, height, scale, data, false)
    }

    /// `new` for pixels in Display-P3, the wide gamut of most Apple displays: shown as the colours
    /// they are, converted to sRGB in the shader (what's outside sRGB clips) where the window's layer is
    /// tagged sRGB, which is Coffee's default, as they are in a window of `coffee::unmanaged_color()`, and
    /// as extended sRGB, outside-sRGB colours kept, in a `Window::wide_gamut()` window.
    pub fn p3(width: u32, height: u32, scale: f32, data: Vec<u8>) -> Pixels {
        Pixels::make("Pixels::p3", width, height, scale, data, true)
    }

    /// The SF Symbol `name` at `point_size` and `weight` (100..900, snapped to the nine symbol weights) as black pixels at 2x, AppKit's padding included: a one-colour
    /// picture for `Menu::icon_pixels(..).template()`, which the menu tints. `None` if no symbol has that name. Like `new`, it makes a texture on the calling thread.
    pub fn symbol(name: &str, point_size: f32, weight: f32) -> Option<Pixels> {
        let image = symbol::rasterize_symbol(name, point_size, weight, crate::style::Color::BLACK, 2.0)?.image;
        Some(Pixels::new(image.width, image.height, 2.0, image.pixels))
    }

    fn make(who: &str, width: u32, height: u32, scale: f32, data: Vec<u8>, p3: bool) -> Pixels {
        let need = width as usize * height as usize * 4;
        assert!(
            data.len() == need,
            "{who}({width}, {height}, ..) needs width * height * 4 = {need} bytes of BGRA, got {}",
            data.len()
        );
        check_shape!(who, width, height, scale);
        let texture = Filled(crate::gpu::image_texture(crate::gpu::system_device(), width, height, &data));
        drop(data);
        Pixels::over(scale, texture, p3)
    }

    #[inline(always)]
    fn over(scale: f32, texture: Filled, p3: bool) -> Pixels {
        let id = NonZeroU64::new(NEXT_PIXELS.fetch_add(1, Ordering::Relaxed)).expect("exhausted Pixels ids");
        Pixels(Arc::new(PixelsData {
            id,
            scale,
            p3,
            texture,
            writing: std::sync::Mutex::new(()),
            owner: OnceLock::new(),
        }), Default::default())
    }

    /// Replaces the `w`×`h` pixels at (`x`, `y`) with `bgra`, `w * h * 4` bytes of premultiplied BGRA in
    /// the pixels' own colour space, rows `w` apart. The windows showing them draw the change. It
    /// waits for the frames the GPU is still drawing, so no frame shows it half done; call it from the
    /// main thread (a frame drawn during an update from another may). Cheaper than `new`, which
    /// makes a texture: a tile's changed part is a few hundred KB.
    pub fn update(&self, x: u32, y: u32, w: u32, h: u32, bgra: &[u8]) {
        assert!(self.1.part().is_none(), "Pixels::update: this is a part (Pixels::part); update the pixels it was taken from");
        let (pw, ph) = self.texture_size();
        assert!(
            x.checked_add(w).is_some_and(|r| r <= pw) && y.checked_add(h).is_some_and(|b| b <= ph),
            "Pixels::update({x}, {y}, {w}, {h}, ..) reaches outside the {pw}x{ph} pixels; the rect is in pixels from the top-left"
        );
        assert!(
            bgra.len() == w as usize * h as usize * 4,
            "Pixels::update({x}, {y}, {w}, {h}, ..) needs w * h * 4 = {} bytes of BGRA, got {}",
            w as usize * h as usize * 4,
            bgra.len()
        );
        assert!(
            !self.is_astc(),
            "Pixels::update: these are ASTC blocks (Pixels::astc4x4), which can't be changed in place; make new ones"
        );
        if w == 0 || h == 0 {
            return;
        }
        let _one_at_a_time = self.0.writing.lock().unwrap_or_else(|e| e.into_inner());
        crate::gpu::wait_for_frames();
        self.0.texture.0.replace_region(x as usize, y as usize, w as usize, h as usize, bgra, w as usize * 4);
        EPOCH.fetch_add(1, Ordering::AcqRel);
        if let Some(inbox) = self.0.owner.get().and_then(Weak::upgrade) {
            inbox.updated();
        }
    }

    /// Whether these are Display-P3 pixels (`Pixels::p3`), not sRGB.
    pub fn is_p3(&self) -> bool {
        self.0.p3
    }

    /// Width in pixels.
    #[inline]
    pub fn width(&self) -> u32 {
        self.size().0
    }

    /// Height in pixels.
    #[inline]
    pub fn height(&self) -> u32 {
        self.size().1
    }

    /// The size of the texture, which a part shares with the whole.
    #[inline]
    fn texture_size(&self) -> (u32, u32) {
        let texture = &self.0.texture.0;
        (texture.width() as u32, texture.height() as u32)
    }

    /// Pixels per point.
    pub fn scale(&self) -> f32 {
        self.0.scale
    }

    fn is_astc(&self) -> bool {
        cfg!(feature = "gpu-textures") && self.0.texture.0.format() == crate::sys::metal::ASTC_4X4_LDR
    }

    /// A copy of the BGRA bytes, read back from the GPU texture that holds them.
    pub fn data(&self) -> Vec<u8> {
        assert!(self.1.part().is_none(), "Pixels::data: this is a part (Pixels::part); copy the pixels it was taken from");
        assert!(
            !self.is_astc(),
            "Pixels::data: these are ASTC blocks (Pixels::astc4x4), which hold no BGRA to copy; keep the bytes they were encoded from"
        );
        self.0.texture.0.read_all()
    }

    /// Names this `Pixels::new`: its clones and parts share it, and no other image ever has it.
    pub fn id(&self) -> u64 {
        self.0.id.get()
    }

    /// Another reference to the texture holding the pixels, for the renderer to draw.
    fn texture(&self) -> Texture {
        self.0.texture.0.clone()
    }
}

#[cfg(feature = "gpu-textures")]
impl Pixels {
    /// `new` for an image already compressed to ASTC 4x4 LDR: `blocks` is `ceil(width / 4) * ceil(height / 4)`
    /// blocks of 16 bytes, rows top to bottom, encoded from premultiplied sRGB. A third of the memory of `new`'s,
    /// and nothing to decode, but neither `update` nor `data` works on it. Only where `supports_astc` is true.
    pub fn astc4x4(width: u32, height: u32, scale: f32, blocks: &[u8]) -> Pixels {
        let need = width.div_ceil(4) as usize * height.div_ceil(4) as usize * 16;
        assert!(
            blocks.len() == need,
            "Pixels::astc4x4({width}, {height}, ..) needs ceil(width / 4) * ceil(height / 4) * 16 = {need} bytes of blocks, got {}",
            blocks.len()
        );
        let who = "Pixels::astc4x4";
        check_shape!(who, width, height, scale);
        let texture = Filled(crate::gpu::astc_texture(crate::gpu::system_device(), width, height, blocks));
        Pixels::over(scale, texture, false)
    }

    /// Whether the GPU samples ASTC, which `astc4x4` needs: true on Apple silicon, iPhone and iPad.
    pub fn supports_astc() -> bool {
        crate::gpu::system_device().supports_astc()
    }

    /// The memory the texture takes, Metal's padding included: what a cache of `Pixels` adds up. A part's is
    /// the whole texture's.
    pub fn bytes(&self) -> usize {
        self.0.texture.0.allocated_size()
    }
}

/// Two `Pixels` are equal when they're clones of one `Pixels::new`, whatever their bytes, or the same part of one.
impl PartialEq for Pixels {
    fn eq(&self, other: &Pixels) -> bool {
        Arc::ptr_eq(&self.0, &other.0) && self.1 == other.1
    }
}

impl Eq for Pixels {}

impl std::fmt::Debug for Pixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Pixels#{}({}×{} @{}x)",
            self.id(), self.width(), self.height(), self.0.scale
        )
    }
}

impl Drop for PixelsData {
    fn drop(&mut self) {
        if let Some(inbox) = self.owner.get().and_then(Weak::upgrade) {
            inbox.retire(self.id.get());
        }
    }
}

/// Largest long edge Coffee decodes to: Metal's texture size limit on Apple GPUs.
pub(crate) const MAX_PX: u32 = 16384;

/// Rounds a long edge in pixels up to its size bucket: four steps per octave
/// (256, 320, 384, 448, 512, 640, ...), at least 16, at most `MAX_PX`.
///
/// Why quarter octaves: a decode is never upscaled when drawn and is at most 25% too big on
/// each side (about 20% more pixels on average), while a continuous zoom crosses only four
/// buckets per doubling, so it can't thrash the decoder. Powers of two waste up to 4x the
/// pixels on thumbnails; fixed 64 px steps re-decode every 3% of zoom on large images.
pub(crate) fn bucket(px: u32) -> u32 {
    let p = px.clamp(16, MAX_PX);
    let octave = 1u32 << (31 - (p - 1).leading_zeros());
    let step = octave / 4;
    (p + step - 1) & !(step - 1)
}

/// The long edge a PDF is drawn at for a box that wants `px` device pixels of it: exactly that up
/// to 256, so an icon is drawn at its size and sharp, then in the quarter-octave buckets, so a zoom
/// doesn't draw a big page again at every step.
pub(crate) fn vector_bucket(px: u32) -> u32 {
    if px <= 256 { px.max(1) } else { bucket(px) }
}

/// Whether `src` is a PDF, which `request` draws at any size instead of stopping at its own.
pub(crate) fn is_vector(src: &Source) -> bool {
    match *src {
        Source::Path(p) => decode::is_pdf_path(p),
        Source::Bytes(b) => decode::is_pdf_bytes(b),
        Source::Pixels(_) => false,
    }
}

/// `target_px` for a PDF, whose size in points is only the shape: it draws as big as it's shown.
pub(crate) fn vector_target_px(w: f32, h: f32, scale: f32, fit: Fit, shape: Option<(u32, u32)>) -> u32 {
    let (bw, bh) = (w.max(0.0) * scale, h.max(0.0) * scale);
    let Some((iw, ih)) = shape.filter(|&(iw, ih)| iw > 0 && ih > 0) else {
        return (bw.max(bh) - 1e-3).ceil().max(0.0) as u32;
    };
    let (sx, sy) = (bw / iw as f32, bh / ih as f32);
    let s = match fit {
        Fit::Fill | Fit::Stretch => sx.max(sy),
        Fit::Contain => sx.min(sy),
    };
    ((iw.max(ih) as f32 * s - 1e-3).ceil() as u32).max(1)
}

/// The long edge, in device pixels, to decode an image at so it's sharp drawn into a `w × h`
/// point box at `scale`, given how it fits and its pixel size if known (else the box's).
pub(crate) fn target_px(
    w: f32,
    h: f32,
    scale: f32,
    fit: Fit,
    intrinsic: Option<(u32, u32)>,
) -> u32 {
    let (bw, bh) = (w.max(0.0) * scale, h.max(0.0) * scale);
    let Some((iw, ih)) = intrinsic.filter(|&(iw, ih)| iw > 0 && ih > 0) else {
        return (bw.max(bh) - 1e-3).ceil().max(0.0) as u32;
    };
    let (sx, sy) = (bw / iw as f32, bh / ih as f32);
    let s = match fit {
        Fit::Fill | Fit::Stretch => sx.max(sy),
        Fit::Contain => sx.min(sy),
    };
    let long = iw.max(ih);
    ((long as f32 * s - 1e-3).ceil() as u32).min(long)
}
