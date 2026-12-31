//! ImageIO plus the CoreFoundation and CoreGraphics calls image decoding needs: open an image
//! file or buffer, read its header, decode a thumbnail at a pixel size with EXIF orientation
//! applied, and draw it into BGRA8 premultiplied sRGB memory. Every CF object lives in a
//! `CfRef` and is released when it drops.

use super::{CFRelease, CGFloat, CGRect};
use std::ffi::c_void;
use std::ptr::{null, NonNull};
use std::sync::OnceLock;

type CFTypeRef = *const c_void;
type CFIndex = isize;

const NUMBER_SINT64: CFIndex = 4;

/// kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little: B, G, R, A in memory.
pub(super) const BGRA_PREMULTIPLIED: u32 = 2 | (2 << 12);
const BLEND_COPY: i32 = 17;
pub(super) const BLEND_SOURCE_IN: i32 = 18;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    static kCFBooleanTrue: CFTypeRef;
    static kCFBooleanFalse: CFTypeRef;

    fn CFDictionaryCreate(
        alloc: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        n: CFIndex,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFTypeRef;
    fn CFDictionaryGetValue(d: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
    fn CFNumberCreate(alloc: CFTypeRef, kind: CFIndex, value: *const c_void) -> CFTypeRef;
    fn CFNumberGetValue(n: CFTypeRef, kind: CFIndex, out: *mut c_void) -> u8;
    fn CFURLCreateFromFileSystemRepresentation(alloc: CFTypeRef, path: *const u8, len: CFIndex, is_dir: u8) -> CFTypeRef;
    fn CFDataCreate(alloc: CFTypeRef, bytes: *const u8, len: CFIndex) -> CFTypeRef;
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFNumberGetTypeID() -> usize;
}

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
    fn CGContextDrawImage(ctx: CFTypeRef, rect: CGRect, image: CFTypeRef);
    fn CGContextSetBlendMode(ctx: CFTypeRef, mode: i32);
    pub(super) fn CGContextScaleCTM(ctx: CFTypeRef, sx: CGFloat, sy: CGFloat);
    fn CGContextSetFillColorWithColor(ctx: CFTypeRef, color: CFTypeRef);
    fn CGContextFillRect(ctx: CFTypeRef, rect: CGRect);
    fn CGColorCreateSRGB(r: CGFloat, g: CGFloat, b: CGFloat, a: CGFloat) -> CFTypeRef;
    fn CGImageGetWidth(image: CFTypeRef) -> usize;
    fn CGImageGetHeight(image: CFTypeRef) -> usize;
    fn CGDataProviderCreateWithCFData(data: CFTypeRef) -> CFTypeRef;
    fn CGPDFDocumentCreateWithURL(url: CFTypeRef) -> CFTypeRef;
    fn CGPDFDocumentCreateWithProvider(provider: CFTypeRef) -> CFTypeRef;
    fn CGPDFDocumentGetNumberOfPages(doc: CFTypeRef) -> usize;
    fn CGPDFDocumentGetPage(doc: CFTypeRef, page_number: usize) -> CFTypeRef;
    fn CGPDFPageGetBoxRect(page: CFTypeRef, which: i32) -> CGRect;
    fn CGPDFPageGetRotationAngle(page: CFTypeRef) -> i32;
    fn CGPDFPageGetDrawingTransform(page: CFTypeRef, which: i32, rect: CGRect, rotate: i32, preserve_aspect: bool) -> CGAffineTransform;
    fn CGContextConcatCTM(ctx: CFTypeRef, t: CGAffineTransform);
    fn CGContextDrawPDFPage(ctx: CFTypeRef, page: CFTypeRef);
}

/// kCGPDFCropBox: the part of a page that is shown.
const PDF_CROP_BOX: i32 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGAffineTransform {
    a: CGFloat,
    b: CGFloat,
    c: CGFloat,
    d: CGFloat,
    tx: CGFloat,
    ty: CGFloat,
}

#[cfg_attr(not(coffee_dev), link(name = "ImageIO", kind = "framework"))]
unsafe extern "C" {
    static kCGImageSourceShouldCache: CFTypeRef;
    static kCGImageSourceThumbnailMaxPixelSize: CFTypeRef;
    static kCGImageSourceCreateThumbnailFromImageAlways: CFTypeRef;
    static kCGImageSourceCreateThumbnailWithTransform: CFTypeRef;
    static kCGImagePropertyPixelWidth: CFTypeRef;
    static kCGImagePropertyPixelHeight: CFTypeRef;
    static kCGImagePropertyOrientation: CFTypeRef;

    fn CGImageSourceCreateWithURL(url: CFTypeRef, options: CFTypeRef) -> CFTypeRef;
    fn CGImageSourceCreateWithData(data: CFTypeRef, options: CFTypeRef) -> CFTypeRef;
    fn CGImageSourceGetStatus(src: CFTypeRef) -> i32;
    fn CGImageSourceCopyPropertiesAtIndex(src: CFTypeRef, index: usize, options: CFTypeRef) -> CFTypeRef;
    fn CGImageSourceCreateThumbnailAtIndex(src: CFTypeRef, index: usize, options: CFTypeRef) -> CFTypeRef;
}

