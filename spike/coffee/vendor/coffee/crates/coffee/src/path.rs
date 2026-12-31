//! Vector paths for `canvas`: lines, curves and arcs, and the two things done with them,
//! filling and stroking. Both end as closed contours of straight edges, which `raster` turns
//! into coverage. Curves are flattened to within a fraction of a device pixel, and a stroke is
//! the outline of the line's body, its joins and its caps, filled with the non-zero rule.

use crate::geom::{pt, Point, Rect};
use crate::node::Points;

/// The continuous corner in units of the radius, the corner at the origin and the edges along the axes: the cubics
/// (0, k0) (0, k1) (0, k2) (k4, k3), then (k4, k3) (k6, k5) (k5, k6) (k3, k4), then the first one mirrored.
pub(crate) const CONTINUOUS_K: [f32; 7] = [1.528_664_8, 1.088_493_2, 0.868_406_9, 0.631_494, 0.074_911, 0.372_823_9, 0.169_059_56];
/// What a continuous rounded rectangle does where an edge is too short for the full reach: the first cubic's two controls are held at a reach of one radius.
pub(crate) const CONTINUOUS_EDGE: [f32; 2] = [0.96, 0.82];

/// The three cubics of a continuous corner of `radius` on a `w` x `h` box, in points with the corner at the origin and the edges along the axes, from the vertical edge to the horizontal one. An edge is reached up to
/// `CONTINUOUS_K[0]` radii along it but no further than half of it; where that cuts the reach, the controls on the edge move from `CONTINUOUS_EDGE` toward the full curve's as the reach grows.
pub(crate) fn continuous_corner(w: f32, h: f32, radius: f32) -> [[(f32, f32); 4]; 3] {
    let k = CONTINUOUS_K;
    let controls = |half: f32| {
        let t = (half / radius).min(k[0]);
        let u = (t - 1.0) / (k[0] - 1.0);
        [t, CONTINUOUS_EDGE[0] + u * (k[1] - CONTINUOUS_EDGE[0]), CONTINUOUS_EDGE[1] + u * (k[2] - CONTINUOUS_EDGE[1])]
    };
    let (v, h) = (controls(h / 2.0), controls(w / 2.0));
    [
        [(0.0, v[0]), (0.0, v[1]), (0.0, v[2]), (k[4], k[3])],
        [(k[4], k[3]), (k[6], k[5]), (k[5], k[6]), (k[3], k[4])],
        [(k[3], k[4]), (h[2], 0.0), (h[1], 0.0), (h[0], 0.0)],
    ]
    .map(|cubic| cubic.map(|(x, y)| (x * radius, y * radius)))
}

/// A shape outline made of subpaths, each a run of lines, curves and arcs. Fill it with
/// `Canvas::fill`, draw its outline with `Canvas::stroke`. Keep one and `clear` it to reuse its memory.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path {
    segs: Vec<Seg>,
    /// Where the current subpath began, and where the pen is.
    start: Point,
    pen: Point,
    /// A `move_to` has set the pen down.
    has_pen: bool,
    /// The last segment didn't close its subpath.
    open: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Seg {
    Move(Point),
    Line(Point),
    Quad(Point, Point),
    Cubic(Point, Point, Point),
    Close,
}

fn finite(who: &str, ps: &[Point]) {
    assert!(ps.iter().all(|p| p.x.is_finite() && p.y.is_finite()), "Path::{who}({ps:?}): coordinates must be finite numbers");
}

impl Path {
    /// An empty path.
    pub fn new() -> Path {
        Path::default()
    }

    /// Forgets every segment, keeping the memory.
    pub fn clear(&mut self) {
        self.segs.clear();
        (self.has_pen, self.open) = (false, false);
    }

    /// Whether nothing has been added.
    pub fn is_empty(&self) -> bool {
        self.segs.is_empty()
    }

    /// Starts a new subpath at `p`.
    pub fn move_to(&mut self, p: Point) -> &mut Path {
        finite("move_to", &[p]);
        self.segs.push(Seg::Move(p));
        (self.start, self.pen, self.has_pen, self.open) = (p, p, true, true);
        self
    }

    /// A straight line from the pen to `p`.
    pub fn line_to(&mut self, p: Point) -> &mut Path {
        finite("line_to", &[p]);
        self.draw_from_pen("line_to");
        self.segs.push(Seg::Line(p));
        self.pen = p;
        self
    }

