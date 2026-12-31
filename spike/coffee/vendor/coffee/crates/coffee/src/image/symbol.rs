//! SF Symbols: AppKit (macOS) or UIKit (iOS) draws them tinted at the backing scale, and the
//! metrics say where the symbol sits relative to a line of text.

use super::Decoded;
use crate::geom::Rect;
use crate::style::Color;
use crate::sys::symbol::SymbolImage;
use crate::sys::{background_queue, dispatch};
use std::cell::RefCell;
use std::collections::HashSet;

/// Where a symbol's image sits relative to text, in points.
///
/// Lay a symbol out as its `align` box (baseline up to cap height, the box AppKit aligns) and
/// draw the image `width × height` at `node.x - align.x, node.y - align.y`. Centering that box
/// in a row centers the symbol on the text's cap height, like AppKit's stack views; its bottom
/// edge is the text baseline.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SymbolMetrics {
    /// The image's size, AppKit's padding included.
    pub width: f32,
    pub height: f32,
    /// The alignment box inside the image, y down from the image's top. Can poke outside the
    /// image: `minus` is shorter than cap height.
    pub align: Rect,
    /// From the image's top edge down to the text baseline.
    pub baseline: f32,
}

impl SymbolMetrics {
    /// The raster's width and height at `scale` pixels per point.
    pub(super) fn pixels(&self, scale: f32) -> (u32, u32) {
        ((self.width * scale).ceil() as u32, (self.height * scale).ceil() as u32)
    }
}

/// A symbol's pixels plus its metrics.
#[derive(Debug)]
pub(crate) struct RasterSymbol {
    pub image: Decoded,
    #[allow(dead_code)]
    pub metrics: SymbolMetrics,
}

#[derive(Clone, Copy, PartialEq)]
struct Key<'a> {
    name: &'a str,
    point_size: f32,
    weight: u8,
}

impl<'a> Key<'a> {
    fn new(name: &'a str, point_size: f32, weight: f32) -> Option<Self> {
        if !(point_size > 0.0 && point_size.is_finite()) {
            return None;
        }
        Some(Self { name, point_size, weight: weight_index(weight) as u8 })
    }
}

#[cfg(target_os = "macos")]
pub(super) mod handoff {
    use super::{Key, SymbolImage, SymbolMetrics};
    use crate::sys::symbol::SendSymbolImage;
    use std::sync::Mutex;

    struct Entry {
        name: Box<str>,
        size: u32,
        weight: u8,
        metrics: SymbolMetrics,
        image: Option<SendSymbolImage>,
    }

    struct Ring {
        slots: [Option<Entry>; 16],
        next: usize,
    }

    static RECENT: Mutex<Ring> = Mutex::new(Ring { slots: [const { None }; 16], next: 0 });

    impl Ring {
        fn find(&mut self, key: Key<'_>) -> Option<&mut Entry> {
            self.slots.iter_mut().flatten().find(|e| {
                e.size == key.point_size.to_bits() && e.weight == key.weight && &*e.name == key.name
            })
        }
    }

    pub(super) fn metrics(key: Key<'_>) -> Option<SymbolMetrics> {
        Some(RECENT.lock().unwrap_or_else(|e| e.into_inner()).find(key)?.metrics)
    }

    pub(super) fn take(key: Key<'_>) -> Option<(SymbolImage, SymbolMetrics)> {
        let mut ring = RECENT.lock().unwrap_or_else(|e| e.into_inner());
        let entry = ring.find(key)?;
        Some((entry.image.take()?.0, entry.metrics))
    }

    pub(super) fn save(key: Key<'_>, image: SymbolImage, metrics: SymbolMetrics) {
        let entry = Entry {
            name: key.name.into(), size: key.point_size.to_bits(), weight: key.weight,
            metrics, image: Some(SendSymbolImage(image)),
        };
        let mut ring = RECENT.lock().unwrap_or_else(|e| e.into_inner());
        if ring.find(key).is_some() {
            return;
        }
        let i = ring.next;
        ring.next = (i + 1) % ring.slots.len();
        let old = ring.slots[i].replace(entry);
        drop(ring);
        drop(old);
    }

    /// Lets go of every saved image: a hot update replaced this build, or they measure otherwise now.
    pub(crate) fn retire() {
        let old = std::mem::replace(&mut RECENT.lock().unwrap_or_else(|e| e.into_inner()).slots, [const { None }; 16]);
        drop(old);
    }
}

