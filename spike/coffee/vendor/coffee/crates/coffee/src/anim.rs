//! Transitions: when a node with `.transition(spring)` gets a new style, Coffee animates from what's
//! on screen to the new style instead of jumping. Render only states the target.

use crate::node::Tree;
use crate::paint::n_id;
use crate::style::{Color, Len, Shadow, Spring, Style};
use std::cell::Cell;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hash, Hasher};

/// Progress 0→1 of a spring released at t=0, after `t` seconds. Overshoots past 1 when damping < 1.
pub(crate) fn spring_progress(spring: Spring, t: f32) -> f32 {
    if spring.duration <= 0.0 || t >= spring.duration * 4.0 {
        return 1.0;
    }
    let w = std::f32::consts::TAU / spring.duration;
    let z = spring.damping.clamp(0.05, 1.0);
    if z >= 1.0 {
        1.0 - (-w * t).exp() * (1.0 + w * t)
    } else {
        let wd = w * (1.0 - z * z).sqrt();
        1.0 - (-z * w * t).exp() * ((wd * t).cos() + (z * w / wd) * (wd * t).sin())
    }
}

/// True once the spring is visually at rest.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn settled(spring: Spring, t: f32) -> bool {
    Progress::default().settled(spring, t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    let mut alpha = lerp(a.a, b.a, t);
    if a.a >= 0.0 && b.a >= 0.0 {
        alpha = alpha.max(0.0);
    } else if a.a <= 0.0 && b.a <= 0.0 {
        alpha = alpha.min(0.0);
    }
    Color { r: lerp(a.r, b.r, t), g: lerp(a.g, b.g, t), b: lerp(a.b, b.b, t), a: alpha }
}

fn lerp_len(a: Len, b: Len, t: f32) -> Len {
    match (a, b) {
        (Len::Px(x), Len::Px(y)) => Len::Px(lerp(x, y, t)),
        (Len::Frac(x), Len::Frac(y)) => Len::Frac(lerp(x, y, t)),
        _ => b,
    }
}

fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    std::array::from_fn(|i| lerp(a[i], b[i], t))
}

const WIDTH: u32 = 1 << 0;
const BG: u32 = 1 << 1;
const OPACITY: u32 = 1 << 2;
const COLOR: u32 = 1 << 3;
const HEIGHT: u32 = 1 << 4;
const MIN_W: u32 = 1 << 5;
const MIN_H: u32 = 1 << 6;
const MAX_W: u32 = 1 << 7;
const MAX_H: u32 = 1 << 8;
const PAD: u32 = 1 << 9;
const MARGIN: u32 = 1 << 10;
const GAP: u32 = 1 << 11;
const INSET: u32 = 1 << 12;
const BORDER: u32 = 1 << 13;
const BORDER_COLOR: u32 = 1 << 14;
const RADIUS: u32 = 1 << 15;
const SHADOW: u32 = 1 << 16;
const BLUR: u32 = 1 << 17;
const FONT_SIZE: u32 = 1 << 18;
const EFFECT: u32 = 1 << 19;

