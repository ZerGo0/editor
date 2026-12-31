//! The `canvas` escape hatch: you paint, Coffee positions. The closure gets a `Canvas` and the
//! node's bounds in window points, and runs every frame the node is painted.

use crate::geom::{Point, Rect};
use crate::gpu::Gpu;
use crate::gradient::Gradient;
use crate::image::{self, ImageCache, Lookup, Pixels, Source};
use crate::path::{self, Flat, Path, Stroke, StrokeScratch};
use crate::raster::Rule;
use crate::scene::{self, ClipId, Scene};
use crate::style::{Color, Curve};

/// How far, in device pixels, a flattened curve or round join may stray from the true shape.
const TOLERANCE: f32 = 0.03;

/// What drawing a canvas needs between frames, so steady state allocates nothing.
#[derive(Default)]
pub(crate) struct Scratch {
    tris: Vec<Point>,
    /// A polyline's points without the repeated ones.
    points: Vec<Point>,
    idx: Vec<u32>,
    flat: Flat,
    edges: Vec<[f32; 4]>,
    stroke: StrokeScratch,
}

/// What `Canvas::image` reaches the renderer through: the cache that registers pixels, and the GPU.
pub(crate) struct Images<'a> {
    pub cache: &'a std::cell::RefCell<ImageCache>,
    pub gpu: &'a std::cell::RefCell<Gpu>,
}

/// Drawing commands for a `canvas` node. Coordinates are window points; use `bounds` to place things.
pub struct Canvas<'a> {
    pub(crate) scene: &'a mut Scene,
    pub(crate) clip: ClipId,
    pub(crate) opacity: f32,
    pub(crate) scratch: &'a mut Scratch,
    pub(crate) scale: f32,
    /// None where nothing draws to a screen: `image` then draws nothing.
    pub(crate) images: Option<Images<'a>>,
}

