//! The paint list: what to draw, in draw order, in logical points. Plain data that the
//! painter fills and `gpu` draws; `coffee perf` and `coffee diff` can read it as is.
//!
//! Corner radii are always top-left, top-right, bottom-right, bottom-left, and side
//! widths top, right, bottom, left, the same as `Style`. Colors are straight-alpha sRGB.
//! Opacity is folded into colors by the painter. The renderer snaps box edges to device
//! pixels, so the same scene is crisp at any scale.

use crate::geom::{Point, Rect, Zoom};
use crate::gradient::{Fill, Gradient};
use crate::raster::Rule;
use crate::style::{Anchor, Color, Curve, Motion};

/// `i as f32 / 255.0` for every byte: the exact value `rgba()` gives that byte, so a colour
/// packed to bytes and unpacked comes back with the same bits.
static BYTE_F32: [f32; 256] = {
    let mut table = [0.0; 256];
    let mut i = 0;
    while i < 256 {
        table[i] = i as f32 / 255.0;
        i += 1;
    }
    table
};

/// `color` as four bytes when every component is exactly `byte as f32 / 255.0` (with `-0.0`
/// counting as `0.0`, as `Color`'s own equality does). `None` keeps the colour whole in
/// `Scene::colors`, named by the primitive's clip word: a spring or an opacity can leave a
/// component between two bytes, and quantizing it would change a pixel.
#[inline]
pub(crate) fn pack_color(color: Color) -> Option<u32> {
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    {
        use std::arch::aarch64::*;
        // SAFETY: NEON is enabled and both loads read complete local arrays.
        unsafe {
            let rgba = vld1q_f32([color.r, color.g, color.b, color.a].as_ptr());
            let bytes = vminq_u32(vcvtq_n_u32_f32::<8>(rgba), vdupq_n_u32(255));
            let x = vcvtq_n_f32_u32::<8>(bytes);
            let exact = vfmaq_n_f32(x, x, 1.0 / 255.0);
            if vminvq_u32(vceqq_f32(rgba, exact)) == 0 { return None; }
            let order = vld1_u8([12, 8, 4, 0, 0, 0, 0, 0].as_ptr());
            let packed = vqtbl1_u8(vreinterpretq_u8_u32(bytes), order);
            Some(vget_lane_u32::<0>(vreinterpret_u32_u8(packed)))
        }
    }
    #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
    {
        let bytes = [color.r, color.g, color.b, color.a].map(|v| (v * 255.0 + 0.5) as u8);
        let word = u32::from_be_bytes(bytes);
        (unpack_color(word) == color).then_some(word)
    }
}

/// The colour `packed` holds, byte for byte: the bits `pack_color` accepted.
#[inline]
pub(crate) fn unpack_color(packed: u32) -> Color {
    Color {
        r: BYTE_F32[(packed >> 24) as usize],
        g: BYTE_F32[(packed >> 16 & 0xff) as usize],
        b: BYTE_F32[(packed >> 8 & 0xff) as usize],
        a: BYTE_F32[(packed & 0xff) as usize],
    }
}

/// A glyph to rasterize: a font instance from `text`, a glyph id, and a quarter-pixel x offset.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct GlyphKey {
    /// Font instance id from `text`.
    pub font: u32,
    pub glyph: u16,
    /// 0..=3: the glyph's x offset in quarter device pixels.
    pub subpx: u8,
    /// 0..=4: how far CoreGraphics dilates the strokes, from the text colour's luminance.
    pub level: u8,
    /// Font smoothing on: the dilation above. Off: no smoothing and no dilation, whatever the ink.
    pub smoothing: bool,
}

/// A rasterized glyph. `pixels` are A8 coverage when `!color`, otherwise BGRA8 premultiplied,
/// in rows of `width`. `left`/`top` place the bitmap's top-left corner relative to the pen
/// position on the baseline, in device pixels, y up (CoreGraphics convention).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GlyphImage {
    pub width: u32,
    pub height: u32,
    pub left: i32,
    pub top: i32,
    pub color: bool,
    pub pixels: Vec<u8>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for GlyphImage {
    fn drop(&mut self) {
        crate::sys::cg::recycle_glyph_pixels(self.color, std::mem::take(&mut self.pixels));
    }
}

/// What the rasterizer has for a glyph this frame.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Raster {
    /// Draw these pixels.
    Image(GlyphImage),
    /// The glyph has no pixels (a space, or a font instance that's gone).
    Blank,
    /// Rasterizing in the background: skip it this frame; a frame is requested when it lands.
    Later,
}

#[cfg(not(target_arch = "wasm32"))]
impl From<Option<GlyphImage>> for Raster {
    fn from(img: Option<GlyphImage>) -> Raster {
        img.map_or(Raster::Blank, Raster::Image)
    }
}