/// Endpoints stay fixed until a retarget. Skip a group only if interpolating it
/// would reproduce the target bits at *every* finite progress (even overshoot).
fn dirty_fields(a: &Style, b: &Style) -> u32 {
    fn changes(x: f32, y: f32) -> u32 {
        (x.to_bits() ^ y.to_bits()) | u32::from(!y.is_finite()) | u32::from(y.to_bits() == (-0.0_f32).to_bits())
    }
    fn dirty(x: f32, y: f32) -> bool { changes(x, y) != 0 }
    fn len(a: Len, b: Len) -> bool {
        match (a, b) {
            (Len::Px(x), Len::Px(y)) | (Len::Frac(x), Len::Frac(y)) => dirty(x, y),
            _ => false,
        }
    }
    fn four(a: [f32; 4], b: [f32; 4]) -> bool {
        (0..4).fold(0, |mask, i| mask | changes(a[i], b[i])) != 0
    }
    fn color(a: Color, b: Color) -> bool {
        four([a.r, a.g, a.b, a.a], [b.r, b.g, b.b, b.a])
    }
    let mut mask = 0;
    if len(a.w, b.w) { mask |= WIDTH; }
    if color(a.bg, b.bg) { mask |= BG; }
    if dirty(a.opacity, b.opacity) { mask |= OPACITY; }
    if color(a.color, b.color) { mask |= COLOR; }
    if len(a.h, b.h) { mask |= HEIGHT; }
    if len(a.min_w, b.min_w) { mask |= MIN_W; }
    if len(a.min_h, b.min_h) { mask |= MIN_H; }
    if len(a.max_w, b.max_w) { mask |= MAX_W; }
    if len(a.max_h, b.max_h) { mask |= MAX_H; }
    if four(a.pad, b.pad) { mask |= PAD; }
    if four(a.margin, b.margin) { mask |= MARGIN; }
    if dirty(a.gap_x, b.gap_x) || dirty(a.gap_y, b.gap_y) { mask |= GAP; }
    if (0..4).any(|i| matches!((a.inset.get(i), b.inset.get(i)), (Some(x), Some(y)) if dirty(x, y))) { mask |= INSET; }
    if four(a.border, b.border) { mask |= BORDER; }
    if color(a.border_color, b.border_color) { mask |= BORDER_COLOR; }
    if four(a.radius, b.radius) { mask |= RADIUS; }
    let (x, y) = (a.shadow, b.shadow);
    if four([x.x, x.y, x.blur, x.spread], [y.x, y.y, y.blur, y.spread]) || color(x.color, y.color) { mask |= SHADOW; }
    if dirty(a.backdrop_blur, b.backdrop_blur) { mask |= BLUR; }
    if dirty(a.font_size, b.font_size) { mask |= FONT_SIZE; }
    if four([a.content_blur, a.scale, a.tilt_x, a.rotate], [b.content_blur, b.scale, b.tilt_x, b.rotate])
        || dirty(a.offset[0], b.offset[0]) || dirty(a.offset[1], b.offset[1]) { mask |= EFFECT; }
    mask
}

/// `b` with each moving property taken `t` of the way from `a`. Everything else snaps to `b`.
fn lerp_style_masked(a: &Style, b: &Style, t: f32, mask: u32) -> Style {
    let mask = if t.is_finite() { mask } else { u32::MAX };
    let mut s = *b;
    if mask & WIDTH != 0 { s.w = lerp_len(a.w, b.w, t); }
    if mask & BG != 0 { s.bg = lerp_color(a.bg, b.bg, t); }
    if mask & OPACITY != 0 { s.opacity = lerp(a.opacity, b.opacity, t); }
    if mask & COLOR != 0 { s.color = lerp_color(a.color, b.color, t); }
    if mask & !(WIDTH | BG | OPACITY | COLOR) == 0 { return s; }
    if mask & HEIGHT != 0 { s.h = lerp_len(a.h, b.h, t); }
    if mask & MIN_W != 0 { s.min_w = lerp_len(a.min_w, b.min_w, t); }
    if mask & MIN_H != 0 { s.min_h = lerp_len(a.min_h, b.min_h, t); }
    if mask & MAX_W != 0 { s.max_w = lerp_len(a.max_w, b.max_w, t); }
    if mask & MAX_H != 0 { s.max_h = lerp_len(a.max_h, b.max_h, t); }
    if mask & PAD != 0 { s.pad = lerp4(a.pad, b.pad, t); }
    if mask & MARGIN != 0 { s.margin = lerp4(a.margin, b.margin, t); }
    if mask & GAP != 0 {
        s.gap_x = lerp(a.gap_x, b.gap_x, t);
        s.gap_y = lerp(a.gap_y, b.gap_y, t);
    }
    if mask & INSET != 0 {
        s.inset = std::array::from_fn(|i| match (a.inset.get(i), b.inset.get(i)) {
            (Some(x), Some(y)) => Some(lerp(x, y, t)),
            (_, y) => y,
        })
        .into();
    }
    if mask & BORDER != 0 { s.border = lerp4(a.border, b.border, t); }
    if mask & BORDER_COLOR != 0 { s.border_color = lerp_color(a.border_color, b.border_color, t); }
    if mask & RADIUS != 0 {
        let cap = match (s.w, s.h) {
            (Len::Px(w), Len::Px(h)) => Some(0.5 * w.min(h).max(0.0)),
            (Len::Auto, Len::Px(h)) => Some(0.5 * h.max(0.0)),
            (Len::Px(w), Len::Auto) => Some(0.5 * w.max(0.0)),
            _ => None,
        };
        let fin = |r: f32| if r.is_finite() { Some(r) } else { cap };
        s.radius = std::array::from_fn(|i| match (fin(a.radius[i]), fin(b.radius[i])) {
            (Some(x), Some(y)) => lerp(x, y, t),
            _ => b.radius[i],
        });
    }
    if mask & SHADOW != 0 {
        s.shadow = Shadow {
            x: lerp(a.shadow.x, b.shadow.x, t),
            y: lerp(a.shadow.y, b.shadow.y, t),
            blur: lerp(a.shadow.blur, b.shadow.blur, t),
            spread: lerp(a.shadow.spread, b.shadow.spread, t),
            color: lerp_color(a.shadow.color, b.shadow.color, t),
        };
    }
    if mask & BLUR != 0 { s.backdrop_blur = lerp(a.backdrop_blur, b.backdrop_blur, t); }
    if mask & EFFECT != 0 {
        s.content_blur = lerp(a.content_blur, b.content_blur, t);
        s.scale = lerp(a.scale, b.scale, t);
        s.tilt_x = lerp(a.tilt_x, b.tilt_x, t);
        s.rotate = lerp(a.rotate, b.rotate, t);
        s.offset = [lerp(a.offset[0], b.offset[0], t), lerp(a.offset[1], b.offset[1], t)];
    }
    if mask & FONT_SIZE != 0 { s.font_size = lerp(a.font_size, b.font_size, t); }
    s
}