impl Canvas<'_> {
    /// A filled rectangle.
    pub fn rect(&mut self, r: Rect, color: Color) {
        self.rounded(r, 0.0, color);
    }

    /// A filled rectangle with rounded corners.
    pub fn rounded(&mut self, r: Rect, radius: f32, color: Color) {
        self.rounded_curve(r, radius, Curve::default(), color);
    }

    /// `rounded` with corners of the given curve.
    pub fn rounded_curve(&mut self, r: Rect, radius: f32, curve: Curve, color: Color) {
        let radius = radius.min(r.w.min(r.h) / 2.0).max(0.0);
        self.scene.solid(r, radius, curve, color.alpha(self.opacity), self.clip);
    }

    /// A rectangle with rounded corners filled with `gradient`, which spans the rectangle.
    pub fn rect_gradient(&mut self, r: Rect, radius: f32, gradient: &Gradient) {
        self.rect_gradient_curve(r, radius, Curve::default(), gradient);
    }

    /// `rect_gradient` with corners of the given curve.
    pub fn rect_gradient_curve(&mut self, r: Rect, radius: f32, curve: Curve, gradient: &Gradient) {
        let radius = radius.min(r.w.min(r.h) / 2.0).max(0.0);
        let gradient = self.scene.fill(gradient.alpha(self.opacity), r);
        self.scene.quad(scene::Quad {
            bounds: r,
            radii: [radius; 4],
            curve,
            bg: Color::TRANSPARENT,
            border: [0.0; 4],
            border_color: Color::TRANSPARENT,
            gradient,
            clip: self.clip,
        });
    }

    /// A rectangle outline `width` points thick, drawn inside `r`.
    pub fn stroke_rect(&mut self, r: Rect, radius: f32, width: f32, color: Color) {
        self.stroke_rect_curve(r, radius, Curve::default(), width, color);
    }

    /// `stroke_rect` with corners of the given curve.
    pub fn stroke_rect_curve(&mut self, r: Rect, radius: f32, curve: Curve, width: f32, color: Color) {
        let radius = radius.min(r.w.min(r.h) / 2.0).max(0.0);
        self.scene.quad(scene::Quad {
            bounds: r,
            radii: [radius; 4],
            curve,
            bg: Color::TRANSPARENT,
            border: [width; 4],
            border_color: color.alpha(self.opacity),
            gradient: 0,
            clip: self.clip,
        });
    }

    /// A filled circle.
    pub fn circle(&mut self, center: Point, radius: f32, color: Color) {
        let r = Rect::new(center.x - radius, center.y - radius, radius * 2.0, radius * 2.0);
        self.rounded_curve(r, radius, Curve::Circular, color);
    }

    /// A straight line `width` points thick.
    pub fn line(&mut self, a: Point, b: Point, width: f32, color: Color) {
        self.polyline(&[a, b], width, color);
    }

    /// Connected line segments `width` points thick, with mitered joins (clamped on sharp turns).
    pub fn polyline(&mut self, points: &[Point], width: f32, color: Color) {
        self.stroked(points, width, color, false);
    }

    /// `polyline` with round ends, drawn as one shape, so translucent ink doesn't build up where
    /// a cap meets its line as it would under a separate `circle`.
    pub fn round_polyline(&mut self, points: &[Point], width: f32, color: Color) {
        self.stroked(points, width, color, true);
    }

    fn stroked(&mut self, points: &[Point], width: f32, color: Color, round: bool) {
        if points.len() < 2 {
            return;
        }
        let Scratch { tris, points: line, .. } = &mut *self.scratch;
        line.clear();
        for &p in points {
            if line.last().is_none_or(|q| (p.x - q.x).hypot(p.y - q.y) > 1e-3) {
                line.push(p);
            }
        }
        let &[first, second, ..] = line.as_slice() else {
            if round {
                self.circle(points[0], width / 2.0, color);
            }
            return;
        };
        tris.clear();
        segments(line, width / 2.0, tris);
        if round {
            cap(first, second, width / 2.0, self.scale, tris);
            cap(line[line.len() - 1], line[line.len() - 2], width / 2.0, self.scale, tris);
        }
        self.scene.path(tris, color.alpha(self.opacity), self.clip);
    }

    /// A filled polygon (any simple polygon, convex or not, in either winding).
    pub fn polygon(&mut self, points: &[Point], color: Color) {
        if points.len() < 3 {
            return;
        }
        let Scratch { tris, idx, .. } = &mut *self.scratch;
        tris.clear();
        triangulate(points, tris, idx);
        self.scene.path(tris, color.alpha(self.opacity), self.clip);
    }

    /// Fills the inside of `path` (every subpath closed, if it isn't) wherever its contours wind
    /// round it, however they overlap, anti-aliased by the area covered as CoreGraphics does.
    pub fn fill(&mut self, path: &Path, color: Color) {
        self.fill_with(path, Rule::NonZero, color);
    }

    /// `fill` with `gradient` in place of a colour, spanning the path's bounds.
    pub fn fill_gradient(&mut self, path: &Path, gradient: &Gradient) {
        let Scratch { flat, edges, .. } = &mut *self.scratch;
        path.flatten(TOLERANCE / self.scale, flat);
        edges.clear();
        path::fill_edges(flat, edges);
        if edges.is_empty() {
            return;
        }
        let g = self.scene.fill(gradient.alpha(self.opacity), edge_bounds(edges));
        self.scene.shape(edges, Rule::NonZero, Color::TRANSPARENT, g, self.clip);
    }

    /// `fill`, leaving out whatever lies inside an even number of contours: a ring drawn as two
    /// circles is a ring whichever way each goes round.
    pub fn fill_even_odd(&mut self, path: &Path, color: Color) {
        self.fill_with(path, Rule::EvenOdd, color);
    }

    fn fill_with(&mut self, path: &Path, rule: Rule, color: Color) {
        let Scratch { flat, edges, .. } = &mut *self.scratch;
        path.flatten(TOLERANCE / self.scale, flat);
        edges.clear();
        path::fill_edges(flat, edges);
        if !edges.is_empty() {
            self.scene.shape(edges, rule, color.alpha(self.opacity), 0, self.clip);
        }
    }

    /// Draws the outline of `path` `width` points thick: butt ends, mitered corners, no dashes.
    /// `stroke_with` changes those.
    pub fn stroke(&mut self, path: &Path, width: impl crate::node::Points, color: Color) {
        self.stroke_with(path, &Stroke::new(width), color);
    }

    /// Draws the outline of `path` as `stroke` says: its width, ends, corners and dashes.
    pub fn stroke_with(&mut self, path: &Path, stroke: &Stroke, color: Color) {
        let Scratch { flat, edges, stroke: scratch, .. } = &mut *self.scratch;
        let tolerance = TOLERANCE / self.scale;
        path.flatten(tolerance, flat);
        edges.clear();
        path::stroke_edges(flat, stroke, tolerance, scratch, edges);
        if !edges.is_empty() {
            self.scene.shape(edges, Rule::NonZero, color.alpha(self.opacity), 0, self.clip);
        }
    }

    /// Draws the part `src` of `pixels` into `dst`, scaled to fit. `src` is in the pixels' own
    /// pixels from their top-left, not points, so a tile of a bigger picture is `Rect::new(x, y, 512.0, 512.0)`;
    /// `dst` is in points, its edges on the device pixel grid like any image's. Sampling stays
    /// inside `src`, so scaled tiles of one picture don't blend into each other.
    pub fn image(&mut self, pixels: &Pixels, src: Rect, dst: Rect) {
        self.image_alpha(pixels, src, dst, 1.0);
    }

    /// `image` drawn at `opacity`, 0 clear to 1 as it is.
    pub fn image_alpha(&mut self, pixels: &Pixels, src: Rect, dst: Rect, opacity: f32) {
        let (w, h) = (pixels.width() as f32, pixels.height() as f32);
        assert!(
            src.x >= -1e-3 && src.y >= -1e-3 && src.x + src.w <= w + 1e-3 && src.y + src.h <= h + 1e-3,
            "Canvas::image: src {src:?} lies outside the {w}x{h} pixels. src is in the image's own pixels from its top-left, not points: use Rect::new(0.0, 0.0, {w}, {h}) for all of it"
        );
        let opacity = opacity * self.opacity;
        if src.is_empty() || dst.is_empty() || opacity <= 0.0 {
            return;
        }
        let Some(res) = &self.images else { return };
        let (mut images, mut gpu) = (res.cache.borrow_mut(), res.gpu.borrow_mut());
        let upload = &mut |w, h, px: image::Upload| match px {
            image::Upload::Bytes(b) => gpu.upload_image(w, h, b),
            image::Upload::Texture(t) => gpu.add_image(t),
        };
        let Lookup::Ready { id, .. } = images.request(Source::Pixels(pixels), |_| 0, upload) else { return };
        let (uv, _) = pixels.in_texture(Rect::new(src.x / w, src.y / h, src.w / w, src.h / h));
        let tint = Color::TRANSPARENT;
        self.scene.image(scene::Image { id, bounds: dst, radii: [0.0; 4], curve: Curve::default(), uv, opacity, grayscale: false, tint, crop: true, p3: pixels.is_p3(), clip: self.clip });
    }

    /// Text at `origin` (the top-left of its line), in the system font.
    pub fn text(&mut self, s: &str, origin: Point, size: f32, color: Color) {
        self.text_in(s, origin, size, crate::style::Font::SYSTEM, color);
    }

    /// `text` in `font`.
    pub fn text_in(&mut self, s: &str, origin: Point, size: f32, font: crate::style::Font, color: Color) {
        let style = crate::style::Style { font_size: size, font, ..Default::default() };
        let laid = crate::text::layout(s, &style, None, self.scale);
        for g in &laid.glyphs {
            let p = crate::text::snap_origin(Point { x: origin.x + g.x, y: origin.y + g.y }, size, self.scale);
            self.scene.glyph(scene::Glyph {
                key: scene::GlyphKey { font: g.font, glyph: g.glyph, subpx: 0, level: 0, smoothing: true },
                origin: p,
                color: color.alpha(self.opacity),
                clip: self.clip,
            });
        }
    }
}

