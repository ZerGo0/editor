//! SF Symbols: look a symbol up by name at a point size and weight, read its size and alignment
//! rect, and draw it tinted into BGRA8 premultiplied sRGB memory. AppKit's `NSImage` does it on
//! macOS and UIKit's `UIImage` on iOS, behind the same four calls, so `image::symbol` and a
//! `symbol("…")` node lay out and draw identically on both. Works on any thread; each call runs
//! inside its own autorelease pool.

use super::imageio::{bitmap_context, fill, BLEND_SOURCE_IN};
#[cfg(target_os = "macos")]
use super::imageio::CGContextScaleCTM;
use super::objc::{autoreleasepool, send, Id, Strong, NIL};
use super::{nsstring, CGRect, CGSize};

/// `NSCompositingOperationSourceOver`, which macOS's `drawInRect:fromRect:operation:fraction:` takes.
#[cfg(target_os = "macos")]
const SOURCE_OVER: usize = 2;

/// A configured symbol image (a retained NSImage on macOS, UIImage on iOS). Held by the name, point
/// size, and weight index it came from too on iOS, so drawing it at a larger scale can ask UIKit for
/// a raster of that size instead of magnifying a small one.
pub struct SymbolImage {
    image: Strong,
    #[cfg(target_os = "ios")]
    recipe: Recipe,
}

/// An undrawn image moving from layout to the thread that will draw it.
#[cfg(target_os = "macos")]
pub(crate) struct SendSymbolImage(pub(crate) SymbolImage);

// SAFETY: AppKit allows handing an image to another thread, not concurrent
// access. This owns the configured NSImage, isn't Clone or Sync, and carries no
// graphics context across threads.
#[cfg(target_os = "macos")]
unsafe impl Send for SendSymbolImage {}

/// What to ask UIKit for again when a symbol is drawn at another scale.
#[cfg(target_os = "ios")]
struct Recipe {
    name: String,
    point_size: f64,
    /// 0..8, ultralight to black.
    weight: usize,
    /// The image's size in points, UIKit's padding included.
    size: CGSize,
    /// The alignment rect in points, bottom-up like NSImage's: from the text baseline (its bottom) up
    /// to cap height.
    align: CGRect,
}

/// The nine symbol weights, ultralight to black, as the `NSFontWeight` an NSImage configuration takes.
#[cfg(target_os = "macos")]
const WEIGHTS: [f64; 9] = [-0.8, -0.6, -0.4, 0.0, 0.23, 0.3, 0.4, 0.56, 0.62];

#[cfg(target_os = "macos")]
struct Configuration {
    size: u64,
    weight: u8,
    value: Strong,
}

// SAFETY: NSImageSymbolConfiguration is an immutable value object (applying a
// configuration returns a new one). Retains are atomic; this never holds an NSImage.
#[cfg(target_os = "macos")]
unsafe impl Send for Configuration {}

/// The catalog prewarm and layout can reuse the same point-size configurations.
#[cfg(target_os = "macos")]
fn configuration(point_size: f64, index: usize) -> Option<Strong> {
    use std::sync::Mutex;
    static CACHE: Mutex<([Option<Configuration>; 8], usize)> = Mutex::new(([const { None }; 8], 0));

    let size = point_size.to_bits();
    let weight = index as u8;
    let matches = |c: &Configuration| c.size == size && c.weight == weight;
    {
        let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = cache.0.iter().flatten().find(|c| matches(c)) {
            return Some(c.value.clone());
        }
    }
    // SAFETY: the class method takes two CGFloats and returns an autoreleased configuration.
    let config: Id = unsafe {
        class!("NSImageSymbolConfiguration").send(sel!("configurationWithPointSize:weight:"), (point_size, WEIGHTS[index]))
    };
    if config == NIL {
        return None;
    }
    let value = Strong::retain(config);
    let entry = Configuration { size, weight, value: value.clone() };
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if !cache.0.iter().flatten().any(matches) {
        let i = cache.1;
        cache.1 = (i + 1) % cache.0.len();
        let old = cache.0[i].replace(entry);
        drop(cache);
        drop(old);
    }
    Some(value)
}