#[inline]
fn same4(x: [f32; 4], y: [f32; 4]) -> bool {
    (0..4).fold(true, |ok, i| ok & (x[i] == y[i]))
}

/// Compare the actual displayed styles, not just the spring endpoints: a node
/// can share its animation key or be landing on the target after retirement.
fn same_except_paint_and_w(a: &Style, b: &Style) -> bool {
    fn rgba(c: Color) -> [f32; 4] { [c.r, c.g, c.b, c.a] }
    macro_rules! compare {
        ($($four:ident),*; $($paint:ident),*; $($field:ident),*) => {{
            let Style {
                w: _, radius: _, shadow: _, tint: _, opacity: _, backdrop_blur: _,
                $($four: _,)* $($paint: _,)* $($field: _,)*
            } = a;
            let s = b.shadow;
            let shadow = [s.x, s.y, s.blur, s.spread];
            $(a.$field == b.$field &&)* (
                $(same4(a.$four, b.$four) &)* $(same4(rgba(b.$paint), rgba(b.$paint)) &)*
                same4(rgba(a.tint), rgba(b.tint)) & same4(b.radius, b.radius)
                & same4(shadow, shadow) & same4(rgba(s.color), rgba(s.color))
                & !b.opacity.is_nan() & !b.backdrop_blur.is_nan()
            )
        }};
    }
    compare!(pad, margin, fade, fade_strength, border; bg, color, border_color;
        h, min_w, min_h, max_w, max_h, grow, shrink, gap_x, gap_y, aspect,
        gradient, font, font_size, weight, tracking, line_height,
        content_blur, scale, scale_anchor, tilt_x, rotate, motion, offset, stroke, selection_color, caret_color, caret_height, cursor, transition, inset, dir, lines,
        align, justify, align_self, position, overflow, curve, fit, italic, text_align, font_smoothing, flags)
}