/// A texture uploaded with `Gpu::upload_image`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct ImageId {
    pub(crate) index: u32,
    pub(crate) generation: u32,
}

/// An index into `Scene::clips`. `ClipId::NONE` clips nothing.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub(crate) struct ClipId(pub u32);

impl ClipId {
    #[cfg(not(target_arch = "wasm32"))]
    pub const NONE: ClipId = ClipId(0);
}

/// A clip id above a corner curve and the colour-table bit in one word.
/// A solid's clip and curve then cost it four bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ClipCurve(u32);

impl ClipCurve {
    /// `Scene::clip` keeps the clip count below 2^29, so the shift never drops a bit.
    #[inline]
    pub(crate) fn new(clip: ClipId, curve: Curve, rich: bool) -> ClipCurve {
        let curve = match curve {
            Curve::Circular => 0,
            Curve::Continuous => 1,
            Curve::Layer => 2,
        };
        ClipCurve((clip.0 << 3) | u32::from(rich) << 2 | curve)
    }

    #[inline]
    pub(crate) fn clip(self) -> ClipId {
        ClipId(self.0 >> 3)
    }

    #[inline]
    pub(crate) fn curve(self) -> Curve {
        match self.0 & 3 {
            0 => Curve::Circular,
            1 => Curve::Continuous,
            _ => Curve::Layer,
        }
    }

    /// The colour word is an index into `Scene::colors`.
    #[inline]
    pub(crate) fn rich(self) -> bool {
        self.0 & 4 != 0
    }
}

/// A rect with per-corner radii.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RoundedRect {
    pub rect: Rect,
    pub radii: [f32; 4],
    pub curve: Curve,
}

/// A soft edge: what's drawn fades to clear toward each side of `rect`, over `edges` points
/// (top, right, bottom, left; 0 for a hard edge), on a smoothstep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fade {
    pub rect: Rect,
    pub edges: [f32; 4],
    /// How clear each edge goes at the very edge, 0..1.
    pub strength: [f32; 4],
}

/// Where a primitive may draw: inside `rect` (hard-edged at device pixels) and, if set,
/// inside `rounded` (anti-aliased corners), so a rounded card can clip its children, faded
/// toward the edges of each of `fades`, the innermost first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Clip {
    pub rect: Rect,
    pub rounded: Option<RoundedRect>,
    pub fades: [Option<Fade>; 2],
}

impl Clip {
    pub const NONE: Clip = Clip { rect: Rect::new(-1.0e6, -1.0e6, 2.0e6, 2.0e6), rounded: None, fades: [None; 2] };

    /// The clip for the children of a clipping node with border box `bounds` and `radii`.
    /// A node with rounded corners replaces any outer rounded clip; the rects intersect.
    pub fn within(&self, bounds: Rect, radii: [f32; 4], curve: Curve) -> Clip {
        let rounded = if radii.iter().any(|&r| r > 0.0) { Some(RoundedRect { rect: bounds, radii, curve }) } else { self.rounded };
        Clip { rect: self.rect.intersect(&bounds), rounded, fades: self.fades }
    }

    /// This clip with its edges also softened over `edges` points from the sides of `bounds`.
    /// Fades nest: the two innermost apply, so a third one further out stops applying here.
    /// `strength` says how clear each edge goes, 0..1; an edge with none counts as no fade.
    pub fn faded(self, bounds: Rect, edges: [f32; 4], strength: [f32; 4]) -> Clip {
        let edges: [f32; 4] = std::array::from_fn(|i| if strength[i] > 0.0 { edges[i].max(0.0) } else { 0.0 });
        if edges.iter().all(|&e| e <= 0.0) {
            return self;
        }
        let fade = Fade { rect: bounds, edges, strength: strength.map(|k| k.clamp(0.0, 1.0)) };
        Clip { fades: [Some(fade), self.fades[0]], ..self }
    }
}

/// A filled rounded rect with an optional border drawn inside its edge, over the background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Quad {
    pub bounds: Rect,
    /// Radii too big for the box shrink to fit, as in CSS. Huge radii make a pill.
    pub radii: [f32; 4],
    pub curve: Curve,
    pub bg: Color,
    pub border: [f32; 4],
    pub border_color: Color,
    /// Fills the box with `Scene::fills[gradient - 1]` instead of `bg`; 0 for none.
    pub gradient: u32,
    pub clip: ClipId,
}

/// A CSS box-shadow: the Gaussian blur of the box's shape, moved by `offset` and grown by
/// `spread`, drawn only outside the box itself so a translucent box doesn't darken.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shadow {
    /// The box casting the shadow (the node's border box) and its radii.
    pub bounds: Rect,
    pub radii: [f32; 4],
    pub curve: Curve,
    pub offset: Point,
    /// CSS blur radius: the Gaussian's standard deviation is half of it.
    pub blur: f32,
    pub spread: f32,
    pub color: Color,
    pub clip: ClipId,
}