impl SymbolImage {
    /// The SF Symbol `name` at `point_size` and `weight` (`weight_index` counts 0..8 from ultralight
    /// to black, the nine weights Coffee text uses). `None` if no symbol has that name. With the
    /// `private-symbols` feature it also asks AppKit for the private system symbol of that name.
    pub fn new(name: &str, point_size: f64, weight_index: usize) -> Option<SymbolImage> {
        let index = weight_index.min(8);
        autoreleasepool(|| {
            #[cfg(target_os = "macos")]
            {
                // SAFETY: AppKit class methods with an NSString and two numbers, answering an NSImage;
                // the private lookup is sent only after `respondsToSelector:` says the class has it.
                unsafe {
                    let ns_image = class!("NSImage");
                    let base: Id =
                        ns_image.send(sel!("imageWithSystemSymbolName:accessibilityDescription:"), (nsstring(name), NIL));
                    #[cfg(feature = "private-symbols")]
                    let base: Id = if base == NIL {
                        let lookup = sel!("imageWithPrivateSystemSymbolName:accessibilityDescription:");
                        if ns_image.send::<_, bool>(sel!("respondsToSelector:"), (lookup,)) {
                            ns_image.send(lookup, (nsstring(name), NIL))
                        } else {
                            NIL
                        }
                    } else {
                        base
                    };
                    if base == NIL {
                        return None;
                    }
                    let config = configuration(point_size, index)?;
                    let image: Id = send(base, sel!("imageWithSymbolConfiguration:"), (config.id(),));
                    if image == NIL {
                        return None;
                    }
                    Some(SymbolImage { image: Strong::retain(image) })
                }
            }
            #[cfg(target_os = "ios")]
            {
                let image = ios_image(name, point_size, index)?;
                let (size, align) = ios_metrics(image, point_size);
                Some(SymbolImage { image: Strong::retain(image), recipe: Recipe { name: name.to_string(), point_size, weight: index, size, align } })
            }
        })
    }

    /// The image's size in points, the platform's padding included.
    pub fn size(&self) -> CGSize {
        #[cfg(target_os = "macos")]
        // SAFETY: an NSImage getter answering an NSSize.
        unsafe {
            send(self.image.id(), sel!("size"), ())
        }
        #[cfg(target_os = "ios")]
        {
            self.recipe.size
        }
    }

    /// The alignment rect in points, in bottom-up image coordinates: from the text baseline (its
    /// bottom) up to cap height.
    pub fn alignment_rect(&self) -> CGRect {
        #[cfg(target_os = "macos")]
        // SAFETY: an NSImage getter answering an NSRect.
        unsafe {
            send(self.image.id(), sel!("alignmentRect"), ())
        }
        #[cfg(target_os = "ios")]
        {
            self.recipe.align
        }
    }

    /// Draws the symbol filling a `width × height` pixel buffer at `scale` pixels per point,
    /// every pixel recolored to `rgba` (sRGB, straight alpha) keeping the symbol's coverage.
    /// BGRA8 premultiplied, rows top to bottom. `None` if the bitmap context can't be made.
    pub fn draw_tinted(&self, width: u32, height: u32, scale: f64, rgba: [f64; 4]) -> Option<Vec<u8>> {
        let (w, h) = (width as usize, height as usize);
        if w == 0 || h == 0 {
            return None;
        }
        let mut pixels = vec![0u8; w * h * 4];
        {
            let ctx = bitmap_context(&mut pixels, w, h)?;
            autoreleasepool(|| {
                #[cfg(target_os = "macos")]
                {
                    let size = self.size();
                    let rect = CGRect::new(0.0, 0.0, size.width, size.height);
                    // SAFETY: AppKit drawing calls with a live CGContext and NSImage.
                    unsafe {
                        CGContextScaleCTM(ctx.ptr(), scale, scale);
                        let gc: Id = class!("NSGraphicsContext").send(sel!("graphicsContextWithCGContext:flipped:"), (ctx.ptr(), false));
                        assert!(gc != NIL, "NSGraphicsContext graphicsContextWithCGContext:flipped: returned nil");
                        let _: () = class!("NSGraphicsContext").send(sel!("saveGraphicsState"), ());
                        let _: () = class!("NSGraphicsContext").send(sel!("setCurrentContext:"), (gc,));
                        let _: () =
                            send(self.image.id(), sel!("drawInRect:fromRect:operation:fraction:"), (rect, CGRect::default(), SOURCE_OVER, 1.0f64));
                        let _: () = class!("NSGraphicsContext").send(sel!("restoreGraphicsState"), ());
                    }
                }
                #[cfg(target_os = "ios")]
                ios_draw(&self.recipe, self.image.id(), ctx.ptr(), w as f64, h as f64, scale);
            });
            let rect = CGRect::new(0.0, 0.0, w as f64, h as f64);
            fill(&ctx, rect, rgba, BLEND_SOURCE_IN);
        }
        Some(pixels)
    }
}