/// Can this tick leave the previous layout in place? The only geometry we
/// write here is a terminal box's width, never a child of a cull table. No
/// ancestor bounds, scroll sizes or siblings may depend on the change.
pub(crate) fn patch_tick(tree: &mut crate::node::Tree, i: usize, next: &Style, scale: f32) -> bool {
    use crate::node::{Kind, NONE};
    use crate::style::{Align, Dir, Justify, Overflow, Position};
    let n = &tree.nodes[i];
    let s = &n.style;
    if !same_except_paint_and_w(s, next) { return false; }
    if s.w == next.w { return true; }
    let (Len::Px(old), Len::Px(w)) = (s.w, next.w) else { return false };
    if !w.is_finite() || w <= 0.0 || old <= 0.0
        || !matches!(n.kind(tree), Kind::Box) || n.first_child != NONE || n.next != NONE || n.parent == NONE
        || s.position != Position::Relative || s.aspect != 0.0 || s.grow != 0.0 || s.overflow != Overflow::Visible
        || s.min_w != Len::Auto || s.max_w != Len::Auto || !matches!(s.h, Len::Px(h) if h.is_finite() && h > 0.0)
        || !same4(s.margin, [0.0; 4]) || (tree.has_effects && tree.effect(i as u32))
    { return false; }
    let row = &tree.nodes[n.parent as usize];
    let r = &row.style;
    if !matches!(row.kind(tree), Kind::Box) || r.dir != Dir::Row || r.justify != Justify::Start
        || r.overflow != Overflow::Visible || !matches!(r.h, Len::Px(h) if h.is_finite() && h > 0.0)
        || !same4(r.pad, [0.0; 4]) || !same4(r.border, [0.0; 4]) || !r.gap_x.is_finite() || r.gap_x < 0.0
    { return false; }
    let mut pos = n.parent;
    loop {
        let node = &tree.nodes[pos as usize];
        let a = &node.style;
        if a.position != Position::Relative || a.aspect != 0.0 || a.flags & Style::WRAP != 0 { return false; }
        if pos == tree.root {
            if a.w == Len::Auto || a.h == Len::Auto { return false; }
            break;
        }
        let Some(p) = tree.nodes.get(node.parent as usize) else { return false };
        if !matches!(p.kind(tree), Kind::Box) || p.style.overflow != Overflow::Visible { return false; }
        let (main, cross) = match p.style.dir {
            Dir::Row => (a.w, a.h), Dir::Col => (a.h, a.w), Dir::Stack => return false,
        };
        if (main == Len::Auto && a.grow <= 0.0) || (cross == Len::Auto && a.align_self.unwrap_or(p.style.align) != Align::Stretch) {
            return false;
        }
        pos = node.parent;
    }
    let rect = tree.rects[i];
    let parent = tree.rects[n.parent as usize];
    let mut available = parent.w;
    let mut used = 0.0;
    if row.first_child != i as u32 {
        let j = row.first_child as usize;
        let label = &tree.nodes[j];
        let Kind::Text(text) = label.kind(tree) else { return false };
        let l = &label.style;
        if label.next != i as u32 || label.first_child != NONE || l.position != Position::Relative
            || l.grow != 0.0 || l.aspect != 0.0 || l.w != Len::Auto || l.min_w != Len::Auto || l.max_w != Len::Auto
            || !same4(l.pad, [0.0; 4]) || !same4(l.border, [0.0; 4]) || !same4(l.margin, [0.0; 4])
        { return false; }
        let natural = crate::text::measure_node(label.text_memo(tree), tree.str(text), l, Some(f32::INFINITY), scale).w;
        used = if crate::style::lengths_round() { natural.ceil() } else { natural };
        if used.to_bits() != tree.rects[j].w.to_bits() { return false; }
        available -= r.gap_x;
    }
    let widest = old.max(w);
    if rect.w != old || !(used + widest < available && rect.x + widest <= parent.x + parent.w)
        || (parent.x + parent.w) - parent.x != parent.w || tree.bounds[n.parent as usize] != parent
    { return false; }
    tree.rects[i].w = w;
    tree.bounds[i] = tree.rects[i];
    true
}

struct Anim {
    from: Style,
    to: Style,
    dirty: u32,
    start: f64,
    spring: Spring,
    /// Seeded by a hot update's morph rather than by the node's own `.transition(..)`.
    morph: bool,
}

/// A node's identity for animation: the view slot it's in, and its id there (`node_ids`).
pub(crate) type AnimId = (u32, u64);

/// A node `animate` follows: its index in its view's tree, and its id there.
pub(crate) type Tracked = (u32, u64);

/// The ids of a view's nodes, by index: a node's key, or without one a hash of its place under its
/// parent, so nodes coming and going elsewhere in the tree don't change it.
pub(crate) fn node_ids(tree: &Tree, ids: &mut Vec<u64>) {
    fn children(tree: &Tree, parent: u32, ids: &mut [u64]) {
        for (i, c) in tree.children(parent).enumerate() {
            ids[c as usize] = n_id(tree.nodes[c as usize].extra(tree).key, ids[parent as usize], i as u64);
            children(tree, c, ids);
        }
    }
    ids.clear();
    ids.extend(0..tree.nodes.len() as u64);
    if let Some(root) = tree.nodes.get(tree.root as usize) {
        ids[tree.root as usize] = n_id(root.extra(tree).key, 0, 0);
        children(tree, tree.root, ids);
    }
}

/// The node component is already a hash or an index. Mix in the view before
/// using the same integer hasher as window keys; equality still checks both.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key(AnimId);

impl Hash for Key {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        let (view, node) = self.0;
        state.write_u64(node ^ (u64::from(view) << 32));
    }
}

type AnimMap<V> = HashMap<Key, V, BuildHasherDefault<crate::app::KeyHasher>>;

/// Allocated only on a hot update. Like the view slots, indexed by view id.
#[derive(Clone, Copy, Default)]
struct Morphs {
    active: usize,
    seeded: bool,
}

