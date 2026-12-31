//! Spinners and breaths that macOS animates itself: which of a scene's spinning and breathing effects
//! can be drawn apart, into layers over the window's surfaces, and the scene of each one's picture.

use super::{depth_after, union, EMPTY};
use crate::geom::{Point, Rect};
use crate::scene::{Clip, ClipId, Effect, Fade, Glyph, Primitive, Quad, RoundedRect, Scene, Shadow};
use crate::style::Motion;
use std::ops::Range;

/// The widest picture a layer of its own takes, in device pixels.
const MAX_SIDE: f32 = 512.0;
const NOTHING: Rect = Rect::new(0.0, 0.0, 0.0, 0.0);
/// The picture and swept rects of a spinner or breath none of which can show.
const UNSEEN: ([f32; 4], Rect) = ([0.0; 4], NOTHING);

/// A spinning or breathing effect to lift out of the window's surfaces.
#[derive(Debug)]
pub(crate) struct Lift {
    /// Its `Begin` to one past its `End`.
    pub range: Range<usize>,
    pub effect: u32,
    /// The picture's x, y, width and height in whole device pixels; all 0 when none of it can show.
    pub rect: [f32; 4],
    /// What it covers, in points: a spinner's square at every angle, a breath's picture. Empty when none of it can show.
    pub swept: Rect,
}

/// Fills `lifts` with the spinning and breathing effects of a window `size` points big: every one, or
/// none when any of them can't be lifted without showing a wrong pixel.
pub(crate) fn find(scene: &Scene, (width, height): (f32, f32), scale: f32, lifts: &mut Vec<Lift>) {
    lifts.clear();
    if !scene.effects.iter().any(animated) {
        return;
    }
    let window = Rect::new(0.0, 0.0, width, height);
    if !collect(scene, window, scale, lifts) || !lifts.iter().all(|l| clear_after(scene, l, lifts)) {
        lifts.clear();
    }
}

fn animated(effect: &Effect) -> bool {
    effect.motion != Motion::NONE
}

fn collect(scene: &Scene, window: Rect, scale: f32, lifts: &mut Vec<Lift>) -> bool {
    let (mut i, mut depth) = (0, 0);
    while let Some(prim) = scene.primitives.get(i) {
        if let Primitive::Begin(e) = *prim && animated(&scene.effects[e as usize]) {
            let end = end_of(scene, i, e);
            let effect = &scene.effects[e as usize];
            let Some((rect, swept)) = (depth == 0).then(|| lift(scene, effect, &scene.primitives[i + 1..end], window, scale)).flatten() else {
                return false;
            };
            lifts.push(Lift { range: i..end + 1, effect: e, rect, swept });
            i = end + 1;
            continue;
        }
        depth = depth_after(depth, prim);
        i += 1;
    }
    true
}

/// Where effect `e`, which begins at `from`, ends.
fn end_of(scene: &Scene, from: usize, e: u32) -> usize {
    from + scene.primitives[from..].iter().position(|p| *p == Primitive::End(e)).expect("an effect ends once, after it began")
}

/// The picture and swept rects of `effect` around `inside`, if it can be lifted.
fn lift(scene: &Scene, effect: &Effect, inside: &[Primitive], window: Rect, scale: f32) -> Option<([f32; 4], Rect)> {
    let clip = scene.clips[effect.clip.0 as usize];
    let shown = clip.rect.intersect(&window);
    if effect.opacity <= 0.0 || shown.is_empty() {
        return Some(UNSEEN);
    }
    let breathes = effect.motion.breath().is_some();
    if effect.blur != 0.0 || effect.tilt != 0.0 || effect.scale != 1.0 || breathes && effect.rotate != 0.0 {
        return None;
    }
    let mut used = EMPTY;
    for prim in inside {
        if !fits(scene, effect, prim) {
            return None;
        }
        let b = ink_box(scene, prim);
        if !b.is_empty() {
            used = union(used, [b.x, b.y, b.x + b.w, b.y + b.h]);
        }
    }
    if used[2] <= used[0] {
        return Some(UNSEEN);
    }
    let [x0, y0] = [used[0], used[1]].map(|v| (((v * scale).floor() - 1.0) * 0.5).floor() * 2.0);
    let [x1, y1] = [used[2], used[3]].map(|v| (v * scale).ceil() + 1.0);
    let swept = if breathes {
        Rect::new(x0 / scale, y0 / scale, (x1 - x0) / scale, (y1 - y0) / scale)
    } else {
        let c = effect.center();
        let far = |from: f32, a: f32, b: f32| (from - a / scale).abs().max((from - b / scale).abs());
        let half = far(c.x, x0, x1).hypot(far(c.y, y0, y1)) + 1.0;
        Rect::new(c.x - half, c.y - half, 2.0 * half, 2.0 * half)
    };
    if swept.intersect(&shown).is_empty() {
        return Some(UNSEEN);
    }
    let holds = |r: Rect| r.x <= swept.x && r.y <= swept.y && swept.x + swept.w <= r.x + r.w && swept.y + swept.h <= r.y + r.h;
    let whole = clip.rounded.is_none() && clip.fades == [None; 2] && holds(window) && holds(clip.rect);
    (whole && x1 - x0 <= MAX_SIDE && y1 - y0 <= MAX_SIDE).then_some(([x0, y0, x1 - x0, y1 - y0], swept))
}