/// An owned CF object (from a Create or Copy call), released on drop.
pub(super) struct CfRef(NonNull<c_void>);

impl CfRef {
    /// Takes the +1 reference a Create/Copy call returned. `None` if it returned null.
    fn own(p: CFTypeRef) -> Option<CfRef> {
        NonNull::new(p as *mut c_void).map(CfRef)
    }

    pub(super) fn ptr(&self) -> CFTypeRef {
        self.0.as_ptr()
    }
}

impl Drop for CfRef {
    fn drop(&mut self) {
        unsafe { CFRelease(self.ptr()) }
    }
}

fn number(v: i64) -> CfRef {
    let n = unsafe { CFNumberCreate(null(), NUMBER_SINT64, &v as *const i64 as *const c_void) };
    CfRef::own(n).expect("CFNumberCreate returned null (out of memory)")
}

#[inline(never)]
fn url(path: &str) -> Option<CfRef> {
    if path.as_bytes().contains(&0) {
        return None;
    }
    // SAFETY: CFURL takes a counted byte span, not a C string. It copies the path
    // before returning, so neither a terminator nor a temporary CFString is needed.
    CfRef::own(unsafe { CFURLCreateFromFileSystemRepresentation(null(), path.as_ptr(), path.len() as CFIndex, 0) })
}

fn data(bytes: &[u8]) -> CfRef {
    let d = unsafe { CFDataCreate(null(), bytes.as_ptr(), bytes.len() as CFIndex) };
    CfRef::own(d).expect("CFDataCreate returned null (out of memory)")
}

/// A CFDictionary of CF keys and values; both are retained by the dictionary.
fn dict(pairs: &[(CFTypeRef, CFTypeRef)]) -> CfRef {
    let mut keys = [null(); 4];
    let mut values = [null(); 4];
    assert!(pairs.len() <= keys.len(), "dict() holds at most 4 pairs");
    for (i, (k, v)) in pairs.iter().enumerate() {
        keys[i] = *k;
        values[i] = *v;
    }
    let d = unsafe {
        CFDictionaryCreate(
            null(),
            keys.as_ptr(),
            values.as_ptr(),
            pairs.len() as CFIndex,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        )
    };
    CfRef::own(d).expect("CFDictionaryCreate returned null (out of memory)")
}

/// Reads an integer CFNumber out of `d[key]`.
#[inline(never)]
fn dict_u32(d: &CfRef, key: CFTypeRef) -> Option<u32> {
    unsafe {
        let n = CFDictionaryGetValue(d.ptr(), key);
        if n.is_null() || CFGetTypeID(n) != CFNumberGetTypeID() {
            return None;
        }
        let mut v: i64 = 0;
        CFNumberGetValue(n, NUMBER_SINT64, &mut v as *mut i64 as *mut c_void);
        u32::try_from(v).ok()
    }
}

/// The sRGB color space, created once.
pub(super) fn srgb() -> CFTypeRef {
    static SRGB: OnceLock<usize> = OnceLock::new();
    *SRGB.get_or_init(|| {
        let cs = unsafe { CGColorSpaceCreateWithName(kCGColorSpaceSRGB) };
        assert!(!cs.is_null(), "CGColorSpaceCreateWithName(kCGColorSpaceSRGB) returned null");
        cs as usize
    }) as CFTypeRef
}

/// A CGBitmapContext drawing into `pixels`: `width × height` BGRA8 premultiplied sRGB, no row
/// padding. The caller keeps `pixels` alive and unmoved until the context drops.
pub(super) fn bitmap_context(pixels: &mut [u8], width: usize, height: usize) -> Option<CfRef> {
    assert!(pixels.len() >= width * height * 4, "bitmap_context: buffer too small for {width}×{height}");
    let ctx = unsafe {
        CGBitmapContextCreate(pixels.as_mut_ptr() as *mut c_void, width, height, 8, width * 4, srgb(), BGRA_PREMULTIPLIED)
    };
    CfRef::own(ctx)
}