    /// A quadratic curve from the pen to `to`, bending toward `ctrl`.
    pub fn quad_to(&mut self, ctrl: Point, to: Point) -> &mut Path {
        finite("quad_to", &[ctrl, to]);
        self.draw_from_pen("quad_to");
        self.segs.push(Seg::Quad(ctrl, to));
        self.pen = to;
        self
    }

    /// A cubic curve from the pen to `to`, leaving toward `c1` and arriving from `c2`.
    pub fn cubic_to(&mut self, c1: Point, c2: Point, to: Point) -> &mut Path {
        finite("cubic_to", &[c1, c2, to]);
        self.draw_from_pen("cubic_to");
        self.segs.push(Seg::Cubic(c1, c2, to));
        self.pen = to;
        self
    }

    /// A circular arc of `radius` round `center`, from angle `start` through `sweep`, both in
    /// radians with 0 pointing right and positive turning clockwise on screen. A line joins the
    /// pen to the arc's start; with no pen, the arc starts the subpath.
    pub fn arc(&mut self, center: Point, radius: f32, start: f32, sweep: f32) -> &mut Path {
        finite("arc", &[center]);
        assert!(
            radius >= 0.0 && radius.is_finite() && start.is_finite() && sweep.is_finite(),
            "Path::arc(radius {radius}, start {start}, sweep {sweep}): the radius can't be negative, and angles are finite radians"
        );
        let pieces = ((sweep.abs() / std::f32::consts::FRAC_PI_4).ceil() as usize).clamp(1, 512);
        self.segs.reserve(pieces + 1 + usize::from(self.has_pen && !self.open));
        let step = sweep / pieces as f32;
        let k = 4.0 / 3.0 * (step / 4.0).tan() * radius;
        let on = |a: f32| {
            let (s, c) = a.sin_cos();
            (pt(center.x + radius * c, center.y + radius * s), pt(k * s, k * c))
        };
        let (mut p, mut tangent) = on(start);
        if self.has_pen {
            self.line_to(p);
        } else {
            self.move_to(p);
        }
        for i in 1..=pieces {
            let (next, t) = on(start + step * i as f32);
            self.cubic_to(pt(p.x - tangent.x, p.y + tangent.y), pt(next.x + t.x, next.y - t.y), next);
            (p, tangent) = (next, t);
        }
        self
    }

    /// A closed rectangle subpath whose corners are the continuous curve of `radius`, the shape `Curve::Continuous`
    /// boxes draw, clockwise from the left edge of the top left corner. A radius over half the short side is cut to it.
    /// Fill or stroke it like any path; a stroke's two edges are true offsets of the outline.
    pub fn continuous_rounded_rect(&mut self, r: Rect, radius: f32) -> &mut Path {
        assert!(radius >= 0.0 && radius.is_finite(), "Path::continuous_rounded_rect(radius {radius}): the radius can't be negative, and must be a finite number");
        finite("continuous_rounded_rect", &[pt(r.x, r.y), pt(r.x + r.w, r.y + r.h)]);
        let radius = radius.min(r.w.min(r.h) / 2.0);
        if radius == 0.0 {
            return self.move_to(pt(r.x, r.y)).line_to(pt(r.x + r.w, r.y)).line_to(pt(r.x + r.w, r.y + r.h)).line_to(pt(r.x, r.y + r.h)).close();
        }
        self.segs.reserve(4 * 4 + 1);
        let corner = continuous_corner(r.w, r.h, radius);
        let corners = [(r.x, r.y, 1.0, 1.0, false), (r.x + r.w, r.y, -1.0, 1.0, true), (r.x + r.w, r.y + r.h, -1.0, -1.0, false), (r.x, r.y + r.h, 1.0, -1.0, true)];
        for (i, (x, y, dx, dy, reversed)) in corners.into_iter().enumerate() {
            let at = |p: (f32, f32)| pt(x + dx * p.0, y + dy * p.1);
            if reversed {
                self.line_to(at(corner[2][3]));
                for c in corner.iter().rev() {
                    self.cubic_to(at(c[2]), at(c[1]), at(c[0]));
                }
            } else {
                let start = at(corner[0][0]);
                if i == 0 {
                    self.move_to(start);
                } else {
                    self.line_to(start);
                }
                for c in &corner {
                    self.cubic_to(at(c[1]), at(c[2]), at(c[3]));
                }
            }
        }
        self.close()
    }