/// One glyph at its pen position on the baseline. Color glyphs use only `color.a`, its sign included.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Glyph {
    /// `key.subpx` is ignored: the renderer sets it from where `origin` lands at the drawn scale.
    pub key: GlyphKey,
    pub origin: Point,
    pub color: Color,
    pub clip: ClipId,
}

/// The scene's compact glyph record. A whole text run shares one colour word.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GlyphInk {
    pub key: GlyphKey,
    pub origin: Point,
    /// The colour word: `Scene::color(color, rich())`.
    pub color: u32,
    /// The clip id above the colour-table bit: `clip()` and `rich()`.
    clip: u32,
}

impl GlyphInk {
    #[inline]
    pub(crate) fn new(key: GlyphKey, origin: Point, color: u32, clip: ClipId, rich: bool) -> GlyphInk {
        GlyphInk { key, origin, color, clip: (clip.0 << 1) | u32::from(rich) }
    }

    #[inline]
    pub(crate) fn clip(&self) -> ClipId {
        ClipId(self.clip >> 1)
    }

    /// The colour word is an index into `Scene::colors`.
    #[inline]
    pub(crate) fn rich(&self) -> bool {
        self.clip & 1 != 0
    }

    /// The same font instance, smoothing, colour and clip: only the glyph and its pen can differ.
    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn same_run(&self, other: &GlyphInk) -> bool {
        (self.color == other.color) & (self.clip == other.clip) & (self.key.font == other.key.font) & (self.key.smoothing == other.key.smoothing)
    }

    /// On the same baseline under the same clip.
    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn same_line(&self, other: &GlyphInk) -> bool {
        self.clip ^ other.clip <= 1 && self.origin.y == other.origin.y
    }

    /// Moves the glyph onto `clip`, keeping what its colour word means.
    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn set_clip(&mut self, clip: ClipId) {
        self.clip = (clip.0 << 1) | self.clip & 1;
    }
}

/// A texture drawn into `bounds` with rounded corners.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Image {
    pub id: ImageId,
    pub bounds: Rect,
    pub radii: [f32; 4],
    pub curve: Curve,
    /// The part of the texture to show, in 0..1 texture coordinates. Cover and contain crops go here.
    pub uv: Rect,
    /// 0 clear to 1 as it is; negative adds the image to what's under it, as a negative `Color::a` does.
    pub opacity: f32,
    /// Drawn by luminance, in shades of gray.
    pub grayscale: bool,
    /// Draws the image's alpha in this colour, ignoring its own colours (a template image); clear
    /// for the image as it is.
    pub tint: Color,
    /// `uv` is a part of a bigger texture: sampling never reaches past it, so scaling a tile
    /// doesn't blend in its neighbours.
    pub crop: bool,
    /// The texture holds Display-P3 colours, not sRGB.
    pub p3: bool,
    pub clip: ClipId,
}

/// A filled, anti-aliased triangle list for `canvas`: `Scene::points[first..first + len]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Path {
    pub first: u32,
    pub len: u32,
    pub color: Color,
    pub clip: ClipId,
}

/// A filled shape for `canvas`: closed contours of straight edges, `Scene::edges[first..first + len]`,
/// covered by exact area under `rule`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shape {
    pub first: u32,
    pub len: u32,
    /// The colour word: `Scene::color(color, rich())`.
    pub color: u32,
    /// Colours the shape from `Scene::fills[gradient - 1]` instead of `color`; 0 for none.
    pub gradient: u32,
    /// The clip id above the fill rule and the colour-table bit:
    /// `clip.0 << 2 | rich << 1 | even_odd`.
    clip_rule: u32,
}

impl Shape {
    #[inline]
    pub(crate) fn clip(&self) -> ClipId {
        ClipId(self.clip_rule >> 2)
    }

    #[inline]
    pub(crate) fn rule(&self) -> Rule {
        if self.clip_rule & 1 == 0 { Rule::NonZero } else { Rule::EvenOdd }
    }

    /// The colour word is an index into `Scene::colors`.
    #[inline]
    pub(crate) fn rich(&self) -> bool {
        self.clip_rule & 2 != 0
    }
}

/// Blurs what's already drawn behind a rounded rect, like CSS `backdrop-filter: blur(radius)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BackdropBlur {
    pub bounds: Rect,
    pub radii: [f32; 4],
    pub curve: Curve,
    /// The Gaussian's standard deviation in points.
    pub radius: f32,
    pub clip: ClipId,
}