/// Adjacent transitions often have identical response, damping and start time.
/// Share only an exact sample, including the sign of zero and any NaN payload.
#[derive(Default)]
struct Progress(Cell<Option<([u32; 3], f32)>>);

impl Progress {
    fn settled(&self, s: Spring, t: f32) -> bool {
        t >= s.duration * 4.0 || (t > s.duration * 0.5 && (1.0 - self.sample(s, t)).abs() < 0.0005)
    }

    #[inline]
    fn sample(&self, s: Spring, t: f32) -> f32 {
        let key = [s.duration.to_bits(), s.damping.to_bits(), t.to_bits()];
        if let Some((prev, p)) = self.0.get() && prev == key {
            return p;
        }
        let p = spring_progress(s, t);
        self.0.set(Some((key, p)));
        p
    }
}

impl Anim {
    fn at(&self, now: f64, progress: &Progress) -> Style {
        let t = progress.sample(self.spring, (now - self.start) as f32);
        lerp_style_masked(&self.from, &self.to, t, self.dirty)
    }
}

/// Running transitions by node id.
#[derive(Default)]
pub(crate) struct Animations {
    anims: AnimMap<Anim>,
    /// The last target seen per node, so a change can be detected.
    targets: AnimMap<Style>,
    /// A fresh render probes *every* node for a previous transition. Reject
    /// definite misses before touching a bucket containing a full Style.
    target_bits: u64,
    /// Nodes without a transition whose hot-update morph has landed: their targets go at the next
    /// `end_frame`, once the frame after the landing drew them exactly on target.
    landed: Vec<AnimId>,
    /// Hot updates seed after the first paint, even on an otherwise static tree.
    /// Re-index those views once, not on every frame of the morph.
    morphs: Vec<Morphs>,
    progress: Progress,
    /// `track`'s scratch: every node's id, and the nodes tracked before.
    ids: Vec<u64>,
    before: Vec<Tracked>,
}

impl Animations {
    #[inline(never)]
    fn running(map: &AnimMap<Anim>, id: AnimId) -> Option<&Anim> {
        map.get(&Key(id))
    }

    #[inline]
    fn target_bit((_, node): AnimId) -> u64 {
        1 << (node & 63)
    }

    /// Fills `nodes` with the nodes of `view`'s new `tree` to observe, in tree order, and forgets
    /// those it held that are no longer among them: a node that comes back starts at its own style.
    pub fn track(&mut self, view: u32, tree: &Tree, nodes: &mut Vec<Tracked>) {
        if !tree.has_transitions && nodes.is_empty() && !self.has_morphs_for(view) {
            return;
        }
        let mut ids = std::mem::take(&mut self.ids);
        node_ids(tree, &mut ids);
        self.before.clear();
        self.before.append(nodes);
        for (i, n) in tree.nodes.iter().enumerate() {
            if n.style.transition != Spring::NONE || self.target((view, ids[i])).is_some() {
                nodes.push((i as u32, ids[i]));
            }
        }
        if !self.before.iter().map(|n| n.1).eq(nodes.iter().map(|n| n.1)) {
            ids.clear();
            ids.extend(nodes.iter().map(|n| n.1));
            ids.sort_unstable();
            for &(_, id) in self.before.iter().filter(|n| ids.binary_search(&n.1).is_err()) {
                let key = Key((view, id));
                self.targets.remove(&key);
                if self.anims.remove(&key).is_some_and(|a| a.morph) {
                    self.morphs[view as usize].active -= 1;
                }
            }
            if self.targets.is_empty() { self.target_bits = 0; }
        }
        self.ids = ids;
    }

    /// Called with a node's freshly rendered style. Returns the style to lay out and draw now.
    pub fn observe(&mut self, id: AnimId, target: &Style, now: f64) -> Style {
        self.target_bits |= Self::target_bit(id);
        let Some(prev) = self.targets.insert(Key(id), *target) else { return *target };
        let slot = self.anims.get_mut(&Key(id));
        let running = slot.as_deref();
        if prev == *target {
            return running.map_or(*target, |a| a.at(now, &self.progress));
        }
        let mut spring = target.transition;
        let mut morph = false;
        if let Some(a) = running.filter(|a| a.morph) {
            if spring == Spring::NONE {
                (spring, morph) = (a.spring, true);
            } else {
                self.morphs[id.0 as usize].active -= 1;
            }
        }
        let from = running.map_or(prev, |a| a.at(now, &self.progress));
        let dirty = dirty_fields(&from, target);
        let next = Anim { from, to: *target, dirty, start: now, spring, morph };
        let style = next.at(now, &self.progress);
        if let Some(a) = slot {
            *a = next;
        } else {
            self.anims.insert(Key(id), next);
        }
        style
    }