/// Reduce the two endpoints in separate lanes. Four independent reductions let long
/// contours advance without waiting for the preceding min and max.
#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
fn edge_bounds(edges: &[[f32; 4]]) -> Rect {
    use std::arch::aarch64::{vdupq_n_f32, vget_high_f32, vget_low_f32, vld1q_f32, vmax_f32, vmaxq_f32, vmin_f32, vminq_f32, vst1_f32};
    let (mut lo, mut hi) = ([0.0; 2], [0.0; 2]);
    // SAFETY: NEON is enabled. Every edge holds four initialized floats, and each
    // store writes exactly two floats into its corresponding array.
    unsafe {
        let mut min = [vdupq_n_f32(f32::MAX); 4];
        let mut max = [vdupq_n_f32(f32::MIN); 4];
        let (blocks, tail) = edges.as_chunks::<4>();
        for block in blocks {
            for i in 0..4 {
                let e = vld1q_f32(block[i].as_ptr());
                min[i] = vminq_f32(min[i], e);
                max[i] = vmaxq_f32(max[i], e);
            }
        }
        let mut low = vminq_f32(vminq_f32(min[0], min[1]), vminq_f32(min[2], min[3]));
        let mut high = vmaxq_f32(vmaxq_f32(max[0], max[1]), vmaxq_f32(max[2], max[3]));
        for edge in tail {
            let e = vld1q_f32(edge.as_ptr());
            low = vminq_f32(low, e);
            high = vmaxq_f32(high, e);
        }
        vst1_f32(lo.as_mut_ptr(), vmin_f32(vget_low_f32(low), vget_high_f32(low)));
        vst1_f32(hi.as_mut_ptr(), vmax_f32(vget_low_f32(high), vget_high_f32(high)));
    }
    if lo[0].is_nan() || lo[1].is_nan() {
        return edge_bounds_scalar(edges);
    }
    Rect::new(lo[0], lo[1], hi[0] - lo[0], hi[1] - lo[1])
}