/// The symbol `name` as a `UIImage` at `point_size` and weight `index`, autoreleased. UIKit's symbol
/// configuration takes a `UIImageSymbolWeight` (1 ultralight to 9 black) and a
/// `UIImageSymbolScale` (2 is medium, which is what a symbol drawn beside text uses).
#[cfg(target_os = "ios")]
fn ios_image(name: &str, point_size: f64, index: usize) -> Option<Id> {
    const SCALE_MEDIUM: usize = 2;
    // SAFETY: UIKit class methods with an NSString, three numbers, and a configuration object;
    // they answer nil for a name that isn't a symbol.
    unsafe {
        let config: Id = class!("UIImageSymbolConfiguration")
            .send(sel!("configurationWithPointSize:weight:scale:"), (point_size, index.min(8) + 1, SCALE_MEDIUM));
        if config == NIL {
            return None;
        }
        let image: Id = class!("UIImage").send(sel!("systemImageNamed:withConfiguration:"), (nsstring(name), config));
        (image != NIL).then_some(image)
    }
}

/// A symbol UIImage's size in points and its alignment rect, bottom-up as NSImage reports it, so
/// `image::symbol`'s metrics arithmetic is the same on both platforms.
///
/// NSImage's `alignmentRect` for a symbol is the box a line of text aligns it by: its bottom edge on
/// the baseline and its height the cap height of the point size. UIImage's `alignmentRectInsets` are
/// layout insets instead (they describe what UIKit's own layout should keep clear), so the box is
/// built here from the symbol's baseline and the system font's cap height at `point_size`.
#[cfg(target_os = "ios")]
fn ios_metrics(image: Id, point_size: f64) -> (CGSize, CGRect) {
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct EdgeInsets {
        top: f64,
        left: f64,
        bottom: f64,
        right: f64,
    }
    // SAFETY: UIImage getters: an NSSize, and a UIEdgeInsets (four CGFloats, returned the same way an
    // NSRect is). The baseline pair is iOS 13's, so it is asked for only where the image has it.
    unsafe {
        let size: CGSize = send(image, sel!("size"), ());
        let insets: EdgeInsets = send(image, sel!("alignmentRectInsets"), ());
        let has_baseline: bool = send(image, sel!("respondsToSelector:"), (sel!("hasBaseline"),));
        let baseline = if has_baseline {
            let has: bool = send(image, sel!("hasBaseline"), ());
            has.then(|| {
                let offset: f64 = send(image, sel!("baselineOffsetFromBottom"), ());
                offset
            })
        } else {
            None
        };
        let bottom = baseline.unwrap_or(insets.bottom);
        let font: Id = class!("UIFont").send(sel!("systemFontOfSize:"), (point_size,));
        let cap: f64 = if font == NIL { 0.0 } else { send(font, sel!("capHeight"), ()) };
        let height = cap.max(0.0);
        let align = CGRect::new(
            insets.left,
            bottom,
            (size.width - insets.left - insets.right).max(0.0),
            height,
        );
        (size, align)
    }
}