#[cfg(target_os = "macos")]
impl super::ImageCache {
    /// Populate the layout-to-raster handoff from the first window's visible views.
    pub(crate) fn prime_symbol_metrics<'a>(trees: impl Iterator<Item = &'a crate::node::Tree>) {
        use crate::node::{ImageSrc, Kind};
        let mut jobs = [Key { name: "", point_size: 0.0, weight: 0 }; 16];
        let mut n = 0;
        'collect: for t in trees {
            for node in &t.nodes {
                if let Kind::Image(ImageSrc::Symbol(name)) = node.kind(t)
                    && let Some(k) = Key::new(t.str(name), node.style.font_size, node.style.weight)
                    && !jobs[..n].contains(&k)
                {
                    jobs[n] = k;
                    n += 1;
                    if n == jobs.len() { break 'collect; }
                }
            }
        }
        if n < 3 { return; }
        crate::sys::parallel_for(3, &|i| {
            for &k in jobs[i..n].iter().step_by(3) {
                if let Some(image) = SymbolImage::new(k.name, k.point_size as f64, k.weight as usize) {
                    let metrics = metrics_of(&image);
                    handoff::save(k, image, metrics);
                }
            }
        });
    }
}

/// The metrics of symbol `name` at `point_size` and `weight` (100..900 like text), without
/// drawing it. `None` for unknown names.
pub(crate) fn symbol_metrics(name: &str, point_size: f32, weight: f32) -> Option<SymbolMetrics> {
    let key = Key::new(name, point_size, weight)?;
    #[cfg(target_os = "macos")]
    if let Some(metrics) = handoff::metrics(key) {
        return Some(metrics);
    }
    let image = lookup(key)?;
    let metrics = metrics_of(&image);
    #[cfg(target_os = "macos")]
    handoff::save(key, image, metrics);
    Some(metrics)
}

/// Draws SF Symbol `name` at `point_size` and `weight` (100..900, snapped to the nine symbol
/// weights) in `color` at `scale` pixels per point. `None` for unknown names, logged once.
pub(crate) fn rasterize_symbol(name: &str, point_size: f32, weight: f32, color: Color, scale: f32) -> Option<RasterSymbol> {
    rasterize_symbol_into(None, name, point_size, weight, color, scale)
}

/// `rasterize_symbol` on `pixels` (width, height) from its bottom-left corner, or as many as it
/// measures now: AppKit rounds a symbol's size to the display's pixels, so a texture made before the
/// display's scale changed can be a point off.
pub(super) fn rasterize_symbol_into(pixels: Option<(u32, u32)>, name: &str, point_size: f32, weight: f32, color: Color, scale: f32) -> Option<RasterSymbol> {
    let key = Key::new(name, point_size, weight)?;
    #[cfg(target_os = "macos")]
    let saved = handoff::take(key);
    #[cfg(target_os = "ios")]
    let saved = None;
    let (image, metrics) = match saved {
        Some(pair) => pair,
        None => {
            let image = lookup(key)?;
            let metrics = metrics_of(&image);
            (image, metrics)
        }
    };
    let (width, height) = pixels.unwrap_or_else(|| metrics.pixels(scale));
    let rgba = [color.r as f64, color.g as f64, color.b as f64, color.a as f64];
    let pixels = image.draw_tinted(width, height, scale as f64, rgba)?;
    Some(RasterSymbol { image: Decoded { width, height, pixels, texture: None }, metrics })
}

/// Loads the platform's symbol catalog on a background thread. The first symbol a process draws
/// is slow; call this at launch so the first frame doesn't.
pub(crate) fn prewarm_symbols() {
    dispatch(background_queue(), || {
        #[cfg(target_os = "macos")]
        let _ = SymbolImage::new("circle", 13.0, 3);
        #[cfg(target_os = "ios")]
        let _ = rasterize_symbol("circle", 13.0, 400.0, Color::BLACK, 2.0);
    });
}

/// Maps a 100..900 weight to the nearest of the nine symbol weights (0 ultralight to 8 black, the
/// order `sys::symbol` hands to AppKit's `NSFontWeight` or UIKit's `UIImageSymbolWeight`).
pub(super) fn weight_index(weight: f32) -> usize {
    if weight == 400.0 { 3 } else { ((weight / 100.0).round().clamp(1.0, 9.0) as usize) - 1 }
}

fn lookup(Key { name, point_size, weight }: Key<'_>) -> Option<SymbolImage> {
    let image = SymbolImage::new(name, point_size as f64, weight as usize);
    if image.is_none() {
        thread_local! {
            static LOGGED: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
        }
        LOGGED.with(|l| {
            if l.borrow_mut().insert(name.to_string()) {
                eprintln!("coffee: symbol(\"{name}\") isn't an SF Symbol; look the name up in the SF Symbols app");
            }
        });
    }
    image
}

fn metrics_of(image: &SymbolImage) -> SymbolMetrics {
    let size = image.size();
    let a = image.alignment_rect();
    let top = size.height - (a.origin.y + a.size.height);
    SymbolMetrics {
        width: size.width as f32,
        height: size.height as f32,
        align: Rect::new(a.origin.x as f32, top as f32, a.size.width as f32, a.size.height as f32),
        baseline: (size.height - a.origin.y) as f32,
    }
}
