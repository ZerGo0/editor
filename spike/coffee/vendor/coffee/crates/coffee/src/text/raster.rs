//! Glyph rasterization: one glyph of one font instance into a tight bitmap, A8 coverage for
//! ordinary glyphs and premultiplied BGRA for color glyphs (emoji).

use super::{with_text, Inbox};
use crate::geom::Point;
use crate::scene::{GlyphImage, GlyphKey, Raster};
use crate::sys::cg::{Bitmap, GLYPH_SIDE, GlyphStyle};
use crate::sys::ct::CtFont;
use crate::sys::objc::autoreleasepool;
use crate::sys::{background_queue, dispatch, parallel_for, CGPoint, CGRect};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Pixels kept around the outline on every side: font smoothing spreads ink up to about half a
/// pixel past it, and the outermost row and column stay empty for bilinear sampling.
const PAD: f64 = 2.0;
/// Bitmaps bigger than this on either side aren't made (no atlas could hold them).
const MAX_SIDE: f64 = 4096.0;

/// Outline y extents plus the bitmap's PAD and one pixel for floor/ceil and pen snapping.
/// Kept in f64, as `glyph_box` does; callers round stored f32 envelopes outward.
pub(super) fn line_margin(bounds: (f64, f64), scale: f32) -> (f64, f64) {
    let slack = (PAD + 1.0) / scale as f64;
    (bounds.0 - slack, bounds.1 + slack)
}

/// Rasterizes glyph `key.glyph` of font instance `key.font` at backing `scale`, with its pen
/// `key.subpx` quarter pixels right of a whole pixel; `left`/`top` are relative to that whole
/// pixel. `None` for blank glyphs (spaces), unknown instances, and absurd sizes.
///
/// Text looks like AppKit's: grayscale antialiasing, no LCD subpixel AA, and macOS font smoothing,
/// which thickens strokes by `key.level` so light text gains weight and black text gains none.
/// `key.smoothing` off draws the outlines as they are, with no dilation.
/// Synthetic stroke (`Style::stroke`) is drawn here, so it costs nothing in shaping.
pub(crate) fn rasterize(key: GlyphKey, scale: f32) -> Option<GlyphImage> {
    with_text(|t| {
        if !t.glyphs.landed.is_empty() && let Some((img, _)) = t.glyphs.landed.remove(&(key, scale.to_bits())) {
            return img;
        }
        let inst = t.fonts.get(key.font)?;
        autoreleasepool(|| {
            glyph_image_bounded(&inst.font, key.glyph, key.subpx.min(3), key.level, key.smoothing, scale as f64, inst.stroke as f64, inst.color, t.fonts.glyph_bounds(key.font, inst, key.glyph))
        })
    })
}

/// File-font glyphs rasterize on the frame until this much of it has gone to them; the rest go to
/// a background queue and draw a frame or two later. A screenful of faces seen for the first time
/// (or one row of a font with very detailed outlines) can't stall a frame, and a
/// weight-slider tick over a grid of previews still lands whole in the frame that asked for it.
pub(super) const FRAME_BUDGET: Duration = Duration::from_millis(4);

/// A glyph rasterization's identity: the key and the scale's bits.
type JobKey = (GlyphKey, u32);

/// File-font glyphs rasterizing in the background, and the ones that came back.
#[derive(Default)]
pub(super) struct Jobs {
    /// Time file-font glyphs have taken on this frame.
    pub spent: Duration,
    in_flight: HashSet<JobKey>,
    /// Landed results waiting for the atlas to ask again, with the epoch they landed in.
    pub(super) landed: HashMap<JobKey, (Option<GlyphImage>, u32)>,
    inbox: Arc<Inbox<(JobKey, Option<GlyphImage>)>>,
    batch: Batch,
}

impl Jobs {
    /// Takes in rasterized glyphs. True if any landed.
    pub fn poll(&mut self, epoch: u32) -> bool {
        let landed = self.inbox.take();
        let any = !landed.is_empty();
        for (k, img) in landed {
            self.in_flight.remove(&k);
            self.landed.insert(k, (img, epoch));
        }
        any
    }

