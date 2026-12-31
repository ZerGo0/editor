//! Which pixels of its texture a `Pixels` shows, natively and in the browser. That is all of them unless the
//! feature `gpu-textures` is on: without it `View` is empty, `part()` is a constant, and no code is left of it.

use super::Pixels;
use crate::geom::Rect;

/// The rect of the texture a `Pixels::part` is, and the size it says it has (`Pixels::sized`).
#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(not(feature = "gpu-textures"), allow(dead_code, reason = "nothing makes a part"))]
pub(super) struct Part {
    rect: [u32; 4],
    size: [u32; 2],
}

#[cfg(feature = "gpu-textures")]
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct View(Option<Part>);

#[cfg(not(feature = "gpu-textures"))]
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct View;

#[cfg(not(feature = "gpu-textures"))]
const _: () = assert!(size_of::<Pixels>() == size_of::<usize>());

impl View {
    #[cfg(feature = "gpu-textures")]
    pub fn part(&self) -> Option<&Part> {
        self.0.as_ref()
    }

    #[cfg(not(feature = "gpu-textures"))]
    pub fn part(&self) -> Option<&Part> {
        None
    }
}

impl Pixels {
    /// Width and height in pixels, as `sized` says if it was asked.
    #[inline]
    pub(super) fn size(&self) -> (u32, u32) {
        self.1.part().map_or_else(|| self.texture_size(), |part| (part.size[0], part.size[1]))
    }

    /// Where `uv`, a rect in 0..1 of these pixels, is in the texture, and whether they are a part of it.
    pub(crate) fn in_texture(&self, uv: Rect) -> (Rect, bool) {
        let Some([x, y, w, h]) = self.1.part().map(|part| part.rect.map(|v| v as f32)) else { return (uv, false) };
        let (tw, th) = self.texture_size();
        let (tw, th) = (tw as f32, th as f32);
        (Rect::new((x + uv.x * w) / tw, (y + uv.y * h) / th, uv.w * w / tw, uv.h * h / th), true)
    }

    /// Whether these are BGRA, whole and at their own size: what `data` copies, and what a cursor and a menu
    /// row can show.
    pub(crate) fn is_plain(&self) -> bool {
        self.1.part().is_none() && !self.is_astc()
    }
}

#[cfg(feature = "gpu-textures")]
impl Pixels {
    /// The `w`×`h` pixels at (`x`, `y`) as an image of their own over the same texture, which lives as long as
    /// any part does. For many small pictures packed into one texture: each costs nothing to make and
    /// nothing more on the GPU, and sampling never reaches past its edges. `update` and `data` work only on the whole.
    pub fn part(&self, x: u32, y: u32, w: u32, h: u32) -> Pixels {
        let [left, top, pw, ph] = self.rect();
        assert!(
            w > 0 && h > 0 && x.checked_add(w).is_some_and(|r| r <= pw) && y.checked_add(h).is_some_and(|b| b <= ph),
            "Pixels::part({x}, {y}, {w}, {h}) is empty or reaches outside the {pw}x{ph} pixels; the rect is in pixels from the top-left"
        );
        Pixels(self.0.clone(), View(Some(Part { rect: [left + x, top + y, w, h], size: [w, h] })))
    }

    /// The same pixels as an image that is `width`×`height`: laid out, cropped and contained as one of that
    /// size. For a small copy shown until the picture itself is there, which rounding gave a shape a little
    /// different from the picture's: swapping the two then moves nothing. `part` still counts real pixels.
    pub fn sized(&self, width: u32, height: u32) -> Pixels {
        assert!(width > 0 && height > 0, "Pixels::sized({width}, {height}): an image needs at least one pixel");
        Pixels(self.0.clone(), View(Some(Part { rect: self.rect(), size: [width, height] })))
    }

    fn rect(&self) -> [u32; 4] {
        self.1.part().map_or_else(|| { let (w, h) = self.texture_size(); [0, 0, w, h] }, |part| part.rect)
    }
}