/// A node's blur, opacity, tilt, rotation and scale while any but the opacity is in play. What's drawn between
/// its `Begin` and `End` is one picture, which goes through them in that order. Every clip and fill
/// used in between is registered in between, so the renderer can move the picture into a texture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Effect {
    /// The node's box, which the tilt and the anchor go by. The picture may reach outside it.
    pub bounds: Rect,
    /// The Gaussian's standard deviation in points.
    pub blur: f32,
    pub scale: f32,
    pub anchor: Anchor,
    /// Degrees about the horizontal axis through the centre of `bounds`, positive bringing the bottom nearer.
    pub tilt: f32,
    /// Degrees clockwise about the centre of `bounds`.
    pub rotate: f32,
    /// A spin about the same centre on top of `rotate`, or a breath: `opacity` falls to part of itself and back, in `BREATH_STEPS`
    /// held steps. Neither the angle nor the step is in the scene, so a moving picture's scene stays equal.
    pub motion: Motion,
    pub opacity: f32,
    /// Where the finished picture may draw.
    pub clip: ClipId,
    /// The clips and fills registered inside: from the first to one past the last.
    pub clips: (u32, u32),
    pub fills: (u32, u32),
}

/// Further than anything drawn, in points.
const FAR: f32 = 1.0e6;

/// The steps a breath is held in.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const BREATH_STEPS: u32 = 12;

/// What a breath down to `low` multiplies the opacity by in step `k`.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn breath(low: f32, k: u32) -> f32 {
    low + (1.0 - low) * (0.5 - 0.5 * (std::f32::consts::TAU * k as f32 / BREATH_STEPS as f32).cos())
}

impl Effect {
    /// The point of `bounds` the scale leaves in place.
    pub fn anchor_point(&self) -> Point {
        let down = match self.anchor {
            Anchor::Top => 0.0,
            Anchor::Center => 0.5,
            Anchor::Bottom => 1.0,
        };
        Point { x: self.bounds.x + self.bounds.w * 0.5, y: self.bounds.y + self.bounds.h * down }
    }

    pub fn center(&self) -> Point {
        Point { x: self.bounds.x + self.bounds.w * 0.5, y: self.bounds.y + self.bounds.h * 0.5 }
    }

    /// Where the rotation and the scale put things. The pointer goes by this one, which leaves the tilt out.
    pub fn zoom(&self) -> Zoom {
        let scale = Zoom::about(self.scale, self.anchor_point());
        if self.rotate == 0.0 { scale } else { scale.after(Zoom::turn(self.rotate, self.center())) }
    }

    /// How far from its centre a tilted box is looked at: its longer side, at the default perspective of 1.
    pub fn depth(&self) -> f32 {
        self.bounds.w.max(self.bounds.h).max(1e-3)
    }

    /// The part of the picture, before the effect, that can show inside `clip`.
    pub fn reach(&self, clip: Rect) -> Rect {
        let r = if self.motion.turn() > 0.0 {
            let (r, c) = (Zoom::about(self.scale, self.anchor_point()).undo_rect(clip), self.center());
            let half = (r.x - c.x).abs().max((r.x + r.w - c.x).abs()).hypot((r.y - c.y).abs().max((r.y + r.h - c.y).abs()));
            Rect::new(c.x - half, c.y - half, 2.0 * half, 2.0 * half)
        } else {
            self.zoom().undo_rect(clip)
        };
        let (mut x0, mut y0, mut x1, mut y1) = (r.x, r.y, r.x + r.w, r.y + r.h);
        if self.tilt != 0.0 {
            let (sin, cos) = self.tilt.to_radians().sin_cos();
            let sin = sin / self.depth();
            let Point { x: cx, y: cy } = self.center();
            let back = |y: f32, far: f32| if cos > 0.05 && cos + y * sin > 1e-3 { y / (cos + y * sin) } else { far };
            let (up, down) = ((y0 - cy).max(-FAR), (y1 - cy).min(FAR));
            let (top, bottom) = (back(up, -FAR).clamp(-FAR, up.min(0.0)), back(down, FAR).clamp(down.max(0.0), FAR));
            let widest = (1.0 - top * sin).max(1.0 - bottom * sin).max(1.0);
            let nearest = (1.0 - top * sin).min(1.0 - bottom * sin).clamp(0.0, 1.0);
            let back = |x: f32, out: f32| x * if x * out > 0.0 { widest } else { nearest };
            (x0, x1) = (cx + back(x0 - cx, -1.0), cx + back(x1 - cx, 1.0));
            (y0, y1) = (cy + top, cy + bottom);
        }
        let spill = 3.0 * self.blur + 1.0;
        let (x0, y0) = ((x0 - spill).max(-FAR), (y0 - spill).max(-FAR));
        Rect::new(x0, y0, ((x1 + spill).min(FAR) - x0).max(0.0), ((y1 + spill).min(FAR) - y0).max(0.0))
    }
}