    /// A new frame: the budget refills, and glyphs nobody asked for since they landed are dropped
    /// (their text scrolled away or changed).
    pub fn end_frame(&mut self, epoch: u32) {
        self.spent = Duration::ZERO;
        if !self.landed.is_empty() {
            self.landed.retain(|_, (_, at)| epoch.wrapping_sub(*at) <= 2);
        }
    }
}

/// The frame's answer for glyph `key` at `scale`. System, installed, and family fonts rasterize
/// right away, as do file fonts until `FRAME_BUDGET` is spent; after that a file font's glyph
/// rasterizes on a background queue and is `Later` until it lands (the waker requests a frame).
pub(crate) fn rasterize_for_frame(key: GlyphKey, scale: f32) -> Raster {
    with_text(|t| {
        let k = (key, scale.to_bits());
        if !t.glyphs.landed.is_empty() && let Some((img, _)) = t.glyphs.landed.remove(&k) {
            return img.into();
        }
        if !t.glyphs.in_flight.is_empty() && t.glyphs.in_flight.contains(&k) {
            return Raster::Later;
        }
        let Some(inst) = t.fonts.get(key.font) else { return Raster::Blank };
        let (subpx, stroke, color, smoothing) = (key.subpx.min(3), inst.stroke as f64, inst.color, key.smoothing);
        if !inst.background || t.glyphs.spent < FRAME_BUDGET {
            let start = inst.background.then(Instant::now);
            let img = autoreleasepool(|| glyph_image_bounded(&inst.font, key.glyph, subpx, key.level, smoothing, scale as f64, stroke, color, t.fonts.glyph_bounds(key.font, inst, key.glyph)));
            if let Some(start) = start {
                t.glyphs.spent += start.elapsed();
            }
            return img.into();
        }
        let (font, inbox) = (inst.font.clone(), t.glyphs.inbox.clone());
        t.glyphs.in_flight.insert(k);
        dispatch(background_queue(), move || {
            let img = autoreleasepool(|| glyph_image(&font, key.glyph, subpx, key.level, smoothing, scale as f64, stroke, color));
            inbox.push((k, img));
        });
        Raster::Later
    })
}

