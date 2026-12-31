//! Encode both Coffee paint lists in order for a single WebGL frame.
//! The host takes logical points. Only canvas coverage is made here in device pixels.

use crate::geom::{Point, Rect};
use crate::gradient::{Fill, Shape};
use crate::raster::{Rasterizer, Rule};
use crate::scene::{Clip, ClipId, ImageId, Primitive, Scene};
use crate::style::{Color, Curve};
use crate::sys::web;

type Record = [f32; 112];
const FIRST_MASK: u32 = 1 << 23;

/// Frame commands and scratch reused between shapes and between frames.
#[derive(Default)]
pub(crate) struct Gpu {
    commands: Vec<Record>,
    masks: u32,
    edges: Vec<[f32; 4]>,
    raster: Rasterizer,
    pixels: Vec<[u8; 4]>,
}

impl Gpu {
    /// The WebGL context and its textures live in the host.
    pub fn new() -> Self {
        Self::default()
    }

    /// Present the window and its overlays together, even when both are empty.
    pub fn draw(&mut self, scene: &Scene, upper: &Scene, scale: f32) {
        assert!(
            scale.is_finite() && scale > 0.0,
            "draw: expected positive scale, got {scale}"
        );
        self.commands.clear();
        self.commands
            .reserve(scene.primitives.len() + upper.primitives.len());
        self.masks = 0;
        for layer in [scene, upper] {
            for prim in &layer.primitives {
                if let Some(command) = self.encode(layer, prim, scale) {
                    self.commands.push(command);
                }
            }
        }
        web::present(self.commands.as_flattened(), scale);
        for id in FIRST_MASK..FIRST_MASK + self.masks {
            web::drop_image(id);
        }
    }

    /// Register app pixels in the same handle space as browser-decoded images.
    pub fn upload_image(&mut self, w: u32, h: u32, bgra: &[u8]) -> ImageId {
        crate::image::register(w, h, bgra)
    }

    /// A browser texture is already registered under its drawable handle.
    pub fn add_image(&mut self, id: ImageId) -> ImageId {
        id
    }

    /// Release an evicted image in the host.
    pub fn free_image(&mut self, id: ImageId) {
        web::drop_image(id.index);
    }

    fn encode(&mut self, scene: &Scene, prim: &Primitive, scale: f32) -> Option<Record> {
        let clip = |id: ClipId| &scene.clips[id.0 as usize];
        let mut r = [0.0; 112];
        let (kind, color, clip, gradient) = match *prim {
            Primitive::Solid { bounds, radius, bg, clip: id } => {
                box_fields(&mut r, bounds, [radius; 4], id.curve());
                (1.0, scene.color(bg, id.rich()), clip(id.clip()), 0)
            }
            Primitive::Quad(idx) => {
                let q = &scene.quads[idx as usize];
                box_fields(&mut r, q.bounds, q.radii, q.curve);
                r[16..20].copy_from_slice(&q.border);
                r[20..24].copy_from_slice(&rgba(q.border_color));
                (1.0, q.bg, clip(q.clip), q.gradient)
            }
            Primitive::Shadow(idx) => {
                let s = &scene.shadows[idx as usize];
                box_fields(&mut r, s.bounds, s.radii, s.curve);
                r[16..20].copy_from_slice(&[s.offset.x, s.offset.y, s.blur, s.spread]);
                (2.0, s.color, clip(s.clip), 0)
            }
            Primitive::Glyph(g) => {
                r[1] = g.key.font as f32;
                r[4] = g.origin.x;
                r[5] = g.origin.y;
                (3.0, scene.color(g.color, g.rich()), clip(g.clip()), 0)
            }
            Primitive::Image(idx) => {
                let i = &scene.images[idx as usize];
                box_fields(&mut r, i.bounds, i.radii, i.curve);
                let tinted = i.tint.paints();
                let color = if tinted { i.tint } else { Color::WHITE };
                r[1] = i.id.index as f32;
                r[3] = (i.grayscale as u8 | (tinted as u8) << 1 | (i.crop as u8) << 2) as f32;
                r[16..20].copy_from_slice(&xywh(i.uv));
                let color = color.alpha(i.opacity.abs());
                (4.0, if i.opacity < 0.0 { color.plus_lighter() } else { color }, clip(i.clip), 0)
            }
            Primitive::Path(p) => {
                let points = &scene.points[p.first as usize..(p.first + p.len) as usize];
                let triangles = points.as_chunks::<3>().0;
                let edges = triangles.iter().filter_map(triangle_edges).flatten();
                self.mask(&mut r, edges, Rule::NonZero, clip(p.clip), scale)?;
                (5.0, p.color, clip(p.clip), 0)
            }
            Primitive::Shape(s) => {
                let edges = &scene.edges[s.first as usize..(s.first + s.len) as usize];
                self.mask(&mut r, edges.iter().copied(), s.rule(), clip(s.clip()), scale)?;
                (5.0, scene.color(s.color, s.rich()), clip(s.clip()), s.gradient)
            }
            Primitive::Begin(_) | Primitive::End(_) => return None,
            Primitive::BackdropBlur(index) => {
                let b = &scene.blurs[index as usize];
                box_fields(&mut r, b.bounds, b.radii, b.curve);
                r[16] = b.radius;
                (6.0, Color::WHITE, clip(b.clip), 0)
            }
        };
        r[0] = kind;
        r[12..16].copy_from_slice(&rgba(color));
        clip_fields(&mut r, clip);
        if gradient != 0 {
            gradient_fields(&mut r, &scene.fills[gradient as usize - 1]);
        }
        Some(r)
    }