    /// Ends the subpath with a line back to where it began. Drawing on goes on from there.
    pub fn close(&mut self) -> &mut Path {
        if self.open {
            self.segs.push(Seg::Close);
            (self.pen, self.open) = (self.start, false);
        }
        self
    }

    /// Checks there is a pen to draw from, and after a `close` starts a subpath where it began.
    fn draw_from_pen(&mut self, who: &str) {
        assert!(self.has_pen, "Path::{who}: there is no pen yet; start the path with move_to");
        if !self.open {
            self.segs.push(Seg::Move(self.start));
            self.open = true;
        }
    }
}

/// How a stroke ends at the end of an open line or dash.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cap {
    /// Square off at the end point.
    #[default]
    Butt,
    /// A half circle past the end point.
    Round,
    /// A half width of extra length, squared off.
    Square,
}

/// How a stroke turns a corner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Join {
    /// Extend the edges to a point, unless it would stick out past the miter limit.
    #[default]
    Miter,
    /// Round the corner off with a circular arc.
    Round,
    /// Cut the corner off flat.
    Bevel,
}

/// The longest dash pattern a `Stroke` holds.
const MAX_DASH: usize = 8;

/// How `Canvas::stroke_with` draws a path's outline: width, ends, corners and dashes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stroke {
    width: f32,
    cap: Cap,
    join: Join,
    miter_limit: f32,
    dash: [f32; MAX_DASH],
    dashes: u8,
    phase: f32,
}

impl Stroke {
    /// A solid line `width` points thick, with butt ends and mitered corners.
    pub fn new(width: impl Points) -> Stroke {
        let width = width.points();
        assert!(width >= 0.0 && width.is_finite(), "Stroke::new({width}): a width is points, 0 or more");
        Stroke { width, cap: Cap::Butt, join: Join::Miter, miter_limit: 10.0, dash: [0.0; MAX_DASH], dashes: 0, phase: 0.0 }
    }

    /// How the line's ends look.
    pub fn cap(mut self, cap: Cap) -> Stroke {
        self.cap = cap;
        self
    }

    /// How its corners look.
    pub fn join(mut self, join: Join) -> Stroke {
        self.join = join;
        self
    }

    /// How far a miter may reach, in line widths, before the corner is cut flat (default 10).
    pub fn miter_limit(mut self, limit: f32) -> Stroke {
        assert!(limit >= 1.0, "Stroke::miter_limit({limit}): a limit is a number of line widths, at least 1");
        self.miter_limit = limit;
        self
    }

    /// Alternating dash and gap lengths in points, starting `phase` points into the pattern. An
    /// odd count repeats, so `&[3.0]` is 3 on and 3 off.
    pub fn dash(mut self, lengths: &[f32], phase: f32) -> Stroke {
        assert!(
            lengths.len() <= MAX_DASH && lengths.iter().all(|l| *l >= 0.0 && l.is_finite()) && lengths.iter().sum::<f32>() > 0.01 && phase.is_finite(),
            "Stroke::dash({lengths:?}, {phase}): up to {MAX_DASH} lengths of 0 or more that add up to more than 0.01 pt, and a finite phase"
        );
        self.dash[..lengths.len()].copy_from_slice(lengths);
        (self.dashes, self.phase) = (lengths.len() as u8, phase);
        self
    }
}

/// A path's points, flattened: every curve cut into lines, subpath by subpath.
#[derive(Default)]
pub(crate) struct Flat {
    pub pts: Vec<Vertex>,
    pub subs: Vec<Sub>,
}

/// A vertex of a flattened subpath. `smooth` marks one inside a curve, where the line turns by
/// only a little and joins needn't be anything but the plain meeting of the sides.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Vertex {
    pub p: Point,
    pub smooth: bool,
}

/// `pts[start..end]` of a `Flat`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Sub {
    pub start: usize,
    pub end: usize,
    pub closed: bool,
}

impl Flat {
    fn clear(&mut self) {
        self.pts.clear();
        self.subs.clear();
    }

    fn push(&mut self, p: Point, smooth: bool) {
        self.pts.push(Vertex { p, smooth });
    }