static QUARTER_PIXEL_PENS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Puts each glyph at the nearest quarter device pixel instead of CoreGraphics' subpixel step, so
/// Coffee's text no longer lands exactly where AppKit's would. Call it before opening a window.
pub fn quarter_pixel_pens() {
    QUARTER_PIXEL_PENS.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Batches smaller than this rasterize one at a time, as the atlas asks: waking the queue's
/// threads costs more than it saves.
const MIN_BATCH: usize = 4;
/// Batches smaller than this rasterize a glyph per core, not a run of one font per core: 6–7 new
/// glyphs of one font (a keystroke's) take less time on that many cores than in one call.
/// Above that, a run can share the owner's grid and the pixel buffers recycled after the last batch.
const SMALL_BATCH: usize = 8;

/// The frame's staging buffers. A whole batch shares one scale, so its keys need no scale bits.
#[derive(Default)]
struct Batch {
    jobs: Vec<(GlyphKey, bool)>,
    collisions: HashSet<GlyphKey>,
    runs: Vec<Run>,
    outputs: Vec<Mutex<Option<GlyphImage>>>,
}

/// A worker takes one CTFont, not a reference to the thread-local instance or its caches.
struct Run {
    font: CtFont,
    stroke: f32,
    color: bool,
    range: Range<usize>,
}

impl Run {
    fn draw(&self, jobs: &[(GlyphKey, bool)], scale: f64, mut put: impl FnMut(Option<GlyphImage>)) {
        let key = jobs[0].0;
        if jobs.len() == 1 {
            put(glyph_image(&self.font, key.glyph, key.subpx.min(3), key.level, key.smoothing, scale, self.stroke as f64, self.color));
        } else {
            let glyph = |i: usize| (jobs[i].0.glyph, jobs[i].0.subpx.min(3));
            draw_run(&self.font, jobs.len(), glyph, key.level, key.smoothing, scale, put);
        }
    }
}

/// Rasterizes `keys`, the glyphs a frame is about to ask `rasterize_for_frame` (or `rasterize`)
/// for, in parallel across cores, and keeps the images for those calls. It does only what those
/// calls would do on the spot: file-font glyphs past `FRAME_BUDGET` are left to them, to go to the
/// background. A frame showing a screenful of new text (a weight-slider tick over a grid of
/// previews, a first frame) waits on its slowest core instead of the sum of its glyphs.
pub(crate) fn prefetch(keys: &[GlyphKey], scale: f32) {
    if keys.len() < MIN_BATCH {
        return;
    }
    with_text(|t| {
        let s = scale.to_bits();
        let Jobs { batch, landed, in_flight, spent, .. } = &mut t.glyphs;
        let Batch { jobs, collisions, runs, outputs } = batch;
        jobs.clear();
        collisions.clear();
        let mut seen = [None; 256];
        let mut alpha = false;
        for &key in keys {
            let at = (key.glyph as usize ^ (key.subpx as usize * 67) ^ key.font.wrapping_mul(157) as usize) & (seen.len() - 1);
            if let Some(first) = seen[at] {
                if first == key || !collisions.insert(key) {
                    continue;
                }
            } else {
                seen[at] = Some(key);
            }
            if landed.contains_key(&(key, s)) || in_flight.contains(&(key, s)) {
                continue;
            }
            if let Some(inst) = t.fonts.get(key.font) {
                jobs.push((key, inst.background));
                alpha |= !inst.color;
            }
        }
        if jobs.len() < MIN_BATCH {
            let mut eligible = keys.iter().filter(|&&k| jobs.iter().any(|j| j.0 == k));
            if !jobs.iter().any(|j| j.1) || eligible.nth(MIN_BATCH - 1).is_none() {
                return;
            }
        }
        jobs.sort_unstable_by_key(|&(k, file)| (file, k.font, k.level, k.smoothing, k.glyph, k.subpx));
        if alpha {
            crate::sys::cg::prime_glyph_alpha();
        }
        let mut run = |round: Range<usize>| {
            let mut start = round.start;
            while start < round.end {
                let (first, file) = jobs[start];
                let inst = t.fonts.get(first.font).unwrap();
                let mut end = start + 1;
                if round.len() >= SMALL_BATCH && !file && inst.stroke == 0.0 && !inst.color {
                    while end < round.end {
                        let k = jobs[end].0;
                        if k.font != first.font || k.level != first.level || k.smoothing != first.smoothing {
                            break;
                        }
                        end += 1;
                    }
                }
                runs.push(Run { font: inst.font.clone(), stroke: inst.stroke, color: inst.color, range: start..end });
                start = end;
            }
            if outputs.len() < round.end {
                outputs.resize_with(round.end, Mutex::default);
            }
            let draw = |i: usize| {
                let r = &runs[i];
                let mut slots = outputs[r.range.clone()].iter();
                let put = |img| *slots.next().unwrap().lock().unwrap() = img;
                autoreleasepool(|| r.draw(&jobs[r.range.clone()], scale as f64, put));
            };
            if runs.len() == 1 {
                draw(0);
            } else if !runs.is_empty() {
                parallel_for(runs.len(), &draw);
            }
            runs.clear();
        };
        let mut done = jobs.partition_point(|&(_, file)| !file);
        run(0..done);
        if done < jobs.len() && *spent < FRAME_BUDGET {
            static PARALLELISM: OnceLock<usize> = OnceLock::new();
            let width = *PARALLELISM.get_or_init(|| std::thread::available_parallelism().map_or(4, |n| n.get()));
            let mut take = width;
            while done < jobs.len() && *spent < FRAME_BUDGET {
                let n = take.min(jobs.len() - done);
                let start = Instant::now();
                run(done..done + n);
                let took = start.elapsed();
                *spent += took;
                done += n;
                let left = FRAME_BUDGET.saturating_sub(*spent);
                take = ((left.as_secs_f64() / took.as_secs_f64().max(1e-6) * n as f64) as usize).max(width);
            }
        }
        landed.reserve(done);
        for (&(k, _), slot) in jobs[..done].iter().zip(outputs) {
            landed.insert((k, s), (slot.get_mut().unwrap().take(), t.epoch));
        }
    })
}

/// Snaps a glyph's pen position (`origin`, window points) the way CoreGraphics places AppKit's
/// glyphs for text `size` points tall at backing `scale`, so Coffee's text is pixel-identical to
/// AppKit's: y to the pixel grid, x down to CoreGraphics' subpixel step, which is
/// 1/ceil(33.3 / pixels-per-em) of a pixel. At 2x that's half pixels for 8.4–16.6pt text and
/// whole pixels from 16.7pt up; steps finer than a quarter pixel end up rounded to quarters.
///
/// Paint puts snapped origins in the scene. The renderer then draws each glyph with
/// `pen = floor(x · scale)`, `subpx = round(fract(x · scale) · 4)` (carrying 4 into the pen), and
/// the image's top-left at `(pen + left, round(y · scale) - top)` in device pixels.
pub(crate) fn snap_origin(origin: Point, size: f32, scale: f32) -> Point {
    pen_snapper(size, scale)(origin)
}

/// Snaps each glyph like `snap_origin`, computing the subpixel step once for the text.
pub(crate) fn pen_snapper(size: f32, scale: f32) -> impl Fn(Point) -> Point {
    let steps = (100.0 / (3.0 * size * scale)).ceil().max(1.0);
    let quarter = QUARTER_PIXEL_PENS.load(std::sync::atomic::Ordering::Relaxed);
    move |origin| {
        let x = if quarter {
            origin.x
        } else {
            (origin.x * scale * steps).floor() / steps / scale
        };
        Point { x, y: crate::gpu::round_px(origin.y * scale) / scale }
    }
}

/// Where glyph bounds `b` put a glyph's bitmap at `scale`, with its pen `shift` pixels right of a
/// whole pixel and ink grown by `grow` points: (left, bottom, top, width, height) in pixels, the
/// first three relative to the pen's pixel. `None` for blank glyphs and absurd sizes.
fn glyph_box(b: CGRect, shift: f64, scale: f64, grow: f64) -> Option<(f64, f64, f64, usize, usize)> {
    if b.size.width <= 0.0 || b.size.height <= 0.0 || scale.is_nan() || scale <= 0.0 {
        return None;
    }
    let left = ((b.origin.x - grow) * scale + shift).floor() - PAD;
    let right = ((b.origin.x + b.size.width + grow) * scale + shift).ceil() + PAD;
    let bottom = ((b.origin.y - grow) * scale).floor() - PAD;
    let top = ((b.origin.y + b.size.height + grow) * scale).ceil() + PAD;
    let (w, h) = (right - left, top - bottom);
    if w > MAX_SIDE || h > MAX_SIDE {
        return None;
    }
    Some((left, bottom, top, w as usize, h as usize))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn glyph_image(font: &CtFont, glyph: u16, subpx: u8, level: u8, smoothing: bool, scale: f64, stroke: f64, color: bool) -> Option<GlyphImage> {
    glyph_image_bounded(font, glyph, subpx, level, smoothing, scale, stroke, color, font.glyph_bounds(glyph))
}

#[allow(clippy::too_many_arguments)]
fn glyph_image_bounded(font: &CtFont, glyph: u16, subpx: u8, level: u8, smoothing: bool, scale: f64, stroke: f64, color: bool, bounds: CGRect) -> Option<GlyphImage> {
    let stroke = if color { 0.0 } else { stroke };
    let shift = subpx as f64 / 4.0;
    let (left, bottom, top, w, h) = glyph_box(bounds, shift, scale, stroke / 2.0)?;
    let style = GlyphStyle { scale, stroke, level, smoothing };
    let pixels = Bitmap::glyph_pixels(w, h, color, style, |bitmap| {
        let pen = CGPoint { x: (shift - left) / scale, y: -bottom / scale };
        if color || stroke > 0.0 {
            font.draw_glyph(glyph, pen, bitmap);
        } else {
            bitmap.fill_glyph(font, glyph, pen);
        }
    })?;
    Some(GlyphImage { width: w as u32, height: h as u32, left: left as i32, top: top as i32, color, pixels })
}

/// Additional separation between cells on both axes, beyond each glyph's own `PAD`.
const GAP: usize = 2;

/// A cell in a GLYPH_SIDE-square grid. Blank glyphs keep their place in the
/// output with a zero width, but need neither a pen nor space in the grid.
#[derive(Clone, Copy, Default)]
struct Tile {
    left: i32,
    top: i32,
    x: u8,
    y: u8,
    w: u8,
    h: u8,
}

/// Draw filled monochrome glyphs in shelves, one draw call per grid.
/// Strokes can come out a level off when moved, so they and color draw alone.
fn draw_run(font: &CtFont, n: usize, glyph: impl Fn(usize) -> (u16, u8), level: u8, smoothing: bool, scale: f64, mut put: impl FnMut(Option<GlyphImage>)) {
    const INLINE: usize = 64;
    let mut ids = [0; INLINE];
    let mut bounds = [CGRect::default(); INLINE];
    let mut bound = [0u8; INLINE];
    let mut cells = [Tile::default(); INLINE];
    let mut pens = [CGPoint::default(); INLINE];
    let style = GlyphStyle { scale, stroke: 0.0, level, smoothing };
    for base in (0..n).step_by(INLINE) {
        let len = (n - base).min(INLINE);
        let mut unique = 0;
        for (i, index) in bound[..len].iter_mut().enumerate() {
            let id = glyph(base + i).0;
            if unique == 0 || ids[unique - 1] != id {
                ids[unique] = id;
                unique += 1;
            }
            *index = (unique - 1) as u8;
        }
        font.glyph_bounds_into(&ids[..unique], &mut bounds[..unique]);
        let mut first = 0;
        while first < len {
            let (mut x, mut y, mut row_h) = (0, 0, 0);
            let (mut end, mut count) = (first, 0);
            while end < len {
                let (id, phase) = glyph(base + end);
                let shift = phase as f64 / 4.0;
                let Some((left, bottom, top, w, h)) = glyph_box(bounds[bound[end] as usize], shift, scale, 0.0) else {
                    cells[end] = Tile::default();
                    end += 1;
                    continue;
                };
                if !(1..=GLYPH_SIDE).contains(&w) || !(1..=GLYPH_SIDE).contains(&h) {
                    break;
                }
                if x + w > GLYPH_SIDE {
                    if y + row_h + GAP + h > GLYPH_SIDE {
                        break;
                    }
                    x = 0;
                    y += row_h + GAP;
                    row_h = 0;
                } else if y + h > GLYPH_SIDE {
                    break;
                }
                cells[end] = Tile { left: left as i32, top: top as i32, x: x as u8, y: y as u8, w: w as u8, h: h as u8 };
                ids[count] = id;
                pens[count] = CGPoint { x: (x as f64 + shift - left) / scale, y: (y + h) as f64 + bottom };
                count += 1;
                x += w + GAP;
                row_h = row_h.max(h);
                end += 1;
            }
            if end == first {
                let (id, subpx) = glyph(base + first);
                put(glyph_image_bounded(font, id, subpx, level, smoothing, scale, 0.0, false, bounds[bound[first] as usize]));
                first += 1;
                continue;
            }
            let height = y + row_h;
            for pen in &mut pens[..count] {
                pen.y = (height as f64 - pen.y) / scale;
            }
            if count == 0 || Bitmap::glyph_grid(height, style, |b| {
                b.fill_glyphs(font, &ids[..count], &pens[..count]);
                for &Tile { left, top, x, y, w, h } in &cells[first..end] {
                    put((w != 0).then(|| {
                        let pixels = b.grid_pixels(x as usize, b.height - height + y as usize, w as usize, h as usize);
                        GlyphImage { width: w as u32, height: h as u32, left, top, color: false, pixels }
                    }));
                }
            }).is_none() {
                for _ in first..end { put(None); }
            }
            first = end;
        }
    }
}