/// Fills `rect` (in the context's current user space) with an sRGB color using `blend`.
pub(super) fn fill(ctx: &CfRef, rect: CGRect, rgba: [f64; 4], blend: i32) {
    unsafe {
        let color = CfRef::own(CGColorCreateSRGB(rgba[0], rgba[1], rgba[2], rgba[3])).expect("CGColorCreateSRGB returned null");
        CGContextSetBlendMode(ctx.ptr(), blend);
        CGContextSetFillColorWithColor(ctx.ptr(), color.ptr());
        CGContextFillRect(ctx.ptr(), rect);
    }
}

/// ImageIO never needs to cache a full-size decode. All threads can share this
/// immutable dictionary and its process-lifetime keys and values.
fn read_options() -> CFTypeRef {
    static OPTIONS: OnceLock<usize> = OnceLock::new();
    *OPTIONS.get_or_init(|| {
        let options = dict(&[unsafe { (kCGImageSourceShouldCache, kCFBooleanFalse) }]);
        std::mem::ManuallyDrop::new(options).ptr() as usize
    }) as CFTypeRef
}

/// One process-lifetime immutable dictionary per `image::bucket` size plus full
/// size. A source's exact intrinsic edge can fall between buckets: never round it
/// or grow a permanent cache keyed by arbitrary image dimensions.
fn thumbnail_slot(px: u32) -> Option<&'static OnceLock<usize>> {
    const BUCKETS: usize = 1 + (crate::image::MAX_PX.ilog2() as usize - 4) * 4;
    static SLOTS: [OnceLock<usize>; BUCKETS + 1] = [const { OnceLock::new() }; BUCKETS + 1];
    if px == 0 {
        return Some(&SLOTS[BUCKETS]);
    }
    if !(16..=crate::image::MAX_PX).contains(&px) {
        return None;
    }
    let octave = px.ilog2();
    if px & ((1 << (octave - 2)) - 1) != 0 {
        return None;
    }
    let index = (octave - 4) * 4 + ((px >> (octave - 2)) & 3);
    SLOTS.get(index as usize)
}

fn thumbnail_options(max_px: u32) -> CfRef {
    let (yes, always, transform) = unsafe {
        (kCFBooleanTrue, kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform)
    };
    if max_px == 0 {
        dict(&[(always, yes), (transform, yes)])
    } else {
        let max = number(max_px as i64);
        dict(&[(always, yes), (transform, yes), (unsafe { kCGImageSourceThumbnailMaxPixelSize }, max.ptr())])
    }
}

/// An open image file or buffer (CGImageSource).
pub struct ImageSource(CfRef);

impl ImageSource {
    /// Opens the file at `path`. `None` if ImageIO can't create a source for it.
    pub fn open(path: &str) -> Option<ImageSource> {
        let url = url(path)?;
        CfRef::own(unsafe { CGImageSourceCreateWithURL(url.ptr(), read_options()) }).map(ImageSource)
    }

    /// Reads encoded image bytes (PNG, JPEG, HEIC, ...). The bytes are copied.
    pub fn from_bytes(bytes: &[u8]) -> Option<ImageSource> {
        let data = data(bytes);
        CfRef::own(unsafe { CGImageSourceCreateWithData(data.ptr(), read_options()) }).map(ImageSource)
    }

    /// `CGImageSourceGetStatus`: 0 complete, -1 incomplete, -2 reading header, -3 unknown type,
    /// -4 invalid data, -5 unexpected end of file.
    pub fn status(&self) -> i32 {
        unsafe { CGImageSourceGetStatus(self.0.ptr()) }
    }

    /// Pixel width, height, and EXIF orientation (1..=8, 1 if absent) of the first image, read
    /// from the header without decoding. `None` if there's no readable image.
    pub fn properties(&self) -> Option<(u32, u32, u32)> {
        let props = CfRef::own(unsafe { CGImageSourceCopyPropertiesAtIndex(self.0.ptr(), 0, null()) })?;
        let w = dict_u32(&props, unsafe { kCGImagePropertyPixelWidth })?;
        let h = dict_u32(&props, unsafe { kCGImagePropertyPixelHeight })?;
        let o = dict_u32(&props, unsafe { kCGImagePropertyOrientation }).unwrap_or(1);
        Some((w, h, o))
    }

    /// Decodes the first image scaled so its long edge is at most `max_px` (0 = full size, never
    /// upscaled), rotated and flipped upright per its EXIF orientation.
    pub fn thumbnail(&self, max_px: u32) -> Option<CgImage> {
        let owned;
        let opts = match thumbnail_slot(max_px) {
            Some(slot) => *slot.get_or_init(|| std::mem::ManuallyDrop::new(thumbnail_options(max_px)).ptr() as usize) as CFTypeRef,
            None => {
                owned = thumbnail_options(max_px);
                owned.ptr()
            }
        };
        let image = CfRef::own(unsafe { CGImageSourceCreateThumbnailAtIndex(self.0.ptr(), 0, opts) })?;
        let (width, height) = unsafe { (CGImageGetWidth(image.ptr()) as u32, CGImageGetHeight(image.ptr()) as u32) };
        Some(CgImage { image, width, height })
    }
}