    /// Evaluate four samples at once, keeping the scalar order of operations (no fused
    /// multiply-add or reciprocal, either can move the final coverage by a byte).
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    fn curve<const N: usize>(&mut self, n: usize, points: [Point; N]) {
        use std::arch::aarch64::{vaddq_f32 as add, vdivq_f32, vdupq_n_f32, vld1q_f32, vmulq_f32 as mul, vmulq_n_f32 as scale, vst1q_f32, vsubq_f32};
        let end = self.pts.len() + n;
        self.pts.reserve(n.next_multiple_of(4));
        let indices = [1.0, 2.0, 3.0, 4.0];
        for i in (0..n).step_by(4) {
            // SAFETY: NEON is enabled and every load and store is a whole four-f32 array.
            let (x, y) = unsafe {
                let j = add(vld1q_f32(indices.as_ptr()), vdupq_n_f32(i as f32));
                let t = vdivq_f32(j, vdupq_n_f32(n as f32));
                let u = vsubq_f32(vdupq_n_f32(1.0), t);
                let (uu, tt) = (mul(u, u), mul(t, t));
                let axis = |p: [f32; N]| {
                    let v = if N == 3 {
                        let w1 = mul(scale(u, 2.0), t);
                        add(add(scale(uu, p[0]), scale(w1, p[1])), scale(tt, p[2]))
                    } else {
                        let u3 = scale(u, 3.0);
                        let (w0, w1, w2, w3) = (mul(uu, u), mul(mul(u3, u), t), mul(mul(u3, t), t), mul(tt, t));
                        let first = add(scale(w0, p[0]), scale(w1, p[1]));
                        add(add(first, scale(w2, p[2])), scale(w3, p[3]))
                    };
                    let mut values = [0.0; 4];
                    vst1q_f32(values.as_mut_ptr(), v);
                    values
                };
                (axis(points.map(|p| p.x)), axis(points.map(|p| p.y)))
            };
            self.pts.extend_from_slice(&[0, 1, 2, 3].map(|j| Vertex { p: pt(x[j], y[j]), smooth: true }));
        }
        self.pts.truncate(end);
        self.pts[end - 1].smooth = false;
    }

    #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
    fn curve<const N: usize>(&mut self, n: usize, points: [Point; N]) {
        self.curve_scalar(n, points);
    }

    #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
    fn curve_scalar<const N: usize>(&mut self, n: usize, points: [Point; N]) {
        self.pts.extend((0..n).map(|i| {
            let t = (i + 1) as f32 / n as f32;
            let u = 1.0 - t;
            let axis = |p: [f32; N]| {
                if N == 3 {
                    u * u * p[0] + 2.0 * u * t * p[1] + t * t * p[2]
                } else {
                    u * u * u * p[0] + 3.0 * u * u * t * p[1] + 3.0 * u * t * t * p[2] + t * t * t * p[3]
                }
            };
            Vertex { p: pt(axis(points.map(|p| p.x)), axis(points.map(|p| p.y))), smooth: i + 1 < n }
        }));
    }

    fn end_sub(&mut self, start: usize, closed: bool) {
        if self.pts.len() > start + 1 || closed {
            self.subs.push(Sub { start, end: self.pts.len(), closed });
        } else {
            self.pts.truncate(start);
        }
    }
}

impl Path {
    /// Cuts every curve into lines that stay within `tolerance` points of it.
    pub(crate) fn flatten(&self, tolerance: f32, out: &mut Flat) {
        out.clear();
        let mut start = 0;
        let mut pen = Point::default();
        let mut began = false;
        for seg in &self.segs {
            match *seg {
                Seg::Move(p) => {
                    if began {
                        out.end_sub(start, false);
                    }
                    (start, pen, began) = (out.pts.len(), p, true);
                    out.push(p, false);
                }
                Seg::Line(p) => {
                    out.push(p, false);
                    pen = p;
                }
                Seg::Quad(c, p) => {
                    let dd = ((pen.x - 2.0 * c.x + p.x).hypot(pen.y - 2.0 * c.y + p.y)).max(0.0);
                    let n = ((dd / (4.0 * tolerance)).sqrt().ceil() as usize).clamp(1, 1024);
                    out.curve(n, [pen, c, p]);
                    pen = p;
                }
                Seg::Cubic(c1, c2, p) => {
                    let a = (pen.x - 2.0 * c1.x + c2.x).hypot(pen.y - 2.0 * c1.y + c2.y);
                    let b = (c1.x - 2.0 * c2.x + p.x).hypot(c1.y - 2.0 * c2.y + p.y);
                    let n = ((0.75 * a.max(b) / tolerance).sqrt().ceil() as usize).clamp(1, 1024);
                    out.curve(n, [pen, c1, c2, p]);
                    pen = p;
                }
                Seg::Close => {
                    out.end_sub(start, true);
                    began = false;
                }
            }
        }
        if began {
            out.end_sub(start, false);
        }
    }
}

