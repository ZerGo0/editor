//! PNG files for screenshots and golden images, through ImageIO and CoreGraphics: BGRA pixels to PNG bytes and back.

use super::imageio::{bitmap_context, srgb, BGRA_PREMULTIPLIED};
use super::objc::autoreleasepool;
use super::{nsstring, CFRelease, CGRect};
use std::ffi::c_void;

type CFTypeRef = *const c_void;

#[cfg_attr(not(coffee_dev), link(name = "CoreGraphics", kind = "framework"))]
unsafe extern "C" {
    fn CGDataProviderCreateWithData(
        info: *mut c_void,
        data: *const c_void,
        size: usize,
        release: Option<extern "C" fn(*mut c_void, *const c_void, usize)>,
    ) -> CFTypeRef;
    fn CGImageCreate(
        width: usize,
        height: usize,
        bits_per_component: usize,
        bits_per_pixel: usize,
        bytes_per_row: usize,
        space: CFTypeRef,
        bitmap_info: u32,
        provider: CFTypeRef,
        decode: *const f64,
        should_interpolate: bool,
        intent: i32,
    ) -> CFTypeRef;
    fn CGImageGetWidth(image: CFTypeRef) -> usize;
    fn CGImageGetHeight(image: CFTypeRef) -> usize;
    fn CGContextDrawImage(ctx: CFTypeRef, rect: CGRect, image: CFTypeRef);
}

#[cfg_attr(not(coffee_dev), link(name = "ImageIO", kind = "framework"))]
unsafe extern "C" {
    fn CGImageDestinationCreateWithData(data: CFTypeRef, kind: CFTypeRef, count: usize, options: CFTypeRef) -> CFTypeRef;
    fn CGImageDestinationAddImage(dest: CFTypeRef, image: CFTypeRef, properties: CFTypeRef);
    fn CGImageDestinationFinalize(dest: CFTypeRef) -> bool;
    fn CGImageSourceCreateWithData(data: CFTypeRef, options: CFTypeRef) -> CFTypeRef;
    fn CGImageSourceCreateImageAtIndex(source: CFTypeRef, index: usize, options: CFTypeRef) -> CFTypeRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataCreate(alloc: CFTypeRef, bytes: *const u8, len: isize) -> CFTypeRef;
    fn CFDataCreateMutable(alloc: CFTypeRef, capacity: isize) -> CFTypeRef;
    fn CFDataGetBytePtr(data: CFTypeRef) -> *const u8;
    fn CFDataGetLength(data: CFTypeRef) -> isize;
}

/// Encodes `width`×`height` premultiplied BGRA8 sRGB pixels (tightly packed rows) as a PNG.
pub fn encode_png(width: usize, height: usize, bgra: &[u8]) -> Vec<u8> {
    assert!(width > 0 && height > 0, "encode_png: empty image {width}x{height}");
    assert_eq!(bgra.len(), width * height * 4, "encode_png: {} bytes for {width}x{height}", bgra.len());
    autoreleasepool(|| unsafe {
        let provider = CGDataProviderCreateWithData(std::ptr::null_mut(), bgra.as_ptr().cast(), bgra.len(), None);
        let image = CGImageCreate(width, height, 8, 32, width * 4, srgb(), BGRA_PREMULTIPLIED, provider, std::ptr::null(), false, 0);
        assert!(!image.is_null(), "CGImageCreate failed for {width}x{height}");
        let data = CFDataCreateMutable(std::ptr::null(), 0);
        let dest = CGImageDestinationCreateWithData(data, nsstring("public.png").cast_const(), 1, std::ptr::null());
        assert!(!dest.is_null(), "CGImageDestinationCreateWithData(public.png) returned NULL");
        CGImageDestinationAddImage(dest, image, std::ptr::null());
        let ok = CGImageDestinationFinalize(dest);
        assert!(ok, "CGImageDestinationFinalize failed writing a {width}x{height} PNG");
        let png = std::slice::from_raw_parts(CFDataGetBytePtr(data), CFDataGetLength(data) as usize).to_vec();
        CFRelease(dest);
        CFRelease(data);
        CFRelease(image);
        CFRelease(provider);
        png
    })
}

/// Decodes any image ImageIO reads into premultiplied BGRA8 sRGB pixels: (width, height, pixels).
pub fn decode_image(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    unsafe {
        let data = CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize);
        let source = CGImageSourceCreateWithData(data, std::ptr::null());
        CFRelease(data);
        if source.is_null() {
            return None;
        }
        let image = CGImageSourceCreateImageAtIndex(source, 0, std::ptr::null());
        CFRelease(source);
        if image.is_null() {
            return None;
        }
        let (w, h) = (CGImageGetWidth(image), CGImageGetHeight(image));
        let mut pixels = vec![0u8; w * h * 4];
        let ctx = bitmap_context(&mut pixels, w, h).unwrap_or_else(|| panic!("CGBitmapContextCreate failed for {w}x{h}"));
        CGContextDrawImage(ctx.ptr(), CGRect::new(0.0, 0.0, w as f64, h as f64), image);
        drop(ctx);
        CFRelease(image);
        Some((w, h, pixels))
    }
}