#[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
use edge_bounds_scalar as edge_bounds;

fn edge_bounds_scalar(edges: &[[f32; 4]]) -> Rect {
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for e in edges {
        for (x, y) in [(e[0], e[1]), (e[2], e[3])] {
            (lo, hi) = ([lo[0].min(x), lo[1].min(y)], [hi[0].max(x), hi[1].max(y)]);
        }
    }
    Rect::new(lo[0], lo[1], hi[0] - lo[0], hi[1] - lo[1])
}

/// The quads of a polyline `h` points either side of `points`, joins mitered.
fn segments(points: &[Point], h: f32, tris: &mut Vec<Point>) {
    let normal = |a: Point, b: Point| {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len = (dx * dx + dy * dy).sqrt().max(1e-6);
        Point { x: -dy / len, y: dx / len }
    };
    let mut n_prev = normal(points[0], points[1]);
    let mut a = points[0];
    let mut oa = Point { x: n_prev.x * h, y: n_prev.y * h };
    tris.reserve((points.len() - 1) * 6);
    for i in 1..points.len() {
        let b = points[i];
        let n = if let Some(&c) = points.get(i + 1) {
            let (n0, n1) = (n_prev, normal(b, c));
            n_prev = n1;
            let m = Point { x: n0.x + n1.x, y: n0.y + n1.y };
            let len = (m.x * m.x + m.y * m.y).sqrt();
            if len < 1e-3 {
                n0
            } else {
                let m = Point { x: m.x / len, y: m.y / len };
                let k = 1.0 / (m.x * n0.x + m.y * n0.y).max(0.25);
                Point { x: m.x * k, y: m.y * k }
            }
        } else {
            n_prev
        };
        let ob = Point { x: n.x * h, y: n.y * h };
        let (a0, a1) = (Point { x: a.x + oa.x, y: a.y + oa.y }, Point { x: a.x - oa.x, y: a.y - oa.y });
        let (b0, b1) = (Point { x: b.x + ob.x, y: b.y + ob.y }, Point { x: b.x - ob.x, y: b.y - ob.y });
        tris.extend_from_slice(&[a0, b0, b1, a0, b1, a1]);
        (a, oa) = (b, ob);
    }
}

/// A half disc of radius `h` closing the line at `end`, bulging away from `toward`, in enough
/// pieces to stay within a quarter of a device pixel at `scale`.
fn cap(end: Point, toward: Point, h: f32, scale: f32, tris: &mut Vec<Point>) {
    let (dx, dy) = (end.x - toward.x, end.y - toward.y);
    let len = (dx * dx + dy * dy).sqrt().max(1e-6);
    let (d, n) = (Point { x: dx / len, y: dy / len }, Point { x: -dy / len, y: dx / len });
    let tolerance = 0.25 / scale.max(1.0);
    let piece = 2.0 * (1.0 - tolerance / h.max(tolerance)).clamp(-1.0, 1.0).acos();
    let pieces = (std::f32::consts::PI / piece.max(0.05)).ceil().clamp(2.0, 64.0) as usize;
    let at = |k: usize| {
        let a = std::f32::consts::PI * k as f32 / pieces as f32;
        let (c, s) = (a.cos(), a.sin());
        Point { x: end.x + h * (n.x * c + d.x * s), y: end.y + h * (n.y * c + d.y * s) }
    };
    tris.reserve(pieces * 3);
    let mut prev = at(0);
    for k in 0..pieces {
        let next = at(k + 1);
        tris.extend_from_slice(&[end, prev, next]);
        prev = next;
    }
}

