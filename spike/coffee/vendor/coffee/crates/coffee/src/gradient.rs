//! Gradients: a ramp of colours along a line, round a point, or sweeping round it. The shader
//! (`gpu/shaders.metal`) works out the colour per pixel.
//!
//! Colours blend as straight (not premultiplied) sRGB components, the way CoreGraphics and
//! AppKit's `NSGradient` do, so a fade from red to clear stays red instead of going grey.

use crate::geom::Rect;
use crate::style::Color;

/// The most stops a gradient holds.
pub(crate) const MAX_STOPS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shape {
    Linear = 0,
    Radial = 1,
    Angular = 2,
}

/// A colour ramp for `Node::bg_gradient`, `Canvas::fill_gradient` and `Canvas::rect_gradient`. It
/// fills the box it's given: a node's, a rect's, or a path's bounds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gradient {
    pub(crate) shape: Shape,
    /// Linear: the direction in degrees, 0 toward the top and 90 toward the right, as in CSS.
    /// Angular: where the sweep starts, in degrees clockwise from the top.
    pub(crate) angle: f32,
    /// Where radial and angular gradients are centred, as fractions of the box.
    pub(crate) center: [f32; 2],
    stops: [Stop; MAX_STOPS],
    len: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Stop {
    at: f32,
    color: Color,
}

impl Gradient {
    /// A ramp along a line through the box's middle at `angle` degrees (0 toward the top, 90 toward
    /// the right, as CSS's `linear-gradient`), long enough that the corners take the first and last
    /// stops. `stops` are `(position, color)` with positions 0 to 1, 1 to 8 of them; one that comes
    /// before the one ahead of it is moved up to it. Before the first and after the last, the colour holds.
    pub fn linear(angle: f32, stops: &[(f32, Color)]) -> Gradient {
        Gradient::new(Shape::Linear, angle, stops)
    }

    /// A ramp outward from the middle of the box, reaching its farthest corner at 1 (an ellipse, as
    /// CSS's `radial-gradient`). `.center(x, y)` moves the middle.
    pub fn radial(stops: &[(f32, Color)]) -> Gradient {
        Gradient::new(Shape::Radial, 0.0, stops)
    }

    /// A ramp sweeping clockwise round the middle of the box from `from` degrees (0 is the top), once
    /// round at 1, as CSS's `conic-gradient`. `.center(x, y)` moves the middle.
    pub fn angular(from: f32, stops: &[(f32, Color)]) -> Gradient {
        Gradient::new(Shape::Angular, from, stops)
    }

    /// Centres a radial or angular gradient at (`x`, `y`), fractions of the box from its top-left.
    pub fn center(mut self, x: f32, y: f32) -> Gradient {
        assert!(x.is_finite() && y.is_finite(), "Gradient::center({x}, {y}): fractions of the box, such as 0.5, 0.5");
        self.center = [x, y];
        self
    }

    /// Every stop's alpha multiplied by `a`.
    pub fn alpha(mut self, a: f32) -> Gradient {
        for s in &mut self.stops[..self.len as usize] {
            s.color = s.color.alpha(a);
        }
        self
    }

    fn new(shape: Shape, angle: f32, stops: &[(f32, Color)]) -> Gradient {
        assert!(
            (1..=MAX_STOPS).contains(&stops.len()) && angle.is_finite() && stops.iter().all(|s| s.0.is_finite()),
            "Gradient takes 1 to {MAX_STOPS} stops of (position 0..1, color) and a finite angle; got {} stops, angle {angle}. For a longer ramp, draw it into an image(&Pixels)",
            stops.len()
        );
        let mut out = [Stop { at: 0.0, color: Color::TRANSPARENT }; MAX_STOPS];
        let mut last = f32::MIN;
        for (o, &(at, color)) in out.iter_mut().zip(stops) {
            last = last.max(at.clamp(0.0, 1.0));
            *o = Stop { at: last, color };
        }
        Gradient { shape, angle, center: [0.5, 0.5], stops: out, len: stops.len() as u8 }
    }

    /// The stops as the shader wants them: straight RGBA each, and positions, padded by repeating the last.
    pub(crate) fn packed(&self) -> ([[f32; 4]; MAX_STOPS], [f32; MAX_STOPS], u32) {
        let rgba = |c: Color| [c.r, c.g, c.b, c.a];
        let len = self.len as usize;
        let mut colors = [rgba(self.stops[len - 1].color); MAX_STOPS];
        let mut at = [1.0; MAX_STOPS];
        for (i, s) in self.stops[..len].iter().enumerate() {
            (colors[i], at[i]) = (rgba(s.color), s.at);
        }
        (colors, at, self.len as u32)
    }
}

/// A gradient and the box it spans, as the scene holds them: `Quad`s and `Shape`s name one by
/// its index plus one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fill {
    pub gradient: Gradient,
    pub bounds: Rect,
}
