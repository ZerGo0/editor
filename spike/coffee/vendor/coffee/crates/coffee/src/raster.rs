//! Exact-area coverage for canvas shapes: edges in, one byte of coverage per pixel out.
//!
//! CoreGraphics anti-aliases by the area a shape covers in each pixel, not by samples, so a
//! rotated 1 pt line or a curve's edge has the same levels here as in AppKit's own drawing.
//! Each edge adds, for every pixel row it crosses, a few signed steps to a sparse difference
//! array (the pixels it covers to their left, and the share of its own pixel); a sweep along
//! each row adds the steps up and turns the running sum into coverage by the fill rule.
//! The work is proportional to the pixels along the edges plus the pixels written, so a
//! window-sized outline costs its perimeter and one memset, not its area.

/// How overlapping and nested contours fill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Rule {
    /// Inside wherever the contours wind round the point at all, in either direction.
    #[default]
    NonZero,
    /// Inside wherever a ray from the point crosses an odd number of edges.
    EvenOdd,
}

/// One step of the row's running sum, at pixel column `x`.
#[derive(Clone, Copy, Default)]
struct Step {
    x: usize,
    v: f32,
}

/// A range in the shared step buffer. Most rows need just the first eight slots.
#[derive(Clone, Copy, Default)]
struct Row {
    start: usize,
    len: usize,
    capacity: usize,
}

/// The scratch a rasterization needs, kept between shapes so steady state allocates nothing.
#[derive(Default)]
pub(crate) struct Rasterizer {
    steps: Vec<Step>,
    rows: Vec<Row>,
    used: usize,
    active: std::ops::Range<usize>,
}

impl Rasterizer {
    /// Writes the coverage of the closed contours `edges` (x0, y0, x1, y1 in pixels from the
    /// mask's top-left, either direction) into `out`, `w * h` bytes with rows `w` apart.
    /// Whatever is outside the mask is cut. An edge list that doesn't close up is filled as
    /// though it did, from its far end back to where the next edge starts.
    pub fn fill(&mut self, edges: &[[f32; 4]], rule: Rule, w: usize, h: usize, out: &mut [u8]) {
        assert!(out.len() >= w * h, "Rasterizer::fill: {} bytes is too few for {w}x{h}", out.len());
        if w == 0 || h == 0 {
            return;
        }
        let out = &mut out[..w * h];
        self.used = 0;
        self.active = h..0;
        if self.rows.len() < h {
            self.rows.resize(h, Row::default());
        }
        for e in edges {
            self.edge(*e, w, h);
        }
        let dense = self.active == (0..h) && edges.iter().all(|&[_, y0, _, y1]| {
            y0 == y1 || (y0.min(y1) <= 0.0 && y0.max(y1) >= h as f32)
        });
        let background = if dense { 255 } else { 0 };
        out.fill(background);
        self.sweep(rule, w, out, background);
    }

    /// Bucket steps directly as each edge arrives. Grow just the full rows at the tail of
    /// the buffer, rather than counting and scattering the entire edge list on every fill.
    fn append(&mut self, y: usize, count: usize) -> &mut [Step] {
        let row = &mut self.rows[y];
        let end = row.len + count;
        if end > row.capacity {
            let start = self.used;
            row.capacity = end.max(row.capacity * 2).max(8);
            self.used += row.capacity;
            if self.used > self.steps.len() {
                self.steps.resize(self.used.max(self.steps.len() * 2), Step::default());
            }
            if row.len == 0 {
                self.active.start = self.active.start.min(y);
                self.active.end = self.active.end.max(y + 1);
            } else {
                self.steps.copy_within(row.start..row.start + row.len, start);
            }
            row.start = start;
        }
        row.len = end;
        let at = row.start + end;
        &mut self.steps[at - count..at]
    }