/// Triangulates a simple polygon into a triangle list: a fan when it's convex, which covers it
/// exactly in one pass with nothing to keep, else ear clipping.
fn triangulate(points: &[Point], out: &mut Vec<Point>, idx: &mut Vec<u32>) {
    out.reserve((points.len() - 2) * 3);
    if convex(points) {
        out.extend(points[1..].array_windows().flat_map(|&[b, c]| [points[0], b, c]));
        return;
    }
    ear_clip(points, out, idx);
}

/// Whether `points` (three or more) go once round a convex polygon: every turn is the same way,
/// ignoring repeated and collinear points, and the outline heads left and right once each.
fn convex(points: &[Point]) -> bool {
    let (mut turned, mut flips) = (0.0f32, 0);
    let (mut first_dx, mut last_dx) = (0.0f32, 0.0f32);
    let [.., mut a, mut b] = *points else { return false };
    for &c in points {
        let turn = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
        if turn != 0.0 {
            if turned != 0.0 && (turn > 0.0) != (turned > 0.0) {
                return false;
            }
            turned = turn;
        }
        let dx = b.x - a.x;
        if dx != 0.0 {
            if last_dx == 0.0 {
                first_dx = dx;
            } else if (dx > 0.0) != (last_dx > 0.0) {
                flips += 1;
            }
            last_dx = dx;
        }
        (a, b) = (b, c);
    }
    if first_dx != 0.0 && (first_dx > 0.0) != (last_dx > 0.0) {
        flips += 1;
    }
    turned != 0.0 && flips <= 2
}

/// Ear-clipping triangulation of a simple polygon into a triangle list.
fn ear_clip(points: &[Point], out: &mut Vec<Point>, idx: &mut Vec<u32>) {
    let (mut lo, mut hi, mut a) = (points[0], points[0], points[0]);
    let mut area = 0.0;
    for &b in points[1..].iter().chain(&points[..1]) {
        area += a.x * b.y - b.x * a.y;
        lo = Point { x: lo.x.min(b.x), y: lo.y.min(b.y) };
        hi = Point { x: hi.x.max(b.x), y: hi.y.max(b.y) };
        a = b;
    }
    let ccw = area > 0.0;
    let span = (hi.x - lo.x).max(hi.y - lo.y);
    let slack = if area.is_finite() {
        ((2.0 * span) * (2.0 * span) * (8.0 * f32::EPSILON)).max(f32::MIN_POSITIVE)
    } else {
        f32::INFINITY
    };
    idx.clear();
    idx.extend(0..u32::try_from(points.len()).expect("Canvas::polygon: split polygons with more than u32::MAX vertices"));
    let cross = |a: Point, b: Point, c: Point| (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    let inside = |p: Point, a: Point, b: Point, c: Point| {
        let (d1, d2, d3) = (cross(a, b, p), cross(b, c, p), cross(c, a, p));
        let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
        let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
        !(neg && pos)
    };
    let mut guard = 0;
    while idx.len() > 3 && guard < points.len() * points.len() {
        guard += 1;
        let n = idx.len();
        let mut clipped = false;
        for i in 0..n {
            let (ia, ib, ic) = (idx[(i + n - 1) % n], idx[i], idx[(i + 1) % n]);
            let (a, b, c) = (points[ia as usize], points[ib as usize], points[ic as usize]);
            let turn = cross(a, b, c);
            if turn == 0.0 {
                idx.remove(i);
                clipped = true;
                break;
            }
            if (turn > 0.0) != ccw {
                continue;
            }
            let pad = if turn.abs() > slack { span * (slack / turn.abs()) } else { f32::INFINITY };
            let (x0, x1) = (a.x.min(b.x).min(c.x) - pad, a.x.max(b.x).max(c.x) + pad);
            let (y0, y1) = (a.y.min(b.y).min(c.y) - pad, a.y.max(b.y).max(c.y) + pad);
            if idx.iter().any(|&j| {
                let p = points[j as usize];
                let outside = (p.x < x0) | (p.x > x1) | (p.y < y0) | (p.y > y1);
                !outside && j != ia && j != ib && j != ic && p != a && p != b && p != c && inside(p, a, b, c)
            }) {
                continue;
            }
            out.extend_from_slice(&[a, b, c]);
            idx.remove(i);
            clipped = true;
            break;
        }
        if !clipped {
            break;
        }
    }
    if idx.len() == 3 {
        out.extend_from_slice(&[points[idx[0] as usize], points[idx[1] as usize], points[idx[2] as usize]]);
    }
}