    /// Animates node `id` from `from` to `to` with `spring`, starting at `now`, whatever its own
    /// transition: a hot update morphing what the old build drew into what the new one renders.
    #[cfg(target_os = "macos")]
    pub fn seed_morph(&mut self, id: AnimId, from: Style, to: Style, now: f64, spring: Spring) {
        let view = id.0 as usize;
        if self.morphs.len() <= view {
            self.morphs.resize(view + 1, Morphs::default());
        }
        self.morphs[view].seeded = true;
        if !Self::running(&self.anims, id).is_some_and(|a| a.morph) {
            self.morphs[view].active += 1;
        }
        self.target_bits |= Self::target_bit(id);
        self.targets.insert(Key(id), to);
        self.landed.retain(|l| *l != id);
        self.anims.insert(Key(id), Anim { dirty: dirty_fields(&from, &to), from, to, start: now, spring, morph: true });
    }

    /// The style an animating node shows at `now`, or None if it isn't animating.
    pub fn current(&self, id: AnimId, now: f64) -> Option<Style> {
        Self::running(&self.anims, id).map(|a| a.at(now, &self.progress))
    }

    /// True while any transition is in flight.
    #[inline]
    pub fn active(&self) -> bool {
        !self.anims.is_empty()
    }

    /// Includes settled targets, which a fresh render can change even after removing a transition.
    #[inline]
    pub(crate) fn has_targets(&self) -> bool {
        !self.targets.is_empty()
    }

    #[inline]
    pub(crate) fn take_seeded(&mut self, view: u32) -> bool {
        self.morphs.get_mut(view as usize).is_some_and(|m| std::mem::take(&mut m.seeded))
    }

    #[inline]
    pub(crate) fn has_morphs_for(&self, view: u32) -> bool {
        self.morphs.get(view as usize).is_some_and(|m| m.active != 0)
    }

    /// True while this node's transition is in flight.
    #[inline]
    pub fn animating(&self, id: AnimId) -> bool {
        Self::running(&self.anims, id).is_some()
    }

    /// The last rendered style of an animated node.
    #[inline(always)]
    pub fn target(&self, id: AnimId) -> Option<&Style> {
        if self.target_bits & Self::target_bit(id) == 0 { return None; }
        Self::lookup(&self.targets, id)
    }

    #[inline(never)]
    fn lookup(map: &AnimMap<Style>, id: AnimId) -> Option<&Style> {
        map.get(&Key(id))
    }

    /// Drops animations that have settled. A morph that settles on a node with no transition of
    /// its own lets go of the node's target too, one frame later, so a node that never asked to
    /// animate costs nothing again once it has landed. Returns whether any
    /// transitions were active *before* this tick, including those just settled.
    #[inline]
    pub fn end_frame(&mut self, now: f64) -> bool {
        let active = self.active();
        if active || !self.landed.is_empty() {
            self.retire(now);
        }
        active
    }

    fn retire(&mut self, now: f64) {
        for id in self.landed.drain(..) {
            let key = Key(id);
            if Self::running(&self.anims, id).is_none() && Self::lookup(&self.targets, id).is_some_and(|t| t.transition == Spring::NONE) {
                self.targets.remove(&key);
            }
        }
        if self.targets.is_empty() { self.target_bits = 0; }
        let landed = &mut self.landed;
        self.anims.retain(|&Key(id), a| {
            let done = self.progress.settled(a.spring, (now - a.start) as f32);
            if done && a.morph {
                self.morphs[id.0 as usize].active -= 1;
                landed.push(id);
            }
            !done
        });
    }

    /// Forgets a released view's nodes, so whatever takes its slot next starts fresh.
    pub fn forget_view(&mut self, view: u32) {
        self.anims.retain(|&Key(id), _| id.0 != view);
        self.target_bits = 0;
        self.targets.retain(|&Key(id), _| {
            if id.0 == view { return false; }
            self.target_bits |= Self::target_bit(id);
            true
        });
        self.landed.retain(|id| id.0 != view);
        if let Some(m) = self.morphs.get_mut(view as usize) { *m = Morphs::default(); }
    }

    /// How many nodes have a target kept, for checking that a landed morph let go of its nodes.
    #[cfg(target_os = "macos")]
    pub fn tracked(&self) -> usize {
        self.targets.len()
    }
}
