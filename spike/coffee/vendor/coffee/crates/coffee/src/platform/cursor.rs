//! The mouse cursor: AppKit's own, and the ones an app draws from its pixels. iOS shows no
//! pointer, so there every cursor request is accepted and dropped.

#[cfg(target_os = "ios")]
use crate::geom::Point;
#[cfg(target_os = "ios")]
use crate::image::Pixels;
#[cfg(target_os = "ios")]
use crate::style::Cursor;

#[cfg(target_os = "ios")]
pub fn cursor_image(_pixels: &Pixels, _hotspot: Point) -> u32 {
    0
}

#[cfg(target_os = "ios")]
pub fn set_cursor(_cursor: Cursor) {}

#[cfg(target_os = "ios")]
pub fn current() -> String {
    "none (iOS has no pointer)".to_string()
}

#[cfg(target_os = "macos")]
mod appkit {
    use crate::sys::objc::{Id, NIL};
    use crate::geom::Point;
    use crate::image::Pixels;
    use crate::style::Cursor;
    use crate::sys::objc::send;
    use crate::sys::{CGPoint, CGSize};
    use std::cell::RefCell;

    /// An app-made cursor and what it was made from.
    struct Made {
        pixels: Pixels,
        hotspot: Point,
        /// The `NSCursor`, kept for the life of the app.
        cursor: Id,
    }

    thread_local! {
        static MADE: RefCell<Vec<Made>> = const { RefCell::new(Vec::new()) };
    }

    /// Makes a cursor from `pixels` with its hotspot in points from the top-left, or finds the one
    /// already made from them, and returns its number for `Cursor::Image`.
    pub fn cursor_image(pixels: &Pixels, hotspot: Point) -> u32 {
        assert!(
            crate::sys::is_main_thread(),
            "Cursor::image(..) ran off the main thread\n  help: make the cursor in setup or a handler, and keep the Cursor it returns"
        );
        MADE.with(|made| {
            let mut made = made.borrow_mut();
            if let Some(i) = made.iter().position(|m| m.pixels == *pixels && m.hotspot == hotspot) {
                return i as u32;
            }
            let (w, h, scale) = (pixels.width() as usize, pixels.height() as usize, pixels.scale() as f64);
            let png = crate::sys::png::encode_png(w, h, &pixels.data());
            // SAFETY: AppKit class and instance messages on the main thread; `png` outlives the NSData
            // copy of it, and the cursor takes its own reference to the image.
            let cursor = unsafe {
                let data: Id = class!("NSData").send(sel!("dataWithBytes:length:"), (png.as_ptr(), png.len()));
                let image: Id = class!("NSImage").alloc_init();
                let image: Id = send(image, sel!("initWithData:"), (data,));
                assert!(image != NIL, "Cursor::image: AppKit couldn't read the pixels as an image");
                let _: () = send(image, sel!("setSize:"), (CGSize { width: w as f64 / scale, height: h as f64 / scale },));
                let cursor: Id = class!("NSCursor").alloc_init();
                let cursor: Id = send(cursor, sel!("initWithImage:hotSpot:"), (image, CGPoint { x: hotspot.x as f64, y: hotspot.y as f64 }));
                let _: () = send(image, sel!("release"), ());
                cursor
            };
            made.push(Made { pixels: pixels.clone(), hotspot, cursor });
            (made.len() - 1) as u32
        })
    }

    /// A frame-resize cursor from AppKit (macOS 15): `position` is the corner or edge, with arrows both
    /// ways. Falls back to a crosshair where the system lacks it.
    fn frame_resize(position: usize) -> Id {
        // SAFETY: class messages on the main thread; the selector is checked for first.
        unsafe {
            let class = class!("NSCursor");
            let sel = sel!("frameResizeCursorFromPosition:inDirections:");
            let known: bool = class.send(sel!("respondsToSelector:"), (sel,));
            const ALL: usize = 3;
            if known { class.send(sel, (position, ALL)) } else { class.send(sel!("crosshairCursor"), ()) }
        }
    }

    /// The `NSCursor` for `cursor`.
    pub fn ns_cursor(cursor: Cursor) -> Id {
        use Cursor::*;
        const TOP: usize = 1;
        const BOTTOM: usize = 4;
        const RIGHT: usize = 8;
        let named = |getter| -> Id {
            // SAFETY: a class getter with no arguments, on the main thread.
            unsafe { class!("NSCursor").send(getter, ()) }
        };
        match cursor {
            Arrow => named(sel!("arrowCursor")),
            Pointer => named(sel!("pointingHandCursor")),
            Text => named(sel!("IBeamCursor")),
            TextVertical => named(sel!("IBeamCursorForVerticalLayout")),
            ResizeX => named(sel!("resizeLeftRightCursor")),
            ResizeY => named(sel!("resizeUpDownCursor")),
            ResizeNwse => frame_resize(BOTTOM | RIGHT),
            ResizeNesw => frame_resize(TOP | RIGHT),
            Grab => named(sel!("openHandCursor")),
            Grabbing => named(sel!("closedHandCursor")),
            NotAllowed => named(sel!("operationNotAllowedCursor")),
            DragCopy => named(sel!("dragCopyCursor")),
            DragLink => named(sel!("dragLinkCursor")),
            ContextualMenu => named(sel!("contextualMenuCursor")),
            Crosshair => named(sel!("crosshairCursor")),
            ZoomIn => named(sel!("zoomInCursor")),
            ZoomOut => named(sel!("zoomOutCursor")),
            Disappear => named(sel!("disappearingItemCursor")),
            Image(i) => MADE.with(|made| made.borrow().get(i.0 as usize).map_or_else(|| named(sel!("arrowCursor")), |m| m.cursor)),
        }
    }

    /// Sets the mouse cursor.
    pub fn set_cursor(cursor: Cursor) {
        // SAFETY: an instance message on a live NSCursor, on the main thread.
        unsafe {
            let _: () = send(ns_cursor(cursor), sel!("set"), ());
        }
    }

    /// Whether AppKit's current cursor is the plain arrow, which it sets by itself whenever it resets a window's cursor rects.
    pub fn arrow_is_current() -> bool {
        // SAFETY: class getters on live objects, on the main thread.
        unsafe {
            let current: Id = class!("NSCursor").send(sel!("currentCursor"), ());
            current == ns_cursor(Cursor::Arrow)
        }
    }

    /// The cursor AppKit shows now: its image size in points, hotspot and a hash of its pixels, for
    /// `coffee cursor`.
    pub fn current() -> String {
        // SAFETY: class and instance getters on live objects, on the main thread.
        unsafe {
            let cursor: Id = class!("NSCursor").send(sel!("currentCursor"), ());
            let image: Id = send(cursor, sel!("image"), ());
            let size: CGSize = send(image, sel!("size"), ());
            let spot: CGPoint = send(cursor, sel!("hotSpot"), ());
            let tiff: Id = send(image, sel!("TIFFRepresentation"), ());
            let len: usize = send(tiff, sel!("length"), ());
            let bytes = std::slice::from_raw_parts(send::<_, *const u8>(tiff, sel!("bytes"), ()), len);
            let hash = bytes.iter().fold(0xcbf29ce484222325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100000001b3));
            format!("{}x{} hotspot {},{} image #{hash:016x}", size.width, size.height, spot.x, spot.y)
        }
    }

}

#[cfg(target_os = "macos")]
pub use appkit::{arrow_is_current, current, cursor_image, ns_cursor, set_cursor};
