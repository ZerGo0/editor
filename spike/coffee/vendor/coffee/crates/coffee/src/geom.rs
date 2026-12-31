//! Points, sizes, and rects in logical points (f32).

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub const fn pt(x: f32, y: f32) -> Point {
    Point { x, y }
}

pub const fn size(w: f32, h: f32) -> Size {
    Size { w, h }
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.y >= self.y && p.x < self.x + self.w && p.y < self.y + self.h
    }

    pub fn intersect(&self, o: &Rect) -> Rect {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = (self.x + self.w).min(o.x + o.w);
        let b = (self.y + self.h).min(o.y + o.h);
        Rect { x, y, w: (r - x).max(0.0), h: (b - y).max(0.0) }
    }

    pub fn offset(&self, dx: f32, dy: f32) -> Rect {
        Rect { x: self.x + dx, y: self.y + dy, ..*self }
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }
}

/// Where a turned and scaled picture puts a point: `p` times `a + bi`, plus `x + yi`, as complex numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Zoom {
    pub a: f32,
    pub b: f32,
    pub x: f32,
    pub y: f32,
}

impl Default for Zoom {
    fn default() -> Zoom {
        Zoom::ONE
    }
}

impl Zoom {
    pub const ONE: Zoom = Zoom { a: 1.0, b: 0.0, x: 0.0, y: 0.0 };

    /// Scaling by `k` with `at` staying where it is.
    pub fn about(k: f32, at: Point) -> Zoom {
        Zoom { a: k, b: 0.0, x: at.x * (1.0 - k), y: at.y * (1.0 - k) }
    }

    /// Turning by `degrees`, clockwise, with `at` staying where it is.
    pub fn turn(degrees: f32, at: Point) -> Zoom {
        let (b, a) = degrees.to_radians().sin_cos();
        Zoom { a, b, x: at.x - (a * at.x - b * at.y), y: at.y - (b * at.x + a * at.y) }
    }

    /// `inner`, then this one: a scaled node inside a scaled node.
    pub fn after(&self, inner: Zoom) -> Zoom {
        let at = self.at(Point { x: inner.x, y: inner.y });
        Zoom { a: self.a * inner.a - self.b * inner.b, b: self.a * inner.b + self.b * inner.a, x: at.x, y: at.y }
    }

    pub fn at(&self, p: Point) -> Point {
        Point { x: self.a * p.x - self.b * p.y + self.x, y: self.b * p.x + self.a * p.y + self.y }
    }

    /// The box around where `r` lands.
    pub fn rect(&self, r: Rect) -> Rect {
        let at = self.at(Point { x: r.x, y: r.y });
        let (aw, bw, ah, bh) = (self.a * r.w, self.b * r.w, self.a * r.h, self.b * r.h);
        Rect::new(at.x + aw.min(0.0) + (-bh).min(0.0), at.y + bw.min(0.0) + ah.min(0.0), aw.abs() + bh.abs(), bw.abs() + ah.abs())
    }

    /// The point the picture puts at `p`.
    pub fn undo(&self, p: Point) -> Point {
        let (x, y, kk) = (p.x - self.x, p.y - self.y, (self.a * self.a + self.b * self.b).max(1e-6));
        Point { x: (self.a * x + self.b * y) / kk, y: (self.a * y - self.b * x) / kk }
    }

    /// The box around what the picture puts in `r`.
    pub fn undo_rect(&self, r: Rect) -> Rect {
        let kk = (self.a * self.a + self.b * self.b).max(1e-6);
        let back = Zoom { a: self.a / kk, b: -self.b / kk, x: 0.0, y: 0.0 };
        back.rect(r.offset(-self.x, -self.y))
    }
}

/// How far a window's content keeps clear of its edges: the Dynamic Island and status bar above,
/// the home indicator or software keyboard below, in points. Zero on macOS.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Insets {
    /// Covered above: the status bar and the Dynamic Island.
    pub top: f32,
    /// Covered on the right: the edge in landscape.
    pub right: f32,
    /// Covered below: the home indicator, or the software keyboard.
    pub bottom: f32,
    /// Covered on the left: the edge in landscape.
    pub left: f32,
}

impl Insets {
    /// No inset on any edge.
    pub const ZERO: Insets = Insets { top: 0.0, right: 0.0, bottom: 0.0, left: 0.0 };

    /// Whether every edge is flush: nothing is covered.
    pub fn is_empty(&self) -> bool {
        self.top <= 0.0 && self.right <= 0.0 && self.bottom <= 0.0 && self.left <= 0.0
    }
}