    /// Upload the visible part of one shape, retaining its handle until `present` returns.
    fn mask(
        &mut self,
        r: &mut Record,
        edges: impl Iterator<Item = [f32; 4]> + Clone,
        rule: Rule,
        clip: &Clip,
        scale: f32,
    ) -> Option<()> {
        let [x, y, right, bottom] = mask_bounds(edges.clone(), clip, scale)?;
        let (w, h) = ((right - x) as usize, (bottom - y) as usize);
        let count = w.saturating_mul(h);
        if count > self.pixels.len() {
            if self.pixels.try_reserve(count - self.pixels.len()).is_err() {
                web::report("Coffee: visible canvas mask exceeds available Wasm memory");
                return None;
            }
            self.pixels.resize(count, [0; 4]);
        }
        self.edges.clear();
        self.edges.extend(edges.map(|[x0, y0, x1, y1]| {
            [
                x0 * scale - x,
                y0 * scale - y,
                x1 * scale - x,
                y1 * scale - y,
            ]
        }));

        let pixels = self.pixels[..count].as_flattened_mut();
        self.raster
            .fill(&self.edges, rule, w, h, &mut pixels[..count]);
        for i in (0..count).rev() {
            let a = pixels[i];
            pixels[4 * i..4 * i + 4].fill(a);
        }
        let id = FIRST_MASK + self.masks;
        web::image(
            id,
            web::IMAGE_BGRA_PREMULTIPLIED,
            w as u32,
            h as u32,
            pixels,
        );
        self.masks += 1;
        r[1] = id as f32;
        r[4..8].copy_from_slice(&[x / scale, y / scale, w as f32 / scale, h as f32 / scale]);
        r[16..20].copy_from_slice(&[0.0, 0.0, 1.0, 1.0]);
        Some(())
    }
}

fn xywh(r: Rect) -> [f32; 4] {
    [r.x, r.y, r.w, r.h]
}

fn rgba(c: Color) -> [f32; 4] {
    [c.r, c.g, c.b, c.a]
}

fn curve(c: Curve) -> f32 {
    match c {
        Curve::Circular => 0.0,
        Curve::Continuous => 1.0,
        Curve::Layer => 2.0,
    }
}

fn box_fields(r: &mut Record, bounds: Rect, radii: [f32; 4], corners: Curve) {
    r[2] = curve(corners);
    r[4..8].copy_from_slice(&xywh(bounds));
    r[8..12].copy_from_slice(&radii);
}

fn clip_fields(r: &mut Record, clip: &Clip) {
    r[24..28].copy_from_slice(&xywh(clip.rect));
    if let Some(c) = clip.rounded {
        r[28..32].copy_from_slice(&xywh(c.rect));
        r[32..36].copy_from_slice(&c.radii);
        r[36] = curve(c.curve);
    }
    for (fields, fade) in r[88..].chunks_exact_mut(12).zip(clip.fades) {
        if let Some(f) = fade {
            fields[..4].copy_from_slice(&xywh(f.rect));
            fields[4..8].copy_from_slice(&f.edges);
            fields[8..12].copy_from_slice(&f.strength);
        }
    }
}

fn gradient_fields(r: &mut Record, fill: &Fill) {
    let g = &fill.gradient;
    let (colors, at, _) = g.packed();
    r[40..44].copy_from_slice(&xywh(fill.bounds));
    r[44] = match g.shape {
        Shape::Linear => 1.0,
        Shape::Radial => 2.0,
        Shape::Angular => 3.0,
    };
    r[45] = g.angle;
    r[46..48].copy_from_slice(&g.center);
    r[48..56].copy_from_slice(&at);
    r[56..88].copy_from_slice(colors.as_flattened());
}

/// Use one winding for all triangles: shared edges cancel but overlaps never punch holes.
fn triangle_edges(&[a, b, c]: &[Point; 3]) -> Option<[[f32; 4]; 3]> {
    let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
    if area == 0.0 || !area.is_finite() {
        return None;
    }
    let (b, c) = if area < 0.0 { (c, b) } else { (b, c) };
    Some([
        [a.x, a.y, b.x, b.y],
        [b.x, b.y, c.x, c.y],
        [c.x, c.y, a.x, a.y],
    ])
}

/// Outward-round geometry, then cut it to the snapped clip before allocating anything.
/// `paint_window` starts with the viewport as the hard clip and `within` intersects it
/// down to the canvas, including when the painter switches to the upper scene.
fn mask_bounds(edges: impl Iterator<Item = [f32; 4]>, clip: &Clip, scale: f32) -> Option<[f32; 4]> {
    let (mut left, mut top, mut right, mut bottom) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for [x0, y0, x1, y1] in edges {
        left = left.min(x0).min(x1);
        top = top.min(y0).min(y1);
        right = right.max(x0).max(x1);
        bottom = bottom.max(y0).max(y1);
    }
    left = (left * scale).floor().max(0.0);
    top = (top * scale).floor().max(0.0);
    right = (right * scale).ceil();
    bottom = (bottom * scale).ceil();
    for rect in std::iter::once(clip.rect).chain(clip.rounded.map(|c| c.rect)) {
        left = left.max(round_px(rect.x * scale));
        top = top.max(round_px(rect.y * scale));
        right = right.min(round_px((rect.x + rect.w) * scale));
        bottom = bottom.min(round_px((rect.y + rect.h) * scale));
    }
    (right > left && bottom > top).then_some([left, top, right, bottom])
}

/// Snap to the nearest whole device pixel, ties toward zero, as on Metal.
pub(crate) fn round_px(v: f32) -> f32 {
    (v.abs() - 0.5).ceil().copysign(v)
}