/// Appends a closed contour, walking adjacent points without a modulo per edge.
fn contour_edges(mut points: impl ExactSizeIterator<Item = Point>, edges: &mut Vec<[f32; 4]>) {
    edges.reserve(points.len());
    if let Some(first) = points.next() {
        let mut a = first;
        edges.extend(points.map(|b| {
            let edge = [a.x, a.y, b.x, b.y];
            a = b;
            edge
        }));
        edges.push([a.x, a.y, first.x, first.y]);
    }
}

/// Appends the edges of `flat` as filled: each subpath closed with a line back to its start.
pub(crate) fn fill_edges(flat: &Flat, edges: &mut Vec<[f32; 4]>) {
    for s in &flat.subs {
        contour_edges(flat.pts[s.start..s.end].iter().map(|v| v.p), edges);
    }
}

/// What the stroker needs between calls, kept so steady state allocates nothing.
#[derive(Default)]
pub(crate) struct StrokeScratch {
    line: Vec<Vertex>,
    dash: Vec<Vertex>,
    contour: Vec<Point>,
    cap: Vec<V2>,
}

/// Appends the edges of the stroke of `flat`, a union of contours to fill with the non-zero rule.
/// `tolerance` is how far round joins, caps and dashes' arcs may stray from the circle.
pub(crate) fn stroke_edges(flat: &Flat, stroke: &Stroke, tolerance: f32, scratch: &mut StrokeScratch, edges: &mut Vec<[f32; 4]>) {
    let StrokeScratch { line, dash, contour, cap } = scratch;
    let mut st = Stroker { h: stroke.width / 2.0, stroke, tolerance, cap: &[] };
    if stroke.cap == Cap::Round {
        let steps = (std::f32::consts::PI / st.arc_step()).ceil().max(2.0) as usize;
        if cap.len() != steps - 1 {
            cap.clear();
            cap.extend((1..steps).map(|i| (-std::f32::consts::PI * i as f32 / steps as f32).sin_cos()));
        }
        st.cap = cap;
    }
    for s in &flat.subs {
        dedupe(&flat.pts[s.start..s.end], line);
        let closed = s.closed && line.len() > 2;
        if line.len() == 1 {
            st.dot(line[0].p, contour, edges);
        } else if stroke.dashes == 0 || st.too_fine(line, closed) {
            st.polyline(line, closed, contour, edges);
        } else {
            st.dashed(line, closed, dash, &mut |piece| {
                dedupe_in_place(piece);
                if piece.len() == 1 { st.dot(piece[0].p, contour, edges) } else { st.polyline(piece, false, contour, edges) }
            });
        }
    }
}

/// `pts` without the repeats: a vertex on top of the last adds nothing but a direction of zero.
fn dedupe(pts: &[Vertex], out: &mut Vec<Vertex>) {
    out.clear();
    out.extend_from_slice(pts);
    dedupe_in_place(out);
    if out.len() > 2 && same(out[0].p, out[out.len() - 1].p) {
        out.pop();
    }
}

fn dedupe_in_place(pts: &mut Vec<Vertex>) {
    pts.dedup_by(|b, a| {
        let same = same(a.p, b.p);
        if same {
            a.smooth &= b.smooth;
        }
        same
    });
}

fn same(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() < 1e-5 && (a.y - b.y).abs() < 1e-5
}

struct Stroker<'a> {
    h: f32,
    stroke: &'a Stroke,
    tolerance: f32,
    cap: &'a [V2],
}

type V2 = (f32, f32);

/// Unit direction and length, shared by the joins at either end of this segment.
fn segment(a: Point, b: Point) -> (V2, f32) {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len = dx.hypot(dy);
    let divisor = len.max(1e-12);
    ((dx / divisor, dy / divisor), len)
}