/// Whether `prim` can be part of `effect`'s own picture: no effect or blur of its own, no light
/// added to what's under it, and a clip that moves with the picture.
fn fits(scene: &Scene, effect: &Effect, prim: &Primitive) -> bool {
    let adds = |g: u32| g > 0 && {
        let (colors, _, n) = scene.fills[g as usize - 1].gradient.packed();
        colors[..n as usize].iter().any(|c| c[3] < 0.0)
    };
    let (adds_light, clip) = match *prim {
        Primitive::Solid { bg, clip, .. } => (scene.color(bg, clip.rich()).a < 0.0, clip.clip()),
        Primitive::Quad(i) => {
            let q = &scene.quads[i as usize];
            (q.bg.a < 0.0 || q.border_color.a < 0.0 || adds(q.gradient), q.clip)
        }
        Primitive::Shadow(i) => (scene.shadows[i as usize].color.a < 0.0, scene.shadows[i as usize].clip),
        Primitive::Glyph(g) => (scene.color(g.color, g.rich()).a < 0.0, g.clip()),
        Primitive::Image(i) => {
            let i = &scene.images[i as usize];
            (i.opacity < 0.0 || i.tint.a < 0.0, i.clip)
        }
        Primitive::Path(p) => (p.color.a < 0.0, p.clip),
        Primitive::Shape(s) => (scene.color(s.color, s.rich()).a < 0.0 || adds(s.gradient), s.clip()),
        Primitive::BackdropBlur(_) | Primitive::Begin(_) | Primitive::End(_) | Primitive::Retained(_) => return false,
    };
    !adds_light && (clip == ClipId::NONE || (effect.clips.0..effect.clips.1).contains(&clip.0))
}

/// Conservative bounds in points of what `prim` can paint inside its clip's rect.
pub(crate) fn ink_box(scene: &Scene, prim: &Primitive) -> Rect {
    let grown = |r: Rect, by: f32| Rect::new(r.x - by, r.y - by, r.w + 2.0 * by, r.h + 2.0 * by);
    let around = |b: [f32; 4]| Rect::new(b[0], b[1], (b[2] - b[0]).max(0.0), (b[3] - b[1]).max(0.0));
    let whole = |clip: ClipId| (scene.clips[clip.0 as usize].rect, clip);
    let (r, clip) = match *prim {
        Primitive::Solid { bounds, clip, .. } => (bounds, clip.clip()),
        Primitive::Quad(i) => (scene.quads[i as usize].bounds, scene.quads[i as usize].clip),
        Primitive::Shadow(i) => {
            let s = &scene.shadows[i as usize];
            (grown(s.bounds.offset(s.offset.x, s.offset.y), s.spread.max(0.0) + 3.0 * s.blur.max(0.0)), s.clip)
        }
        Primitive::Glyph(g) => {
            let em = crate::text::em_size(g.key.font).unwrap_or(1.0e4);
            (Rect::new(g.origin.x - 2.0 * em, g.origin.y - 2.0 * em, 6.0 * em, 4.0 * em), g.clip())
        }
        Primitive::Image(i) => (scene.images[i as usize].bounds, scene.images[i as usize].clip),
        Primitive::Path(p) => {
            let points = scene.points[p.first as usize..][..p.len as usize].iter();
            (around(points.fold(EMPTY, |b, v| union(b, [v.x, v.y, v.x, v.y]))), p.clip)
        }
        Primitive::Shape(s) => {
            let edges = scene.edges[s.first as usize..][..s.len as usize].iter();
            (around(edges.fold(EMPTY, |b, &[x0, y0, x1, y1]| union(b, [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]))), s.clip())
        }
        Primitive::BackdropBlur(i) => {
            let b = &scene.blurs[i as usize];
            (grown(b.bounds, 3.0 * b.radius), b.clip)
        }
        Primitive::Begin(e) => whole(scene.effects[e as usize].clip),
        Primitive::Retained(i) => whole(scene.retained[i as usize].clip),
        Primitive::End(_) => return NOTHING,
    };
    r.intersect(&scene.clips[clip.0 as usize].rect)
}