    /// Adds one edge's steps.
    fn edge(&mut self, [x0, y0, x1, y1]: [f32; 4], w: usize, h: usize) {
        if y0 == y1 || !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
            return;
        }
        let (dir, (mut x0, mut y0), (mut x1, mut y1)) = if y0 < y1 { (1.0, (x0, y0), (x1, y1)) } else { (-1.0, (x1, y1), (x0, y0)) };
        let top = 0.0;
        let bottom = h as f32;
        if y1 <= top || y0 >= bottom {
            return;
        }
        let dxdy = (x1 - x0) / (y1 - y0);
        if y0 < top {
            x0 += (top - y0) * dxdy;
            y0 = top;
        }
        if y1 > bottom {
            x1 -= (y1 - bottom) * dxdy;
            y1 = bottom;
        }
        let mut x = x0;
        let first = y0 as usize;
        let last = (y1.ceil() as usize).min(h);
        for y in first..last {
            let ya = (y as f32).max(y0);
            let yb = ((y + 1) as f32).min(y1);
            let xnext = if yb >= y1 { x1 } else { x + dxdy * (yb - ya) };
            self.row(y, x, xnext, (yb - ya) * dir, w);
            x = xnext;
        }
    }

    /// Adds the steps of the part of an edge inside one pixel row, running from `xa` to `xb`
    /// across a height of `d` (signed), cut to the mask's width.
    fn row(&mut self, y: usize, xa: f32, xb: f32, d: f32, w: usize) {
        let (lo, hi) = if xa < xb { (xa, xb) } else { (xb, xa) };
        let width = w as f32;
        if lo >= width {
            return;
        }
        if hi <= 0.0 {
            self.append(y, 1)[0] = Step { x: 0, v: d };
            return;
        }
        if lo >= 0.0 && hi <= width {
            self.cells(y, lo, hi, d, w);
            return;
        }
        let share = |from: f32, to: f32| d * (to - from) / (hi - lo);
        if lo < 0.0 {
            self.append(y, 1)[0] = Step { x: 0, v: share(lo, 0.0) };
        }
        let (from, to) = (lo.max(0.0), hi.min(width));
        self.cells(y, from, to, share(from, to), w);
    }

    /// Steps for a piece of edge spanning `x0..x1` (inside the mask) across a height of `d`.
    fn cells(&mut self, y: usize, x0: f32, x1: f32, d: f32, w: usize) {
        let x = x0 as usize;
        let end = x1.ceil() as usize;

        if end <= x + 1 {
            let mid = 0.5 * (x0 + x1) - x as f32;
            let pair = [Step { x, v: d - d * mid }, Step { x: x + 1, v: d * mid }];
            if x + 1 < w {
                self.append(y, 2).copy_from_slice(&pair);
            } else {
                self.append(y, 1)[0] = pair[0];
            }
            return;
        }
        let s = 1.0 / (x1 - x0);
        let x0f = x0 - x as f32;
        let a0 = 0.5 * s * (1.0 - x0f) * (1.0 - x0f);
        let x1f = x1 - (end - 1) as f32;
        let am = 0.5 * s * x1f * x1f;
        let steps = self.append(y, (end + 1).min(w) - x);
        steps[0] = Step { x, v: d * a0 };
        if steps.len() == 1 {
            return;
        }
        if end == x + 2 {
            steps[1] = Step { x: x + 1, v: d * (1.0 - a0 - am) };
        } else {
            let a1 = s * (1.5 - x0f);
            steps[1] = Step { x: x + 1, v: d * (a1 - a0) };
            for (i, step) in steps[2..(end - 1).min(w) - x].iter_mut().enumerate() {
                *step = Step { x: x + 2 + i, v: d * s };
            }
            if end <= w {
                let a2 = a1 + (end - x - 3) as f32 * s;
                steps[end - x - 1] = Step { x: end - 1, v: d * (1.0 - a2 - am) };
            }
        }
        if end < w {
            steps[end - x] = Step { x: end, v: d * am };
        }
    }

    /// Turns the steps into coverage, returning each row's storage for the next shape.
    fn sweep(&mut self, rule: Rule, w: usize, out: &mut [u8], background: u8) {
        for y in self.active.clone() {
            let line = &mut out[y * w..(y + 1) * w];
            let Row { start, len, .. } = std::mem::take(&mut self.rows[y]);
            if len == 0 {
                if background != 0 {
                    line.fill(0);
                }
                continue;
            }
            let row = &mut self.steps[start..start + len];
            row.sort_unstable_by_key(|s| s.x);
            if background != 0 && row[0].x > 0 {
                line[..row[0].x].fill(0);
            }
            let mut sum = 0.0f32;
            for (i, step) in row.iter().enumerate() {
                sum += step.v;
                let x = step.x;
                let next = row.get(i + 1).map_or(w, |s| s.x);
                if x == next {
                    continue;
                }
                let level = coverage(sum, rule);
                if level == background {
                    continue;
                }
                if next == x + 1 {
                    line[x] = level;
                } else {
                    line[x..next].fill(level);
                }
            }
        }
    }
}

/// The byte for a running sum of `sum` under `rule`.
fn coverage(sum: f32, rule: Rule) -> u8 {
    let a = sum.abs();
    let c = match rule {
        Rule::NonZero => a.min(1.0),
        Rule::EvenOdd => {
            let t = if a < 2.0 { a } else { a % 2.0 };
            if t > 1.0 { 2.0 - t } else { t }
        }
    };
    (c * 255.0 + 0.5) as u8
}