/// `v` turned by a sine/cosine pair.
fn rotate(v: V2, (s, c): V2) -> V2 {
    (v.0 * c - v.1 * s, v.0 * s + v.1 * c)
}

impl Stroker<'_> {
    /// The turn between arc points that keeps a circle of the half width within `tolerance`.
    fn arc_step(&self) -> f32 {
        if self.h <= self.tolerance {
            return std::f32::consts::FRAC_PI_2;
        }
        (2.0 * (1.0 - self.tolerance / self.h).acos()).clamp(0.02, std::f32::consts::FRAC_PI_2)
    }

    /// Adds the closed contour in `contour` to `edges` and empties it.
    fn finish(contour: &mut Vec<Point>, edges: &mut Vec<[f32; 4]>) {
        contour_edges(contour.iter().copied(), edges);
        contour.clear();
    }

    /// A stroke of no length: a disc under a round cap, a square under a square one.
    fn dot(&self, p: Point, contour: &mut Vec<Point>, edges: &mut Vec<[f32; 4]>) {
        let h = self.h;
        match self.stroke.cap {
            Cap::Butt => return,
            Cap::Square => contour.extend([(-h, -h), (h, -h), (h, h), (-h, h)].map(|(x, y)| Point { x: p.x + x, y: p.y + y })),
            Cap::Round => {
                let n = (std::f32::consts::TAU / self.arc_step()).ceil() as usize;
                contour.extend((0..n).map(|i| {
                    let a = std::f32::consts::TAU * i as f32 / n as f32;
                    Point { x: p.x + h * a.cos(), y: p.y + h * a.sin() }
                }));
            }
        }
        Self::finish(contour, edges);
    }

    /// The outline of a line through `pts` (two or more distinct points), as one contour if it's
    /// open and two if it's closed.
    fn polyline(&self, pts: &[Vertex], closed: bool, contour: &mut Vec<Point>, edges: &mut Vec<[f32; 4]>) {
        if !closed && !self.cap.is_empty() {
            contour.reserve(2 * (pts.len() + self.cap.len()));
        }
        self.side(pts, false, closed, contour);
        if closed {
            Self::finish(contour, edges);
        }
        self.side(pts, true, closed, contour);
        Self::finish(contour, edges);
    }

    /// Adds the points of the left side of the line through `pts` (or of the way back if
    /// `back`), including the cap at its end. A closed line has no ends, only joins.
    fn side(&self, pts: &[Vertex], back: bool, closed: bool, out: &mut Vec<Point>) {
        let n = pts.len();
        let at = |i: usize| if back { pts[n - 1 - i] } else { pts[i] };
        let off = |p: Point, d: V2| Point { x: p.x - d.1 * self.h, y: p.y + d.0 * self.h };
        let first = at(0);
        let last = at(n - 1);
        let mut prev = segment(first.p, at(1).p);
        let seam = closed.then(|| segment(last.p, first.p));
        if let Some(seam) = seam {
            self.join(first, seam, prev, out);
        } else {
            out.push(off(first.p, prev.0));
        }
        for i in 1..n - 1 {
            let v = at(i);
            let next = segment(v.p, at(i + 1).p);
            self.join(v, prev, next, out);
            prev = next;
        }
        if let Some(seam) = seam {
            self.join(last, prev, seam, out);
        } else {
            out.push(off(last.p, prev.0));
            self.cap(last.p, prev.0, out);
        }
    }

    /// Adds what turns the left side from running along `a` to running along `b` at vertex `v`,
    /// each a direction and the length of the segment it runs for.
    fn join(&self, v: Vertex, (a, la): (V2, f32), (b, lb): (V2, f32), out: &mut Vec<Point>) {
        let h = self.h;
        let (na, nb) = ((-a.1, a.0), (-b.1, b.0));
        let (cross, dot) = (a.0 * b.1 - a.1 * b.0, a.0 * b.0 + a.1 * b.1);
        let at = |n: V2| Point { x: v.p.x + n.0 * h, y: v.p.y + n.1 * h };
        let meet = || {
            let k = 1.0 + dot;
            Point { x: v.p.x + (na.0 + nb.0) * h / k, y: v.p.y + (na.1 + nb.1) * h / k }
        };
        if dot > 0.0 && (v.smooth || cross.abs() < 1e-6) {
            out.push(meet());
        } else if cross >= 0.0 {
            if dot > -0.99 && h * cross / (1.0 + dot) <= la.min(lb) {
                out.push(meet());
            } else {
                out.extend([at(na), v.p, at(nb)]);
            }
        } else {
            match self.stroke.join {
                Join::Bevel => out.extend([at(na), at(nb)]),
                Join::Miter => {
                    let k = 1.0 + dot;
                    if k > 1e-6 && (2.0 / k).sqrt() <= self.stroke.miter_limit {
                        out.extend([at(na), meet(), at(nb)]);
                    } else {
                        out.extend([at(na), at(nb)]);
                    }
                }
                Join::Round => {
                    let turn = cross.atan2(dot);
                    let n = (turn.abs() / self.arc_step()).ceil().max(1.0) as usize;
                    out.push(at(na));
                    out.extend((1..n).map(|i| at(rotate(na, (turn * i as f32 / n as f32).sin_cos()))));
                    out.push(at(nb));
                }
            }
        }
    }

    /// Adds the cap that carries the left side round the end `e` of a line running along `d` to
    /// the right side.
    fn cap(&self, e: Point, d: V2, out: &mut Vec<Point>) {
        let h = self.h;
        let n = (-d.1, d.0);
        match self.stroke.cap {
            Cap::Butt => {}
            Cap::Square => out.extend([
                Point { x: e.x + (n.0 + d.0) * h, y: e.y + (n.1 + d.1) * h },
                Point { x: e.x + (d.0 - n.0) * h, y: e.y + (d.1 - n.1) * h },
            ]),
            Cap::Round => {
                out.extend(self.cap.iter().map(|&rotation| {
                    let v = rotate(n, rotation);
                    Point { x: e.x + v.0 * h, y: e.y + v.1 * h }
                }));
            }
        }
    }

    /// The pattern as alternating dash and gap lengths, an odd count doubled, and its period.
    fn pattern(&self) -> ([f32; 2 * MAX_DASH], usize, f32) {
        let s = self.stroke;
        let mut pattern = [0.0f32; 2 * MAX_DASH];
        let count = if s.dashes % 2 == 1 { 2 * s.dashes as usize } else { s.dashes as usize };
        for (i, p) in pattern[..count].iter_mut().enumerate() {
            *p = s.dash[i % s.dashes as usize];
        }
        (pattern, count, pattern[..count].iter().sum())
    }

    /// Whether dashing this line would make more than 100,000 of them: finer than a pixel along a
    /// path this long, that is a solid line.
    fn too_fine(&self, pts: &[Vertex], closed: bool) -> bool {
        let (_, count, period) = self.pattern();
        let n = pts.len();
        let segments = if closed { n } else { n - 1 };
        let total: f32 = (0..segments).map(|i| (pts[(i + 1) % n].p.x - pts[i].p.x).hypot(pts[(i + 1) % n].p.y - pts[i].p.y)).sum();
        total / period * count as f32 > 100_000.0
    }

    /// Cuts the line through `pts` into the dashes of the stroke's pattern and hands each to
    /// `emit`, which may change it.
    fn dashed(&self, pts: &[Vertex], closed: bool, dash: &mut Vec<Vertex>, emit: &mut dyn FnMut(&mut Vec<Vertex>)) {
        let (pattern, count, period) = self.pattern();
        let mut at = self.stroke.phase.rem_euclid(period);
        let mut index = 0;
        while at > pattern[index] {
            at -= pattern[index];
            index = (index + 1) % count;
        }
        let mut left = pattern[index] - at;
        dash.clear();
        if index % 2 == 0 {
            dash.push(pts[0]);
        }
        let n = pts.len();
        let segments = if closed { n } else { n - 1 };
        for i in 0..segments {
            let (a, b) = (pts[i].p, pts[(i + 1) % n]);
            let (d, len) = segment(a, b.p);
            let mut pos = 0.0;
            while left < len - pos {
                pos += left;
                dash.push(Vertex { p: Point { x: a.x + d.0 * pos, y: a.y + d.1 * pos }, smooth: false });
                if index % 2 == 0 {
                    emit(dash);
                    dash.clear();
                }
                index = (index + 1) % count;
                left = pattern[index];
            }
            left -= len - pos;
            if index % 2 == 0 {
                dash.push(b);
            }
        }
        if index % 2 == 0 && dash.len() > 1 {
            emit(dash);
        }
    }
}