/// Whether nothing painted after `lift` comes near what it covers.
fn clear_after(scene: &Scene, lift: &Lift, lifts: &[Lift]) -> bool {
    let s = lift.swept;
    let touches = |b: Rect| !b.is_empty() && b.x <= s.x + s.w && s.x <= b.x + b.w && b.y <= s.y + s.h && s.y <= b.y + b.h;
    let mut i = lift.range.end;
    while let Some(prim) = scene.primitives.get(i).filter(|_| !s.is_empty()) {
        let b = match *prim {
            Primitive::Begin(e) if animated(&scene.effects[e as usize]) => {
                let other = lifts.iter().find(|l| l.effect == e).expect("every spinner and breath was collected");
                i = other.range.end - 1;
                other.swept
            }
            Primitive::Begin(e) => {
                let (effect, end) = (&scene.effects[e as usize], end_of(scene, i, e));
                if effect.blur == 0.0 && effect.scale == 1.0 && effect.tilt == 0.0 && effect.rotate == 0.0
                    && !scene.primitives[i..end].iter().any(|p| matches!(p, Primitive::BackdropBlur(_)))
                {
                    NOTHING
                } else {
                    i = end;
                    scene.clips[effect.clip.0 as usize].rect
                }
            }
            _ if in_hole(scene, prim, s) => NOTHING,
            _ => ink_box(scene, prim),
        };
        if touches(b) {
            return false;
        }
        i += 1;
    }
    true
}

/// Whether `s` lies in the hole of a quad that paints only its border.
fn in_hole(scene: &Scene, prim: &Primitive, s: Rect) -> bool {
    let Primitive::Quad(i) = *prim else { return false };
    let q = &scene.quads[i as usize];
    let round = 2.0 * q.radii.into_iter().fold(0.0, f32::max);
    let [top, right, bottom, left] = q.border.map(|w| w.max(0.0) + 2.0 + round);
    q.bg.a == 0.0 && q.gradient == 0
        && q.bounds.x + left < s.x && s.x + s.w < q.bounds.x + q.bounds.w - right
        && q.bounds.y + top < s.y && s.y + s.h < q.bounds.y + q.bounds.h - bottom
}

/// Refills `out` with what `lift.range` holds, between its `Begin` and `End`, as a scene of its own
/// moved by `-origin`: a whole number of device pixels, in points.
pub(crate) fn extract(scene: &Scene, range: Range<usize>, origin: Point, out: &mut Scene) {
    out.clear();
    let Primitive::Begin(e) = scene.primitives[range.start] else { unreachable!("a lift starts at its effect") };
    let effect = &scene.effects[e as usize];
    let (dx, dy) = (-origin.x, -origin.y);
    let at = |p: Point| Point { x: p.x + dx, y: p.y + dy };
    for clip in &scene.clips[effect.clips.0 as usize..effect.clips.1 as usize] {
        out.clip(Clip {
            rect: clip.rect.offset(dx, dy),
            rounded: clip.rounded.map(|r| RoundedRect { rect: r.rect.offset(dx, dy), ..r }),
            fades: clip.fades.map(|f| f.map(|f| Fade { rect: f.rect.offset(dx, dy), ..f })),
        });
    }
    for f in &scene.fills[effect.fills.0 as usize..effect.fills.1 as usize] {
        out.fill(f.gradient, f.bounds.offset(dx, dy));
    }
    let id = |c: ClipId| if c == ClipId::NONE { c } else { ClipId(c.0 - effect.clips.0 + 1) };
    let fill = |g: u32| if g == 0 { 0 } else { g - effect.fills.0 };
    for prim in &scene.primitives[range.start + 1..range.end - 1] {
        match *prim {
            Primitive::Solid { bounds, radius, bg, clip } => {
                out.solid(bounds.offset(dx, dy), radius, clip.curve(), scene.color(bg, clip.rich()), id(clip.clip()));
            }
            Primitive::Quad(i) => {
                let q = scene.quads[i as usize];
                out.primitives.push(Primitive::Quad(out.quads.len() as u32));
                out.quads.push(Quad { bounds: q.bounds.offset(dx, dy), gradient: fill(q.gradient), clip: id(q.clip), ..q });
            }
            Primitive::Shadow(i) => {
                let s = scene.shadows[i as usize];
                out.shadow(Shadow { bounds: s.bounds.offset(dx, dy), clip: id(s.clip), ..s });
            }
            Primitive::Glyph(g) => {
                out.glyph(Glyph { key: g.key, origin: at(g.origin), color: scene.color(g.color, g.rich()), clip: id(g.clip()) });
            }
            Primitive::Image(i) => {
                let mut image = scene.images[i as usize];
                (image.bounds, image.clip) = (image.bounds.offset(dx, dy), id(image.clip));
                out.image(image);
            }
            Primitive::Path(p) => {
                let first = out.points.len();
                out.path(&scene.points[p.first as usize..][..p.len as usize], p.color, id(p.clip));
                out.points[first..].iter_mut().for_each(|v| *v = at(*v));
            }
            Primitive::Shape(s) => {
                let (first, color) = (out.edges.len(), scene.color(s.color, s.rich()));
                out.shape(&scene.edges[s.first as usize..][..s.len as usize], s.rule(), color, fill(s.gradient), id(s.clip()));
                out.edges[first..].iter_mut().for_each(|e| *e = [e[0] + dx, e[1] + dy, e[2] + dx, e[3] + dy]);
            }
            Primitive::BackdropBlur(_) | Primitive::Begin(_) | Primitive::End(_) | Primitive::Retained(_) => unreachable!("a lifted picture holds none"),
        }
    }
}