/// Glyphs and plain fills stay inline. Larger records live in the scene's per-kind
/// vectors so their size doesn't set the stride of the whole draw list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Primitive {
    /// `bg` is a colour word (`Scene::color(bg, clip.rich())`); `clip` is the clip id and the
    /// corner curve.
    Solid { bounds: Rect, radius: f32, bg: u32, clip: ClipCurve },
    Quad(u32),
    Shadow(u32),
    Glyph(GlyphInk),
    Image(u32),
    Path(Path),
    Shape(Shape),
    /// `Scene::blurs[index]`.
    BackdropBlur(u32),
    /// Everything up to its `End` is the picture `Scene::effects[i]` goes on.
    Begin(u32),
    End(u32),
    #[cfg(not(target_arch = "wasm32"))]
    Retained(u32),
}

/// Each variant fits in 28 bytes, leaving four for the tag and alignment.
const _: () = assert!(std::mem::size_of::<GlyphInk>() == 28);
const _: () = assert!(std::mem::size_of::<Primitive>() == 32);

/// Immutable source ink (plain solids, glyphs and symbol images, all on one clip).
/// No colour may refer to a per-frame table. The compiled representation may be
/// discarded at any time, even after a Scene is published.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default, Debug)]
pub(crate) struct RetainedChunk {
    pub ink: Vec<Primitive>,
    /// What `Primitive::Image(i)` in `ink` names: the chunk's own images, placed like its ink.
    pub images: Vec<Image>,
    /// Empty, or for a row recorded whole (including what its clip hid): the `[y, h]` of
    /// each primitive's node at recording. Paint drew a primitive only while its node met
    /// the clip, so the renderer draws it only then too.
    pub owners: Vec<[f32; 2]>,
    /// The symbols the ink draws, with their image cache entries.
    pub symbols: Vec<(u64, ImageId)>,
    pub compiled: std::cell::RefCell<crate::gpu::Compiled>,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug)]
pub(crate) struct RetainedDraw {
    pub chunk: std::rc::Rc<RetainedChunk>,
    pub clip: ClipId,
    pub dy: f32,
}

#[cfg(not(target_arch = "wasm32"))]
impl RetainedDraw {
    pub fn place(&self, mut p: Primitive) -> Primitive {
        match &mut p {
            Primitive::Solid { bounds, clip, .. } => {
                bounds.y += self.dy;
                *clip = ClipCurve::new(self.clip, clip.curve(), clip.rich());
            }
            Primitive::Glyph(g) => {
                g.origin.y += self.dy;
                g.set_clip(self.clip);
            }
            Primitive::Image(_) => {}
            _ => unreachable!("retained ink must be a plain fill, glyph or image"),
        }
        p
    }

    /// The chunk's image `i`, placed.
    pub fn image(&self, i: u32) -> Image {
        let mut im = self.chunk.images[i as usize];
        im.bounds.y += self.dy;
        im.clip = self.clip;
        im
    }

    /// The node of the chunk's primitive `i`, placed: `[y, h]`.
    pub fn owner(&self, i: usize) -> Option<[f32; 2]> {
        self.chunk.owners.get(i).map(|&[y, h]| [y + self.dy, h])
    }
}

/// A fading caret is often the only non-byte colour. Keep the first one
/// inline and retain the overflow vector across clears for busier scenes.
#[derive(Clone, Debug, Default)]
pub(crate) enum InkColors {
    #[default]
    Empty,
    One(Color),
    Many(Vec<Color>),
}

impl std::ops::Deref for InkColors {
    type Target = [Color];
    fn deref(&self) -> &[Color] {
        match self {
            Self::Empty => &[],
            Self::One(c) => std::slice::from_ref(c),
            Self::Many(v) => v,
        }
    }
}

impl std::ops::DerefMut for InkColors {
    fn deref_mut(&mut self) -> &mut [Color] {
        match self {
            Self::Empty => &mut [],
            Self::One(c) => std::slice::from_mut(c),
            Self::Many(v) => v,
        }
    }
}

impl PartialEq for InkColors {
    fn eq(&self, other: &Self) -> bool { **self == **other }
}

impl InkColors {
    pub fn truncate(&mut self, len: usize) {
        if let Self::Many(v) = self { v.truncate(len); }
        else if len == 0 { *self = Self::Empty; }
    }

    fn push(&mut self, c: Color) {
        match self {
            Self::Empty => *self = Self::One(c),
            Self::One(prev) => {
                let mut v = Vec::with_capacity(4);
                v.extend([*prev, c]);
                *self = Self::Many(v);
            }
            Self::Many(v) => v.push(c),
        }
    }