/// Draws `recipe` filling `w × h` pixels of `ctx` at `scale` pixels per point.
#[cfg(target_os = "ios")]
fn ios_draw(recipe: &Recipe, held: Id, ctx: *const std::ffi::c_void, w: f64, h: f64, scale: f64) {
    let image = ios_image(&recipe.name, recipe.point_size * scale, recipe.weight).unwrap_or(held);
    let rect = CGRect::new(0.0, 0.0, w, h);
    // SAFETY: UIKit and CoreGraphics drawing calls with a live UIImage and CGContext.
    unsafe {
        let cg: Id = send(image, sel!("CGImage"), ());
        if cg != NIL {
            CGContextDrawImage(ctx, rect, cg);
        } else {
            UIGraphicsPushContext(ctx);
            let _: () = send(image, sel!("drawInRect:"), (rect,));
            UIGraphicsPopContext();
        }
    }
}

#[cfg(target_os = "ios")]
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGContextDrawImage(ctx: *const std::ffi::c_void, rect: CGRect, image: *const std::ffi::c_void);
}

#[cfg(target_os = "ios")]
#[link(name = "UIKit", kind = "framework")]
unsafe extern "C" {
    fn UIGraphicsPushContext(ctx: *const std::ffi::c_void);
    fn UIGraphicsPopContext();
}

/// An autoreleased image of premultiplied BGRA `pixels` (`width × height`, rows top to bottom),
/// `scale` pixels to the point, for a menu's or a toolbar's icon: an `NSImage` on macOS, a `UIImage`
/// on iOS. `None` if CoreGraphics can't make the image.
pub fn image_from_bgra(pixels: Vec<u8>, width: usize, height: usize, scale: f64) -> Option<Id> {
    let image = super::cg::Bitmap::bgra_from(pixels, width, height)?.image()?;
    // SAFETY: platform image calls with a live CGImage, which both retain; the image is autoreleased.
    unsafe {
        #[cfg(target_os = "macos")]
        {
            let size = CGSize { width: width as f64 / scale, height: height as f64 / scale };
            let ns: Id = class!("NSImage").send(sel!("alloc"), ());
            let ns: Id = send(ns, sel!("initWithCGImage:size:"), (image.ptr(), size));
            (ns != NIL).then(|| send::<_, Id>(ns, sel!("autorelease"), ()))
        }
        #[cfg(target_os = "ios")]
        {
            const UP: usize = 0;
            let ui: Id = class!("UIImage").send(sel!("alloc"), ());
            let ui: Id = send(ui, sel!("initWithCGImage:scale:orientation:"), (image.ptr(), scale, UP));
            (ui != NIL).then(|| send::<_, Id>(ui, sel!("autorelease"), ()))
        }
    }
}

/// A retained template `NSImage` of the SF Symbol `name`, with `label` as its accessibility
/// description, `value` of a variable symbol filled in (0 to 1), and `size` its point size and weight
/// index or the system's own: a status item's icon. `None` if no symbol has that
/// name.
#[cfg(target_os = "macos")]
pub fn template_symbol_image(name: &str, label: &str, value: Option<f32>, size: Option<(f32, usize)>) -> Option<Strong> {
    autoreleasepool(|| {
        // SAFETY: AppKit class method with NSStrings, answering an NSImage; retained before the pool drains.
        unsafe {
            let mut image: Id = match value {
                Some(value) => class!("NSImage").send(
                    sel!("imageWithSystemSymbolName:variableValue:accessibilityDescription:"),
                    (nsstring(name), value as f64, nsstring(label)),
                ),
                None => class!("NSImage").send(
                    sel!("imageWithSystemSymbolName:accessibilityDescription:"),
                    (nsstring(name), nsstring(label)),
                ),
            };
            if let Some((points, weight)) = size
                && image != NIL
            {
                let config: Id = class!("NSImageSymbolConfiguration")
                    .send(sel!("configurationWithPointSize:weight:"), (points as f64, WEIGHTS[weight.min(8)]));
                image = send(image, sel!("imageWithSymbolConfiguration:"), (config,));
            }
            if image == NIL {
                return None;
            }
            let _: () = send(image, sel!("setTemplate:"), (true,));
            Some(Strong::retain(image))
        }
    })
}