/// Always present CoreGraphics with cleared storage. PDF pages can leave holes,
/// and a failed/partial image draw must never expose a previous thumbnail.
#[inline(never)]
fn cleared(mut pixels: Vec<u8>, len: usize) -> Vec<u8> {
    if pixels.capacity() < len {
        return vec![0; len];
    }
    pixels.clear();
    pixels.resize(len, 0);
    pixels
}

/// A decoded CGImage.
pub struct CgImage {
    image: CfRef,
    width: u32,
    height: u32,
}

impl CgImage {
    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// The image at its own size as BGRA8 premultiplied sRGB, rows top to bottom, converting
    /// from whatever it is (wide gamut, CMYK, gray, 16-bit). `None` if the context can't be made.
    pub fn to_bgra(&self, pixels: Vec<u8>) -> Option<Vec<u8>> {
        let (w, h) = (self.width() as usize, self.height() as usize);
        if w == 0 || h == 0 {
            return None;
        }
        let mut pixels = cleared(pixels, w * h * 4);
        {
            let ctx = bitmap_context(&mut pixels, w, h)?;
            unsafe {
                CGContextSetBlendMode(ctx.ptr(), BLEND_COPY);
                CGContextDrawImage(ctx.ptr(), CGRect::new(0.0, 0.0, w as f64, h as f64), self.image.ptr());
            }
        }
        Some(pixels)
    }
}

/// The first page of a PDF, drawn by CoreGraphics at any size, so vector art stays sharp.
pub struct PdfPage {
    page: CFTypeRef,
    _doc: CfRef,
}

impl PdfPage {
    /// Opens the PDF file at `path`. `None` if it isn't one, or has no pages.
    pub fn open(path: &str) -> Option<PdfPage> {
        let url = url(path)?;
        PdfPage::of(CfRef::own(unsafe { CGPDFDocumentCreateWithURL(url.ptr()) })?)
    }

    /// Reads a PDF held in memory (copied). `None` if it isn't one, or has no pages.
    pub fn from_bytes(bytes: &[u8]) -> Option<PdfPage> {
        let data = data(bytes);
        let provider = CfRef::own(unsafe { CGDataProviderCreateWithCFData(data.ptr()) })?;
        PdfPage::of(CfRef::own(unsafe { CGPDFDocumentCreateWithProvider(provider.ptr()) })?)
    }

    fn of(doc: CfRef) -> Option<PdfPage> {
        // SAFETY: a live document; page numbers start at 1 and the page isn't retained for us.
        let page = unsafe { (CGPDFDocumentGetNumberOfPages(doc.ptr()) > 0).then(|| CGPDFDocumentGetPage(doc.ptr(), 1)) }?;
        (!page.is_null()).then_some(PdfPage { page, _doc: doc })
    }

    /// The size of the page's crop box in points, as it's shown (a quarter turn swaps the sides).
    pub fn size(&self) -> Option<(f64, f64)> {
        let (r, turn) = unsafe { (CGPDFPageGetBoxRect(self.page, PDF_CROP_BOX), CGPDFPageGetRotationAngle(self.page)) };
        let (w, h) = if turn.rem_euclid(180) == 90 { (r.size.height, r.size.width) } else { (r.size.width, r.size.height) };
        (w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite()).then_some((w, h))
    }

    /// The page drawn to fill `w × h` pixels, as BGRA8 premultiplied sRGB, rows top to bottom.
    /// `(pw, ph)` is the exact oriented `size()` read for this page's header.
    pub fn render(&self, w: usize, h: usize, (pw, ph): (f64, f64), pixels: Vec<u8>) -> Option<Vec<u8>> {
        if w == 0 || h == 0 {
            return None;
        }
        let mut pixels = cleared(pixels, w * h * 4);
        {
            let ctx = bitmap_context(&mut pixels, w, h)?;
            // SAFETY: a live context and page. The page's own transform puts its crop box, rotated
            // upright, at 0,0 and its own size; CoreGraphics only shrinks to a larger rect, never
            // grows to it, so the scale to the bitmap goes round that.
            unsafe {
                CGContextScaleCTM(ctx.ptr(), w as f64 / pw, h as f64 / ph);
                let upright = CGPDFPageGetDrawingTransform(self.page, PDF_CROP_BOX, CGRect::new(0.0, 0.0, pw, ph), 0, false);
                CGContextConcatCTM(ctx.ptr(), upright);
                CGContextDrawPDFPage(ctx.ptr(), self.page);
            }
        }
        Some(pixels)
    }
}