    #[cfg(target_os = "macos")]
    pub fn extend_from_slice(&mut self, colors: &[Color]) {
        if let Self::Many(v) = self { v.extend_from_slice(colors); }
        else { for &c in colors { self.push(c); } }
    }
}

/// One frame's primitives in draw order. Clear and refill it each frame; capacity is kept.
/// `default()` allocates nothing, so a frame can take the scene out of `Cx` for free.
#[derive(Clone, Debug, Default)]
#[cfg_attr(target_arch = "wasm32", derive(PartialEq))]
pub(crate) struct Scene {
    pub primitives: Vec<Primitive>,
    #[cfg(not(target_arch = "wasm32"))]
    pub retained: Vec<RetainedDraw>,
    /// Sum of the retained chunks' lengths. Flat ink is counted by `primitives`
    /// itself: paint also extends, drains and truncates that vector in bulk.
    #[cfg(not(target_arch = "wasm32"))]
    retained_len: usize,
    /// A retained chunk draws an image: the renderer sets aside the extra they share.
    #[cfg(not(target_arch = "wasm32"))]
    pub retained_images: bool,
    pub quads: Vec<Quad>,
    pub shadows: Vec<Shadow>,
    pub images: Vec<Image>,
    /// `blurs[index]`, named by `Primitive::BackdropBlur`.
    pub blurs: Vec<BackdropBlur>,
    /// Colours that aren't exact 8-bit sRGB, named by the index bits of a colour word.
    pub colors: InkColors,
    /// `clips[0]` is `Clip::NONE` (after `new` or `clear`).
    pub clips: Vec<Clip>,
    /// Path vertices, three per triangle.
    pub points: Vec<Point>,
    /// Shape edges: x0, y0, x1, y1.
    pub edges: Vec<[f32; 4]>,
    /// Gradients and the boxes they span, named by `Quad::gradient` and `Shape::gradient`.
    pub fills: Vec<Fill>,
    /// The effects in play, in the order they begin.
    pub effects: Vec<Effect>,
}

#[cfg(not(target_arch = "wasm32"))]
impl PartialEq for Scene {
    fn eq(&self, other: &Self) -> bool {
        let len = self.logical_len();
        if len != other.logical_len() || self.clips.len() != other.clips.len() || self.quads.len() != other.quads.len()
            || self.shadows.len() != other.shadows.len() || self.images.len() != other.images.len() || self.fills.len() != other.fills.len()
            || self.points.len() != other.points.len() || self.edges.len() != other.edges.len()
            || self.blurs.len() != other.blurs.len() || self.colors.len() != other.colors.len() || self.effects.len() != other.effects.len()
        {
            return false;
        }
        if self.clips != other.clips || self.quads != other.quads || self.shadows != other.shadows || self.images != other.images
            || self.fills != other.fills || self.points != other.points || self.edges != other.edges
            || self.blurs != other.blurs || self.colors != other.colors || self.effects != other.effects
        {
            return false;
        }
        if len == 0 {
            return true;
        }
        if self.retained.is_empty() && other.retained.is_empty() {
            return self.primitives.last() == other.primitives.last() && self.primitives == other.primitives;
        }
        self.same_ink(other)
    }
}

/// `sub` is the next primitive within a partially consumed retained draw.
#[cfg(not(target_arch = "wasm32"))]
struct Ink<'a> {
    rest: &'a [Primitive],
    sub: usize,
}

/// A primitive as drawn: images resolved from whichever list holds them, and the
/// node a chunk recorded whole may hide it with.
#[cfg(not(target_arch = "wasm32"))]
#[derive(PartialEq)]
enum Placed {
    Ink(Primitive),
    Image(Image),
}

#[cfg(not(target_arch = "wasm32"))]
impl Ink<'_> {
    fn next(&mut self, scene: &Scene) -> Option<(Placed, Option<[f32; 2]>)> {
        while let Some(p) = self.rest.first() {
            let Primitive::Retained(i) = p else {
                self.rest = &self.rest[1..];
                return Some((match *p {
                    Primitive::Image(i) => Placed::Image(scene.images[i as usize]),
                    p => Placed::Ink(p),
                }, None));
            };
            let draw = &scene.retained[*i as usize];
            let ink = &draw.chunk.ink;
            let at = self.sub;
            self.sub += 1;
            if self.sub >= ink.len() {
                self.rest = &self.rest[1..];
                self.sub = 0;
            }
            if let Some(p) = ink.get(at) {
                let placed = match *p {
                    Primitive::Image(i) => Placed::Image(draw.image(i)),
                    p => Placed::Ink(draw.place(p)),
                };
                return Some((placed, draw.owner(at)));
            }
        }
        None
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Scene {
    fn logical_len(&self) -> usize {
        self.primitives.len() - self.retained.len() + self.retained_len
    }

    fn trim_empty_draws<'a>(&self, mut rest: &'a [Primitive]) -> &'a [Primitive] {
        while let Some((Primitive::Retained(i), before)) = rest.split_last() {
            if !self.retained[*i as usize].chunk.ink.is_empty() {
                break;
            }
            rest = before;
        }
        rest
    }

    /// The last command after trimming empty draws has at least one primitive.
    fn last_placed(&self, p: &Primitive) -> Primitive {
        let Primitive::Retained(i) = p else { return *p };
        let draw = &self.retained[*i as usize];
        draw.place(*draw.chunk.ink.last().unwrap())
    }

    /// Rows can become retainable, split or go flat without changing the pixels.
    /// Skip shared draws whenever the cursors meet at a command boundary, even
    /// after an earlier row changed representation.
    fn same_ink(&self, other: &Self) -> bool {
        let shared = |i: u32, j: u32| {
            let x = &self.retained[i as usize];
            let y = &other.retained[j as usize];
            x.dy == y.dy && x.clip == y.clip && std::rc::Rc::ptr_eq(&x.chunk, &y.chunk)
        };
        let mut a = Ink { rest: &self.primitives, sub: 0 };
        let mut b = Ink { rest: &other.primitives, sub: 0 };
        loop {
            a.rest = self.trim_empty_draws(a.rest);
            b.rest = other.trim_empty_draws(b.rest);
            let (Some((pa, before_a)), Some((pb, before_b))) = (a.rest.split_last(), b.rest.split_last()) else {
                return a.rest.is_empty() && b.rest.is_empty();
            };
            match (pa, pb) {
                (Primitive::Retained(i), Primitive::Retained(j)) if shared(*i, *j) => {}
                (Primitive::Retained(_), _) | (_, Primitive::Retained(_)) => {
                    if self.last_placed(pa) != other.last_placed(pb) {
                        return false;
                    }
                    break;
                }
                _ if pa != pb => return false,
                _ => {}
            }
            a.rest = before_a;
            b.rest = before_b;
        }
        while let (Some(pa), Some(pb)) = (a.rest.first(), b.rest.first()) {
            if a.sub == 0 && b.sub == 0 {
                let skip = match (pa, pb) {
                    (Primitive::Retained(i), Primitive::Retained(j)) => shared(*i, *j),
                    (Primitive::Retained(_), _) | (_, Primitive::Retained(_)) => false,
                    _ if pa != pb => return false,
                    _ => true,
                };
                if skip {
                    a.rest = &a.rest[1..];
                    b.rest = &b.rest[1..];
                    continue;
                }
            }
            if a.next(self) != b.next(other) {
                return false;
            }
        }
        true
    }
}

impl Scene {
    pub fn new() -> Scene {
        let mut s = Scene::default();
        s.clear();
        s
    }

    /// Empties the scene, keeping its capacity.
    pub fn clear(&mut self) {
        let n = self.primitives.len();
        self.primitives.clear();
        if n >= 1024 && self.primitives.capacity() - n < n / 10 {
            self.primitives.reserve_exact(n + n / 5);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.retained.clear();
            self.retained_len = 0;
            self.retained_images = false;
        }
        self.quads.clear();
        self.shadows.clear();
        self.images.clear();
        self.blurs.clear();
        self.colors.truncate(0);
        self.clips.clear();
        self.clips.push(Clip::NONE);
        self.points.clear();
        self.edges.clear();
        self.fills.clear();
        self.effects.clear();
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn retain_draw(&mut self, chunk: &std::rc::Rc<RetainedChunk>, clip: ClipId, dy: f32) {
        self.retained_len += chunk.ink.len();
        self.retained_images |= !chunk.images.is_empty();
        self.primitives.push(Primitive::Retained(self.retained.len() as u32));
        self.retained.push(RetainedDraw { chunk: chunk.clone(), clip, dy });
    }

    /// Registers a clip for primitives to refer to.
    pub fn clip(&mut self, clip: Clip) -> ClipId {
        assert!(self.clips.len() < (1 << 29), "scene clip index overflow");
        self.clips.push(clip);
        ClipId(self.clips.len() as u32 - 1)
    }

    /// The colour word for `color`, and whether it went to `Scene::colors` instead.
    #[inline]
    pub(crate) fn ink_color(&mut self, color: Color) -> (u32, bool) {
        if color == Color::WHITE { return (u32::MAX, false); }
        match pack_color(color) {
            Some(packed) => (packed, false),
            None => (self.rich_color(color), true),
        }
    }

    #[cold]
    fn rich_color(&mut self, color: Color) -> u32 {
        assert!(self.colors.len() < u32::MAX as usize, "scene colour index overflow");
        self.colors.push(color);
        self.colors.len() as u32 - 1
    }

    /// The colour a colour word holds, exact: bytes come back through `unpack_color`.
    #[inline]
    pub(crate) fn color(&self, word: u32, rich: bool) -> Color {
        if rich { self.colors[word as usize] } else { unpack_color(word) }
    }

    /// A borderless, uniform fill: the plainest ink there is, so it stays inline, and paint
    /// reaches it once per box.
    #[inline]
    pub fn solid(&mut self, bounds: Rect, radius: f32, curve: Curve, bg: Color, clip: ClipId) {
        let (bg, rich) = self.ink_color(bg);
        self.primitives.push(Primitive::Solid { bounds, radius, bg, clip: ClipCurve::new(clip, curve, rich) });
    }

    pub fn quad(&mut self, q: Quad) {
        let radius = q.radii[0];
        let c = q.border_color;
        if q.gradient == 0 && q.border == [0.0; 4] && [c.r, c.g, c.b, c.a] == [0.0; 4] && q.radii == [radius; 4] {
            self.solid(q.bounds, radius, q.curve, q.bg, q.clip);
        } else {
            let index = self.quads.len();
            self.quads.push(q);
            self.primitives.push(Primitive::Quad(u32::try_from(index).expect("scene quad index overflow")));
        }
    }

    pub fn shadow(&mut self, s: Shadow) {
        let index = self.shadows.len();
        self.shadows.push(s);
        self.primitives.push(Primitive::Shadow(u32::try_from(index).expect("scene shadow index overflow")));
    }

    pub fn glyph(&mut self, g: Glyph) {
        let ink = self.ink_color(g.color);
        self.glyph_packed(ink, g.clip, std::iter::once((g.key, g.origin)));
    }

    /// Emit a run in one extend, with the colour already packed once by `ink_color`.
    #[inline]
    pub fn glyph_packed(&mut self, (color, rich): (u32, bool), clip: ClipId, glyphs: impl Iterator<Item = (GlyphKey, Point)>) {
        self.primitives.extend(glyphs.map(|(key, origin)| Primitive::Glyph(GlyphInk::new(key, origin, color, clip, rich))));
    }

    pub fn image(&mut self, i: Image) {
        let index = self.images.len();
        self.images.push(i);
        self.primitives.push(Primitive::Image(u32::try_from(index).expect("scene image index overflow")));
    }

    pub fn backdrop_blur(&mut self, b: BackdropBlur) {
        let index = self.blurs.len();
        self.blurs.push(b);
        self.primitives.push(Primitive::BackdropBlur(u32::try_from(index).expect("scene blur index overflow")));
    }

    /// Starts the picture `effect` goes on; hand what this returns to `end`.
    pub fn begin(&mut self, effect: Effect) -> u32 {
        let i = self.effects.len() as u32;
        self.effects.push(Effect { clips: (self.clips.len() as u32, 0), fills: (self.fills.len() as u32, 0), ..effect });
        self.primitives.push(Primitive::Begin(i));
        i
    }

    /// Ends the picture `begin` started.
    pub fn end(&mut self, i: u32) {
        let e = &mut self.effects[i as usize];
        (e.clips.1, e.fills.1) = (self.clips.len() as u32, self.fills.len() as u32);
        self.primitives.push(Primitive::End(i));
    }

    /// Fills the closed contours `edges` with `color` under `rule`, or with the gradient `fill` returned.
    pub fn shape(&mut self, edges: &[[f32; 4]], rule: Rule, color: Color, gradient: u32, clip: ClipId) {
        let first = self.edges.len() as u32;
        self.edges.extend_from_slice(edges);
        let (color, rich) = self.ink_color(color);
        let clip_rule = (clip.0 << 2) | u32::from(rich) << 1 | matches!(rule, Rule::EvenOdd) as u32;
        self.primitives.push(Primitive::Shape(Shape { first, len: edges.len() as u32, color, gradient, clip_rule }));
    }

    /// Registers `gradient` over `bounds` for a quad or shape to name; returns what they take.
    pub fn fill(&mut self, gradient: Gradient, bounds: Rect) -> u32 {
        self.fills.push(Fill { gradient, bounds });
        self.fills.len() as u32
    }

    /// Fills `triangles` (three points each) with `color`.
    pub fn path(&mut self, triangles: &[Point], color: Color, clip: ClipId) {
        assert!(triangles.len().is_multiple_of(3), "a path is a triangle list: {} points isn't a multiple of 3", triangles.len());
        let first = self.points.len() as u32;
        self.points.extend_from_slice(triangles);
        self.primitives.push(Primitive::Path(Path { first, len: triangles.len() as u32, color, clip }));
    }
}
