//! Paint: one walk over the laid-out trees of a window, in draw order. It records every visible
//! node as a `FrameNode` (for input and the inspector) and emits scene primitives.

use crate::app::Cx;
use crate::geom::{Point, Rect, Zoom};
use crate::input::{CompactTreeRef, FrameList, FrameNode, Inside, Lens, TreeRef};
#[cfg(not(target_arch = "wasm32"))]
use std::rc::Rc;
#[cfg(not(target_arch = "wasm32"))]
use crate::platform::native::{Overlay, Placement};
use crate::image::{self, Lookup, Source};
use crate::node::{Hit, ImageSrc, Kind, Tree, NONE};
use crate::scene::{self, Clip, ClipId, Scene};
use crate::style::{Color, Curve, Fit, Overflow, Style, TextAlign};
use std::borrow::Cow;

/// Everything paint needs to know about the walk so far.
#[derive(Clone, Copy)]
struct Ctx<'a> {
    parent: u32,
    parent_id: u64,
    /// The rounded rect and both fades stay on the stack of the node that
    /// set the clip. Most children inherit it unchanged.
    clip: &'a Clip,
    clip_id: ClipId,
    /// One shared input clip slot, independent of either scene.
    clip_slot: u32,
    /// Product of the ancestors' opacities.
    opacity: f32,
    /// Total scroll offset of the enclosing scroll containers, subtracted from layout rects.
    scroll_x: f32,
    scroll_y: f32,
    /// Inside a `.passthrough()` node, so only what's interactive is a hit target.
    passthrough: bool,
    /// Inside an `.above_native()` node: paints into the upper scene, whose clips `clip_id` names.
    upper: bool,
    /// One more than the innermost effect in play's index in `Out::lenses`, 0 for none. Inside one, `clip`
    /// and every rect are as if nothing were rotated or scaled.
    lens: u32,
}

impl Ctx<'_> {
    fn child(self, parent: u32, parent_id: u64, opacity: f32, hit: Hit) -> Self {
        let passthrough = hit == Hit::Pass || (self.passthrough && hit != Hit::Opaque);
        Self { parent, parent_id, opacity, passthrough, ..self }
    }
}

/// The id of child `salt` of node `parent`: a 64-bit mix (splitmix64's finalizer), stable for
/// the run. Paint computes one per node per frame, so it's a few multiplies, not SipHash.
fn child_id(parent: u64, salt: u64) -> u64 {
    let mut x = parent.rotate_left(17) ^ salt.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    (x ^ (x >> 31)) | 1
}

/// The node id of the `repeat`th scroll container on key `key`, which can't be any child's, since
/// children hash off the key with their index.
pub(crate) fn repeat_id(key: u64, repeat: u32) -> u64 {
    if repeat == 0 { key } else { child_id(key, u64::MAX - repeat as u64) }
}

/// A container with at least this many children keeps a table of them for culling.
const BIG: usize = 64;

/// Card slots kept beyond the first viewport: the cards a fast scroll replaces
/// while the presented scene still holds them. Other slots borrow from these.
#[cfg(target_os = "macos")]
const CARD_SPARES: usize = 16;

/// The children of a container with many, in order, as the cull reads them, so a scrolling frame
/// steps over the offscreen ones with layout's bounds alone: walking them node by node would read
/// each one's NodeData, a cache miss each. Built from the tree on the second walk. A
/// layout-identical rebuild can keep the geometry but not cached ink.
#[derive(Default)]
pub(crate) struct BigKids {
    /// 0 when free: no painted tree has serial 0.
    serial: u32,
    view: u32,
    idx: u32,
    /// The paint pass that last used it.
    pass: u64,
    /// `kids` is filled: the build was walked before.
    ready: bool,
    kids: Vec<Kid>,
    /// The build fixes the children, but only this layout fixes the order of their bounds.
    laid: u64,
    sorted_y: bool,
    tops: Vec<f32>,
    prefix_height: Vec<f32>,
    first_nonleaf: u32,
    nonleaf_end: u32,
    /// Lazy reverse index of non-leaf child ids. Keys, unlike geometry, can
    /// change on a layout-identical build. Implicit ids depend on the parent.
    id_parent: u64,
    id_slots: Vec<u32>,
    #[cfg(not(target_arch = "wasm32"))]
    rows: Vec<Row>,
}

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static FONT_EPOCH: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn fonts_freed() {
    FONT_EPOCH.set(FONT_EPOCH.get().wrapping_add(1));
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct Row {
    index: usize,
    parent_id: u64,
    view: CompactTreeRef,
    serial: u32,
    scale: f32,
    scroll: Point,
    font_epoch: u64,
    passive: bool,
    /// A mixed control row recorded at rest may have fractional flex edges
    /// and padded text. It can replay only at that exact scroll position.
    fixed: bool,
    /// Captured ids for interactive rows and embedded views. Passive rows
    /// have no overlays to invalidate and leave this zero.
    hover_ids: u64,
    /// First device-pixel bottom (or baseline tie) at capture. Only a
    /// BigKids or item row uses this to replay across the top of its clip.
    first_bottom: f32,
    /// A non-whole recording with wrapped text cannot replay across either clip edge.
    wrapped: bool,
    /// Minimum clip top hiding every CPU-snapped half tie crossing zero.
    tie_top: f32,
    nodes: Rc<Vec<crate::input::LocalNode>>,
    chunk: Rc<scene::RetainedChunk>,
}

/// The few distinct symbols one retained row may draw, with their cache entries.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
struct Symbols {
    len: u8,
    drawn: [(u64, scene::ImageId); 6],
}

#[cfg(not(target_arch = "wasm32"))]
impl Default for Symbols {
    fn default() -> Self {
        Symbols { len: 0, drawn: [(0, scene::ImageId { index: 0, generation: 0 }); 6] }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Symbols {
    fn add(&mut self, symbol: (u64, scene::ImageId)) -> bool {
        let n = self.len as usize;
        if self.drawn[..n].contains(&symbol) { return true; }
        if n == self.drawn.len() { return false; }
        self.drawn[n] = symbol;
        self.len += 1;
        true
    }
}

/// Reused by whole recordings and cut replays, so neither allocates once warm.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct Scratch {
    /// The `[y, h]` of the node behind each primitive of a whole recording.
    owners: Vec<[f32; 2]>,
    /// Row index to flat index in the frame, NONE for a node a cut replay leaves out.
    flat: Vec<u32>,
    /// The first primitive of the row being recorded in the current scene.
    first: usize,
}

#[cfg(not(target_arch = "wasm32"))]
thread_local! {
    static SCRATCH: std::cell::RefCell<Scratch> = std::cell::RefCell::default();
}

/// Rows at least this tall (points) spend many frames cut by their clip: record
/// them whole, so they replay there too. Short passive labels can also benefit.
#[cfg(not(target_arch = "wasm32"))]
const WHOLE: f32 = 128.0;

/// Row slots are capped at 128; a failed whole proof needs no extra Kid storage.
#[cfg(not(target_arch = "wasm32"))]
const IMPURE: u8 = u8::MAX - 1;

/// Room for a whole row of `n` and its similar neighbours (a digit more here and
/// there), so recording the next one into the same tape doesn't reallocate.
#[cfg(not(target_arch = "wasm32"))]
fn room(n: usize) -> usize {
    if n <= 4 { n } else { (n + n / 8).next_multiple_of(8) }
}

#[cfg(not(target_arch = "wasm32"))]
fn reserve_room<T>(v: &mut Vec<T>, n: usize) {
    if v.capacity() < n { reserve_exact(v, room(n)); }
}

#[cfg(not(target_arch = "wasm32"))]
fn reserve_exact<T>(v: &mut Vec<T>, n: usize) {
    if v.capacity() < n { v.reserve_exact(n - v.len()); }
}

#[cfg(not(target_arch = "wasm32"))]
impl Row {
    const SHORT_INK: usize = 32;

    fn id_bloom(&self) -> u64 {
        self.nodes.iter().fold(0, |mask, n| mask | id_bit(n.id()))
    }

    /// A bloom hit can be a collision or an unstyled ancestor of the hit.
    /// Test every matching key (including duplicate explicit keys).
    fn hot_overlay(&self, tree: &Tree, input: &crate::input::InputState, out: &Out) -> bool {
        out.hot_bloom & self.hover_ids != 0 && self.nodes.iter().any(|n| {
            if !out.hot(n.id(), input) { return false; }
            let extra = tree.nodes[n.idx()].extra(tree);
            input.pressed == Some(n.id()) || extra.hover != NONE || extra.active != NONE
        })
    }

    /// Only the root of a short run of direct text leaves may have a changing
    /// overlay. A hot row (even a keyed span) takes the normal paint path.
    fn cold_labels(tree: &Tree, idx: u32, parent: u64, index: u64, input: &crate::input::InputState) -> bool {
        let hot = |id| input.hovered.contains(&id) || input.pressed == Some(id);
        let id = n_id(tree.nodes[idx as usize].extra(tree).key, parent, index);
        !hot(id) && tree.children(idx).enumerate().all(|(pos, c)| {
            let label = &tree.nodes[c as usize];
            pos < 16 && matches!(label.kind(tree), Kind::Text(_)) && label.first_child == NONE
                && !hot(n_id(label.extra(tree).key, id, pos as u64))
        })
    }

    fn hovered_or_pressed(&self, input: &crate::input::InputState) -> bool {
        self.nodes.iter().any(|n| input.hovered.contains(&n.id()) || input.pressed == Some(n.id()))
    }

    /// After jumping to a different screen of spans, retire the old GPU
    /// leases before compiling the new ones. The presented scene keeps its
    /// immutable ink; the cache slot and unshared hit storage can be reused.
    #[cfg(target_os = "macos")]
    fn retire_line(&mut self) {
        if !self.fixed && self.hover_ids != 0 && !self.whole() && self.nodes.len() > 3 && Rc::strong_count(&self.chunk) > 1 {
            self.chunk.compiled.borrow_mut().invalidate();
            self.chunk = Rc::default();
            self.serial = 0;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn capture(&mut self, ctx: Ctx, scale: f32, tree: &Tree, out: &mut Out, start: usize, first: usize, whole: bool) {
        self.serial = tree.serial;
        self.parent_id = ctx.parent_id;
        self.scale = scale;
        self.tie_top = out.tie_top;
        self.scroll = Point { x: ctx.scroll_x, y: ctx.scroll_y };
        self.font_epoch = FONT_EPOCH.get();
        let chunk = Rc::get_mut(&mut self.chunk).unwrap();
        chunk.symbols.clear();
        chunk.images.clear();
        chunk.owners.clear();
        chunk.compiled.get_mut().invalidate();
        chunk.ink.clear();
        if out.hover_root != NONE {
            let len = out.scene.primitives.len() - first;
            if len <= Self::SHORT_INK { chunk.ink.reserve(Self::SHORT_INK); } else { reserve_room(&mut chunk.ink, len); }
        }
        if self.view.inline_view().is_none() {
            let len = out.scene.primitives.len() - first;
            if len <= 16 { chunk.ink.reserve(16); } else { reserve_room(&mut chunk.ink, len); }
        }
        if whole {
            SCRATCH.with_borrow(|s| {
                let ink = out.scene.primitives.len() - first;
                reserve_room(&mut chunk.ink, ink);
                reserve_room(&mut chunk.owners, ink);
                reserve_exact(Rc::get_mut(&mut self.nodes).unwrap(), out.nodes.len() - start);
                chunk.compiled.get_mut().reserve(ink, room(ink));
                chunk.ink.extend_from_slice(&out.scene.primitives[first..]);
                out.scene.primitives.truncate(first);
                chunk.owners.extend_from_slice(&s.owners);
            });
        } else {
            chunk.ink.extend_from_slice(&out.scene.primitives[first..]);
            out.scene.primitives.truncate(first);
        }
        if out.symbols.len != 0 {
            if !whole {
                let root = tree.rects[tree.root as usize];
                chunk.owners.reserve(chunk.ink.capacity());
                chunk.owners.resize(chunk.ink.len(), [root.y - ctx.scroll_y, root.h]);
            }
            chunk.symbols.extend_from_slice(&out.symbols.drawn[..out.symbols.len as usize]);
            let images = chunk.ink.iter().filter(|p| matches!(p, scene::Primitive::Image(_))).count();
            reserve_exact(&mut chunk.images, images);
            let mut taken = out.scene.images.len();
            for p in &mut chunk.ink {
                if let scene::Primitive::Image(i) = p {
                    taken = taken.min(*i as usize);
                    chunk.images.push(out.scene.images[*i as usize]);
                    *i = chunk.images.len() as u32 - 1;
                }
            }
            out.scene.images.truncate(taken);
        }
        out.nodes.capture(start, Rc::get_mut(&mut self.nodes).unwrap());
    }

    /// Gives an unused row the room `like` took, so recording its twin allocates nothing.
    fn reserve_like(&mut self, like: &Row) {
        let chunk = Rc::get_mut(&mut self.chunk).unwrap();
        reserve_room(&mut chunk.ink, like.chunk.ink.len());
        reserve_exact(&mut chunk.images, like.chunk.images.len());
        reserve_room(&mut chunk.owners, like.chunk.owners.len());
        let ink = like.chunk.owners.len();
        chunk.compiled.get_mut().reserve(ink, room(ink));
        reserve_room(&mut chunk.symbols, like.chunk.symbols.len());
        reserve_exact(Rc::get_mut(&mut self.nodes).unwrap(), like.nodes.len());
    }

    #[inline]
    fn append(&self, ctx: Ctx, out: &mut Out) {
        let dy = self.scroll.y - ctx.scroll_y;
        out.passive &= self.passive;
        out.scene.retain_draw(&self.chunk, ctx.clip_id, dy);
        out.nodes.append_row(ctx.parent, self.view, ctx.clip_slot, dy, &self.nodes);
    }

    /// Only the two clipped cards need to expand their hit spans. Mirror
    /// paint_node: an invisible container can still have a visible descendant,
    /// or be an ancestor on the previous hover path. Remap parents in order.
    #[cfg(target_os = "macos")]
    #[inline(never)]
    fn card_hits(&self, r: CompactTreeRef, ctx: Ctx, t: &Tree, out: &mut Out) -> bool {
        let dy = self.scroll.y - ctx.scroll_y;
        let c = ctx.clip.rect;
        let mut flat = [NONE; 256];
        let start = out.nodes.len();
        for (j, n) in self.nodes.iter().enumerate() {
            let parent = n.parent().map_or(ctx.parent, |p| flat[p as usize]);
            let rect = n.rect().offset(0.0, dy);
            let visible = !rect.intersect(&c).is_empty();
            let reached = parent != NONE || n.parent().is_none();
            let rows = (rect.y + rect.h).min(c.y + c.h) > rect.y.max(c.y);
            if rows != (reached && visible) {
                out.nodes.discard_recording(start);
                return false;
            }
            if !reached { continue; }
            if !visible {
                if t.nodes[n.idx()].first_child == NONE { continue; }
                if out.cull && t.bounds[n.idx()].offset(-ctx.scroll_x, -ctx.scroll_y).intersect(&c).is_empty()
                    && !out.keep.contains(&n.id())
                {
                    out.culled = true;
                    continue;
                }
            }
            flat[j] = out.nodes.len() as u32;
            out.nodes.push(n.place(r, ctx.clip_slot, dy), parent);
        }
        true
    }

    /// Unlike a retained draw these labels inherit a moving line clip.
    /// Rebind every pen to this frame's clip, preserving the original x.
    #[cfg(target_os = "macos")]
    fn append_labels(&self, ctx: Ctx, out: &mut Out) {
        let dy = self.scroll.y - ctx.scroll_y;
        out.nodes.append_row(ctx.parent, self.view, ctx.clip_slot, dy, &self.nodes);
        out.scene.primitives.extend(self.chunk.ink.iter().map(|p| {
            let scene::Primitive::Glyph(mut g) = *p else { unreachable!() };
            g.origin.y += dy;
            g.set_clip(ctx.clip_id);
            scene::Primitive::Glyph(g)
        }));
    }

    /// Recorded whole, as if nothing clipped it: it can replay cut by its clip.
    fn whole(&self) -> bool {
        !self.chunk.owners.is_empty()
    }

    /// Ink snaps in two stages. The renderer checks its own ties on replay,
    /// but paint has already snapped text origins, baselines and fitted radii.
    /// Don't move those across zero unless their nodes are wholly above the clip.
    fn can_shift(&self, bounds: Rect, ctx: Ctx) -> bool {
        let dy = self.scroll.y - ctx.scroll_y;
        dy == 0.0 || bounds.y.min(bounds.y - dy) >= 0.0 || ctx.clip.rect.y >= self.tie_top
    }

    /// Every symbol the row draws is still the texture it recorded: count them drawn.
    fn live(&self, images: &mut crate::image::ImageCache) -> bool {
        self.chunk.symbols.iter().all(|&(key, id)| images.touch_symbol(key, id))
    }

    /// A whole row its clip cuts: exactly the nodes the walk would reach, with the
    /// walk's culling and passivity, over all of its ink (the renderer leaves out
    /// what unreached nodes painted). False, having added nothing, if a hot or kept
    /// node, or a node in view under one the walk would cull, needs the walk.
    #[inline(never)]
    fn append_cut(&self, ctx: Ctx, tree: &Tree, out: &mut Out, input: &crate::input::InputState) -> bool {
        if self.hot_overlay(tree, input, out) { return false; }
        let dy = self.scroll.y - ctx.scroll_y;
        let c = ctx.clip.rect;
        SCRATCH.with_borrow_mut(|s| {
            s.flat.clear();
            let (mut next, mut passive, mut culled) = (out.nodes.len() as u32, true, false);
            for n in self.nodes.iter() {
                let reached = n.parent().is_none_or(|p| s.flat[p as usize] != NONE);
                let rect = n.rect().offset(0.0, dy);
                let visible = !rect.intersect(&c).is_empty();
                let rows = (rect.y + rect.h).min(c.y + c.h) - rect.y.max(c.y) > 0.0;
                if visible != rows || (visible && !reached) {
                    return false;
                }
                let node = &tree.nodes[n.idx()];
                let leaf = node.first_child == NONE;
                if reached && (visible || (!leaf && !tree.bounds[n.idx()].offset(-ctx.scroll_x, -ctx.scroll_y).intersect(&c).is_empty())) {
                    passive &= node.extra(tree).hover == NONE;
                    s.flat.push(next);
                    next += 1;
                } else {
                    if reached && !leaf && out.keep.contains(&n.id()) { return false; }
                    culled |= reached && !leaf;
                    s.flat.push(NONE);
                }
            }
            for (n, &at) in self.nodes.iter().zip(&s.flat) {
                if at != NONE {
                    let parent = n.parent().map_or(ctx.parent, |p| s.flat[p as usize]);
                    out.nodes.push(n.place(self.view, ctx.clip_slot, dy), parent);
                }
            }
            out.passive &= passive;
            out.culled |= culled;
            out.scene.retain_draw(&self.chunk, ctx.clip_id, dy);
            true
        })
    }
}

/// Scratch shared by the visible items, never part of a retained row.
#[derive(Default)]
struct ItemBatch {
    diff: crate::node::ItemDiff,
    #[cfg(target_os = "macos")]
    line: crate::text::ItemLine,
}

#[cfg(target_os = "macos")]
impl ItemBatch {
    #[allow(clippy::too_many_arguments)]
    fn paint(&mut self, node: crate::text::TextNode, text: &str, style: &Style, rect: Rect, color: Color, scale: f32, clip: ClipId, scene: &mut Scene) {
        if !color.paints() { return; }
        let line = &mut self.line;
        if line.set(text, style, rect.w, scale).is_none() {
            paint_text(Some(node), text, style, rect, color, scale, clip, scene);
            return;
        }
        let x = crate::gpu::round_px(rect.x * scale) / scale;
        let y = crate::gpu::round_px(rect.y * scale) / scale + line.baseline;
        let snap = crate::text::pen_snapper(style.font_size, scale);
        let ink = scene.ink_color(color);
        scene.glyph_packed(ink, clip, line.glyphs[..line.len as usize].iter().zip(&line.x).map(|(&glyph, dx)| {
            let key = scene::GlyphKey { font: line.font, glyph, subpx: 0, level: 0, smoothing: style.font_smoothing };
            (key, snap(Point { x: x + dx, y }))
        }));
    }
}

/// Direct-mapped by item index, with collisions checked against the actual
/// tree's globally unique layout stamp. A successful capture proves that
/// every painted node is plain, except for an optional cold root overlay.
/// Remember the *input* to layout too: the output root can be shorter than the
/// item's cell, or need not be the first node the builder created.
#[cfg(target_os = "macos")]
#[derive(Default)]
pub(crate) struct ItemTape {
    cell: Rect,
    /// Layout stamp of the cell input, independent of ink eligibility.
    placed: u64,
    /// Layout stamp of the retained row, if any.
    laid: u64,
    last_top: f32,
    /// Every hit is an unkeyed target on the root line, with one inherited clip.
    cells: bool,
    /// A live root fill and leading image precede the retained ink. The hit
    /// span still covers the entire item, on this one rectangular clip.
    prefix_clip: Option<Rect>,
    /// A matching visible row can lend its immutable ink, never its hit ids.
    shared: Option<Rc<scene::RetainedChunk>>,
    /// A single leading label's x and minimum unwrapped width. Its hit box
    /// follows layout; only the glyphs can survive a change of width.
    label: Option<(f32, f32)>,
    /// First of the text leaves after an optional symbol prefix (index + 1).
    first_label: u32,
    /// A plain, recently departed tree. Its index and serial are the row's.
    warm: Option<Box<Tree>>,
    ink: ItemInk,
}

/// The rigid, non-shrinking subset of layout's `arrange_cells`, restricted
/// to a uniform run at the origin of its list item. The cursor is relative:
/// accumulating from the origin instead changes fractional gaps.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy)]
struct CellRun {
    root: Rect,
    width: f32,
    step: f32,
}

#[cfg(target_os = "macos")]
impl CellRun {
    fn rigid(t: &Tree, cell: Rect, proven: bool) -> Option<Self> {
        use crate::style::{Align, Dir, Justify, Len, Position};
        let [root, cells @ ..] = &*t.nodes else { return None };
        if t.root != 0 || t.text_nodes == 0 || t.nodes.len() != 1 + 2 * t.text_nodes as usize { return None; }
        let s = &root.style;
        let label = &t.nodes[2].style;
        let Len::Px(width) = t.nodes[1].style.w else { return None };
        let height = match s.h { Len::Auto => cell.h, Len::Px(h) => h, _ => return None };
        let run = Self { root: Rect { h: height, ..cell }, width, step: width + s.gap_x };
        if proven { return Some(run); }
        let plain = |s: &Style| s.position == Position::Relative && s.overflow == Overflow::Visible
            && s.align_self.is_none() && s.aspect == 0.0 && s.margin.map(f32::to_bits) == [0; 4]
            && s.pad.map(f32::to_bits) == [0; 4] && s.border.map(f32::to_bits) == [0; 4]
            && matches!((s.min_w, s.max_w, s.min_h, s.max_h), (Len::Auto, Len::Auto, Len::Auto, Len::Auto));
        if !plain(s) || s.dir != Dir::Row || s.flags & Style::WRAP != 0 || s.justify != Justify::Start
            || s.align != Align::Stretch || s.w != Len::Auto || !plain(label)
            || label.w != Len::Auto || label.h != Len::Auto || !(s.gap_x >= 0.0 && width > 0.0
                && height > 0.0 && height.is_finite() && cell.w < 1e30 && cell.x.abs() < 1e30)
        { return None; }
        let mut sum = 0.0;
        for [stack, _] in cells.as_chunks::<2>().0 {
            let cs = &stack.style;
            if stack.first_child != stack.last_child || cs.dir != Dir::Stack || cs.align != Align::Stretch
                || cs.grow != 0.0 || cs.w != Len::Px(width) || cs.h != Len::Px(height) || !plain(cs)
            { return None; }
            sum += width;
        }
        if sum >= cell.w - s.gap_x * (t.text_nodes - 1) as f32 { return None; }
        Some(run)
    }

    /// `coffee tree` reads the unscrolled rects even between two splices.
    /// Stream both copies as we place the hits; no bounds or layout pass.
    fn next(self, pos: &mut f32, rects: &mut Vec<Rect>) -> Rect {
        let r = Rect { x: self.root.x + *pos, w: self.width, ..self.root };
        *pos += self.step;
        rects.extend_from_slice(&[r, r]);
        r
    }
}

#[cfg(target_os = "macos")]
struct CellLoan {
    chunk: Rc<scene::RetainedChunk>,
    y: f32,
    bottom: f32,
    rigid: bool,
}

/// One-node images share the row cache budget, not a second table. They
/// emit ordinary image primitives: every crop and corner still reaches Metal.
#[cfg(target_os = "macos")]
#[derive(Default)]
enum ItemInk {
    #[default]
    Empty,
    Row(Row),
    Image { key: u64, serial: u32, scale: f32, image: scene::Image },
}

#[cfg(target_os = "macos")]
impl ItemTape {
    fn label(t: &Tree, scale: f32) -> Option<(f32, f32)> {
        if t.nodes.len() != 1 { return None; }
        let n = &t.nodes[0];
        let Kind::Text(label) = n.kind(t) else { return None };
        let text = t.str(label);
        let style = &n.style;
        if n.paint_flags().0 != StyleFlags::CAPTURE || style.pad != [0.0; 4]
            || style.text_align != TextAlign::Start || style.lines != 0 || !text.is_ascii()
        { return None; }
        let width = crate::text::measure(text, style, None, scale).w;
        (t.rects[0].w >= width).then_some((t.rects[0].x, width))
    }

    fn slot(i: u32, tapes: &[Self]) -> usize {
        i as usize & tapes.len().wrapping_sub(1)
    }

    /// Only the leading image can depend on a decode, and its explicit
    /// dimensions let layout resolve both axes without measuring the source.
    fn image_prefix(t: &Tree) -> bool {
        use crate::style::Len;
        if t.serial == 0 || t.kinds.len() != 1 { return false; }
        let root = &t.nodes[t.root as usize];
        let first = root.first_child as usize;
        let Some(n) = t.nodes.get(first) else { return false };
        let s = &n.style;
        let fixed = |len| matches!(len, Len::Px(v) if v.is_finite() && v > 0.0);
        root.plain_box() && root.paint_flags().0 & !StyleFlags::SOLID == StyleFlags::CAPTURE
            && n.first_child == NONE && n.next != NONE && fixed(s.w) && fixed(s.h)
            && !n.below()
            && matches!(tile_kind(t, n), Some(TileKind::Image(ImageSrc::Path(_) | ImageSrc::Bytes(_))))
            && t.nodes.iter().enumerate().all(|(i, n)| i == first || n.plain_box()
                || n.plain_text().is_some() && n.style.font.is_permanent())
    }

    /// A flat, fill-free line can replay all its hit nodes and any symbol
    /// prefix even when its labels change. Only the item diff can preserve
    /// the layout stamp of such a line across a change of ink serial.
    fn labels(t: &Tree) -> u32 {
        let root = &t.nodes[t.root as usize];
        if !matches!(root.kind(t), Kind::Box) || root.style.bg.paints() { return 0; }
        let mut first = 0;
        for i in t.children(t.root) {
            let n = &t.nodes[i as usize];
            if n.first_child != NONE || n.style.bg.paints() { return 0; }
            match n.kind(t) {
                Kind::Image(ImageSrc::Symbol(_)) if first == 0 => {}
                Kind::Text(_) => if first == 0 { first = i + 1; },
                _ => return 0,
            }
        }
        first
    }

    /// Flat runs of equally sized, painted cells with one stretched label
    /// each. Prove the same conditions as capture_one without materializing
    /// two nested paint contexts per column. Only write the two rewindable
    /// tails: a late mismatch leaves no visible state for the ordinary walk.
    fn cells(t: &Tree, r: CompactTreeRef, ctx: Ctx, scale: f32, out: &mut Out) -> bool {
        Self::write_cells(t, r, ctx, scale, out.nodes, &mut out.scene.primitives, &mut out.first_bottom, None)
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn write_cells(t: &Tree, r: CompactTreeRef, ctx: Ctx, scale: f32, nodes: &mut FrameList,
                   ink: &mut Vec<scene::Primitive>, first_bottom: &mut f32, mut run: Option<(CellRun, &mut Vec<Rect>)>) -> bool {
        let [root, cells @ ..] = &*t.nodes else { return false };
        if t.root != 0 || cells.len() < 2 || !root.plain_box() || root.first_child != 1 || root.paint_flags().0 != StyleFlags::CAPTURE
            || root.style.opacity != 1.0 || t.nodes.len() != 1 + 2 * t.text_nodes as usize
        { return false; }
        let root = run.as_ref().map_or_else(|| t.rects[0], |(run, _)| run.root);
        let rect = root.offset(-ctx.scroll_x, -ctx.scroll_y);
        let top = rect.y * scale;
        let height = rect.h * scale;
        if !(top >= 0.0 && height > 0.0 && top + height <= 8192.0 && top.fract() == 0.0 && height.fract() == 0.0)
            || rect.intersect(&ctx.clip.rect).is_empty()
        { return false; }
        let st = &t.nodes[2].style;
        let width = run.as_ref().map_or_else(|| t.rects[1].w, |(run, _)| run.width);
        if t.nodes[2].paint_flags().0 != StyleFlags::CAPTURE || !matches!(st.font, crate::Font::SYSTEM | crate::Font::MONO)
            || st.text_align != TextAlign::Start || st.pad != [0.0; 4] || st.border != [0.0; 4]
            || st.opacity != 1.0 || st.color.a <= 0.0 || !width.is_finite()
        { return false; }
        let Some(color) = scene::pack_color(st.color) else { return false };
        let snap = crate::text::pen_snapper(st.font_size, scale);
        let mut pens = [None; 32];
        let root_id = child_id(ctx.parent_id, 0);
        let parent = nodes.len() as u32;
        nodes.push(FrameNode::new(root_id, r, 0, rect, ctx.clip_slot, Hit::Target), ctx.parent);
        *first_bottom = top + height;
        let mut pos = 0.0;
        for (j, [cell, label]) in cells.as_chunks::<2>().0.iter().enumerate() {
            let i = j * 2 + 1;
            let next = if i + 2 < t.nodes.len() { i as u32 + 2 } else { NONE };
            let b = if let Some((run, rects)) = &mut run {
                run.next(&mut pos, rects)
            } else {
                let b = t.rects[i];
                if b.w != width || b.h != rect.h || b.y != root.y || b != t.rects[i + 1] { return false; }
                b
            };
            let Some(s) = label.plain_text() else { return false };
            let base = &**cell;
            if !cell.plain_box() || cell.next != next || cell.first_child != i as u32 + 1 || label.next != NONE
                || label.first_child != NONE || !label.same_style(&t.nodes[2])
                || base.paint_flags().0 != (StyleFlags::CAPTURE | StyleFlags::SOLID) || base.style.opacity != 1.0
            { return false; }
            let b = b.offset(-ctx.scroll_x, -ctx.scroll_y);
            if b.intersect(&ctx.clip.rect).is_empty() { return false; }
            let id = child_id(root_id, j as u64);
            let at = nodes.len() as u32;
            nodes.push(FrameNode::new(id, r, i as u32, b, ctx.clip_slot, Hit::Target), parent);
            nodes.push(FrameNode::new(child_id(id, 0), r, i as u32 + 1, b, ctx.clip_slot, Hit::Target), at);
            let Some(bg) = scene::pack_color(base.style.bg) else { return false };
            let clip = scene::ClipCurve::new(ctx.clip_id, base.style.curve, false);
            ink.push(scene::Primitive::Solid { bounds: b, radius: 0.0, bg, clip });
            let text = t.str(s);
            let Some(&last) = text.as_bytes().last() else { return false };
            let pen = &mut pens[last as usize % 32];
            if let Some((before, key, x, y)) = *pen && before == text {
                let x = crate::gpu::round_px(b.x * scale) / scale + x;
                let origin = snap(Point { x, y });
                ink.push(scene::Primitive::Glyph(scene::GlyphInk::new(key, origin, color, ctx.clip_id, false)));
                continue;
            }
            let node = crate::text::TextNode { serial: t.serial, idx: i as u32 + 1, memo: label.text_memo(t) };
            let mut ok = false;
            crate::text::with_layout_node(Some(node), text, st, Some(width), scale, |laid| {
                ok = laid.lines.len() == 1 && laid.glyphs.iter().all(|g| {
                    let y = g.y * scale;
                    let gap = (y.fract() - 0.5).abs();
                    if gap == 0.0 { *first_bottom = first_bottom.min(top + y); }
                    (0.0..=4096.0).contains(&y) && (gap == 0.0 || gap > 0.001)
                });
                if !ok { return; }
                if let [g] = &*laid.glyphs {
                    let key = scene::GlyphKey { font: g.font, glyph: g.glyph, subpx: 0, level: 0, smoothing: st.font_smoothing };
                    *pen = Some((text, key, g.x, b.y + g.y));
                }
                let x = crate::gpu::round_px(b.x * scale) / scale;
                ink.extend(laid.glyphs.iter().map(|g| {
                    let key = scene::GlyphKey { font: g.font, glyph: g.glyph, subpx: 0, level: 0, smoothing: st.font_smoothing };
                    let origin = snap(Point { x: x + g.x, y: b.y + g.y });
                    scene::Primitive::Glyph(scene::GlyphInk::new(key, origin, color, ctx.clip_id, false))
                }));
            });
            if !ok { return false; }
        }
        true
    }

    /// Both trees are live. Equal style indices must therefore be immutable
    /// shared styles, never a private slot recycled between the two builds.
    /// `source` has already passed the cell proof; compare all links, flags,
    /// label ranges and text, not a layout hash or an inferred repetition.
    fn identical(t: &Tree, source: &Tree) -> bool {
        fn words(t: &Tree) -> &[[u32; 8]] {
            // SAFETY: as in ItemDiff, NodeCore is repr(C) with eight initialized
            // u32 fields, no padding, and a size assertion in node.rs.
            unsafe { std::slice::from_raw_parts(t.nodes.as_ptr().cast(), t.nodes.len()) }
        }
        t.root == source.root && t.strings == source.strings && words(t) == words(source)
    }

    /// The ordinary walk needs rewindable scene tails, since even a failed
    /// capture still paints. A splice can discard the frame on failure. Write
    /// straight into a retired chunk and publish its stamp only after success.
    #[allow(clippy::too_many_arguments)]
    fn record_cells(&mut self, t: &mut Tree, i: u32, cell: Rect, r: CompactTreeRef, ctx: Ctx, scale: f32,
                    nodes: &mut FrameList, shared: Option<CellLoan>) -> bool {
        let ItemInk::Row(row) = &mut self.ink else { return false };
        self.shared = None;
        self.cells = false;
        self.prefix_clip = None;
        self.laid = 0;
        self.label = None;
        self.first_label = 0;
        let Some(run) = CellRun::rigid(t, cell, shared.as_ref().is_some_and(|s| s.rigid)) else { return false };
        let bounds = run.root.offset(-ctx.scroll_x, -ctx.scroll_y);
        let c = ctx.clip.rect;
        if !(bounds.x >= c.x && bounds.x + bounds.w <= c.x + c.w && bounds.y >= c.y.max(0.0)
            && (bounds.y + bounds.h) * scale <= 8192.0) { return false; }
        let start = nodes.len();
        let mut rects = std::mem::take(&mut t.rects);
        rects.clear();
        rects.reserve(t.nodes.len());
        rects.push(run.root);
        let scroll_y = if let Some(CellLoan { chunk, y, bottom, .. }) = shared {
            Self::write_cell_hits(run, t.text_nodes, r, ctx, nodes, y, &mut rects);
            self.shared = Some(chunk);
            row.first_bottom = bottom;
            cell.y - y
        } else {
            let chunk = Rc::get_mut(&mut row.chunk).unwrap();
            chunk.compiled.get_mut().invalidate();
            chunk.ink.clear();
            chunk.symbols.clear();
            chunk.images.clear();
            chunk.owners.clear();
            if !Self::write_cells(t, r, ctx, scale, nodes, &mut chunk.ink, &mut row.first_bottom, Some((run, &mut rects)))
                || chunk.ink.len() > 4096
            {
                rects.clear();
                t.rects = rects;
                return false;
            }
            ctx.scroll_y
        };
        t.rects = rects;
        nodes.capture(start, Rc::get_mut(&mut row.nodes).unwrap());
        row.serial = t.serial;
        row.index = i as usize;
        row.parent_id = ctx.parent_id;
        row.view = r;
        row.scale = scale;
        row.scroll = Point { x: ctx.scroll_x, y: scroll_y };
        row.font_epoch = FONT_EPOCH.get();
        row.passive = true;
        row.wrapped = false;
        row.hover_ids = 0;
        self.last_top = cell.y;
        self.cells = true;
        self.cell = cell;
        self.placed = t.laid;
        self.laid = t.laid;
        true
    }

    fn match_cells(&self, t: &Tree, source: &Tree, cell: Rect, ctx: Ctx, scale: f32) -> Option<CellLoan> {
        let ItemInk::Row(row) = &self.ink else { return None };
        let top = cell.y;
        let y = self.last_top - row.scroll.y;
        let scroll = top - y;
        if !self.cells || !Self::identical(t, source) || !(0.0..4194304.0).contains(&(scroll * scale))
            || (scroll * scale).fract() != 0.0 || top - scroll != y || top - ctx.scroll_y != y + (scroll - ctx.scroll_y)
            || row.serial != source.serial || row.scroll.x != ctx.scroll_x || self.last_top != self.cell.y
            || cell.x != self.cell.x || cell.w != self.cell.w || cell.h != self.cell.h
        { return None; }
        Some(CellLoan { chunk: self.shared.as_ref().unwrap_or(&row.chunk).clone(), y,
            bottom: row.first_bottom, rigid: self.laid == 0 && source.laid == 0 })
    }

    /// Matching ink has the source's vertical origin. Use it for the new
    /// row's hit span as well, but rebuild every path id for this item.
    fn write_cell_hits(run: CellRun, count: u32, r: CompactTreeRef, ctx: Ctx, nodes: &mut FrameList, y: f32, rects: &mut Vec<Rect>) {
        let start = nodes.len();
        let root = child_id(ctx.parent_id, 0);
        let rect = |b: Rect| Rect { x: b.x - ctx.scroll_x, y, ..b };
        nodes.push(FrameNode::new(root, r, 0, rect(run.root), ctx.clip_slot, Hit::Target), ctx.parent);
        let mut pos = 0.0;
        for j in 0..count {
            let at = nodes.len() as u32;
            let idx = j * 2 + 1;
            let id = child_id(root, j as u64);
            let b = rect(run.next(&mut pos, rects));
            nodes.push(FrameNode::new(id, r, idx, b, ctx.clip_slot, Hit::Target), start as u32);
            nodes.push(FrameNode::new(child_id(id, 0), r, idx + 1, b, ctx.clip_slot, Hit::Target), at);
        }
    }

    /// Only a complete passive recording is independent of the live tree.
    fn splice_row(&self, i: u32, serial: u32) -> Option<&Row> {
        let ItemInk::Row(row) = &self.ink else { return None };
        (row.serial == serial && row.index == i as usize && row.passive && row.hover_ids == 0 && !row.wrapped
            && (self.prefix_clip.is_none() || row.whole()) && self.label.is_none() && row.chunk.symbols.is_empty()).then_some(row)
    }

    /// Match layout's two insets and Grid::new (including its one-column
    /// fallback). The forward merge needs contiguous indices, not a fixed
    /// stride in points.
    fn single_column(t: &Tree, idx: u32) -> bool {
        let n = &t.nodes[idx as usize];
        let Kind::Items { layout: crate::node::Collection::Masonry { column_width, .. }, .. } = n.kind(t) else { return false };
        let s = &n.style;
        let width = [s.border, s.pad].into_iter().fold(t.rects[idx as usize].w, |w, e| (w - e[1] - e[3]).max(0.0));
        let fit = (width + s.gap_x) / (column_width + s.gap_x);
        s.gap_y >= 0.0 && (!fit.is_finite() || fit < 2.0)
    }

    /// Record even the cut ends of a one-column masonry. Keep the optional
    /// leading fill + image live (rounded UVs and decode state are frame local),
    /// but put *all* hits in the row. Owners let Metal keep one slab as lines
    /// enter/leave the clip, without showing overhang from a culled node.
    #[allow(clippy::too_many_arguments)]
    fn record_card(&mut self, cx: &mut Cx, t: &Tree, i: u32, cell: Rect, r: CompactTreeRef, ctx: Ctx, scale: f32, out: &mut Out) -> bool {
        let split = !t.kinds.is_empty();
        if split && !Self::image_prefix(t) { return false; }
        let b = t.bounds[t.root as usize];
        let y = ctx.scroll_y.min((b.y * scale).floor() / scale);
        if !(y >= 0.0 && (b.y - y + b.h) * scale <= 8192.0) { return false; }
        let (wide, mark) = out.record(Ctx { scroll_y: y, ..ctx }, true);
        out.hover_root = NONE;
        let mode = Capture::Card(scale);
        if split {
            let root = &t.nodes[t.root as usize];
            let bg = fade(root.style.bg, root.style.opacity);
            let rect = |idx: u32| t.rects[idx as usize].offset(-ctx.scroll_x, -y);
            let id = child_id(ctx.parent_id, 0);
            let me = out.push_node(wide, r, Hit::Target, t.root, id, rect(t.root));
            let child = wide.child(me, id, root.style.opacity, Hit::Target);
            out.push_node(child, r, Hit::Target, root.first_child, child_id(id, 0), rect(root.first_child));
            out.recording = Some(!bg.paints() || scene::pack_color(bg).is_some());
            for (j, idx) in t.children(t.root).enumerate().skip(1) {
                if out.recording != Some(true) { break; }
                cx.capture_node(mode, r, t, idx, j as u64, &child, out);
            }
        } else {
            cx.capture_node(mode, r, t, t.root, 0, &wide, out);
        }
        if !out.end_recording(&mark, ctx.clip_id, mark.first, mark.nodes) || out.nodes.len() - mark.nodes != t.nodes.len() {
            out.discard(&mark);
            return false;
        }
        self.cell = cell;
        self.placed = t.laid;
        self.laid = t.laid;
        self.cells = false;
        self.label = None;
        self.first_label = 0;
        self.prefix_clip = split.then_some(ctx.clip.rect);
        let ItemInk::Row(row) = &mut self.ink else { unreachable!() };
        row.index = i as usize;
        row.wrapped = false;
        row.view = r;
        row.passive = true;
        row.hover_ids = 0;
        row.capture(wide, scale, t, out, mark.nodes, mark.first, true);
        true
    }

    /// Probe an entering laid-out item with the ordinary single-clip recorder.
    /// Leave the ink and hits in the tape; emit only after checking both cuts.
    #[allow(clippy::too_many_arguments)]
    fn record_row(&mut self, cx: &mut Cx, t: &Tree, i: u32, cell: Rect, r: CompactTreeRef, ctx: Ctx, scale: f32, out: &mut Out) -> bool {
        let Some(b) = t.bounds.get(t.root as usize) else { return false };
        let bounds = b.offset(-ctx.scroll_x, -ctx.scroll_y);
        let c = ctx.clip.rect;
        if t.laid == 0 || !(2..=256).contains(&t.nodes.len()) || t.has_transitions
            || !(bounds.x >= c.x && bounds.x + bounds.w <= c.x + c.w && bounds.y >= c.y.max(0.0)
                && (bounds.y + bounds.h) * scale <= 8192.0)
        { return false; }
        let (_, mark) = out.record(ctx, false);
        out.first_bottom = f32::INFINITY;
        out.wrapped = false;
        cx.capture_node(Capture::Splice(scale), r, t, t.root, 0, &ctx, out);
        if !out.end_recording(&mark, ctx.clip_id, mark.first, mark.nodes) || out.wrapped || !out.passive { return false; }
        self.cell = cell;
        self.placed = t.laid;
        self.laid = t.laid;
        self.last_top = t.rects.iter().fold(f32::NEG_INFINITY, |a, b| a.max(b.y));
        self.cells = false;
        self.label = None;
        self.first_label = Self::labels(t);
        let ItemInk::Row(row) = &mut self.ink else { return false };
        row.index = i as usize;
        row.first_bottom = out.first_bottom;
        row.wrapped = false;
        row.view = r;
        row.passive = true;
        row.hover_ids = 0;
        row.capture(ctx, scale, t, out, mark.nodes, mark.first, false);
        true
    }

    fn current(&self, tree: &Tree, cell: Rect) -> bool {
        self.placed == tree.laid && tree.laid != 0 && self.cell == cell && tree.layout_epoch == crate::layout::measure_epoch()
    }

    fn replay_position(needs_layout: bool, stale_mask: u64, pos: usize) -> bool {
        !needs_layout || pos < u64::BITS as usize && stale_mask & (1u64 << pos) == 0
    }

    /// Without culling we must publish every hit, including the live image's.
    /// Only a split row on its original clip may shift from the capture scroll:
    /// append translates its hits and retained ink together by whole pixels.
    fn complete_row(&self, t: &Tree, scroll_y: f32) -> bool {
        let ItemInk::Row(row) = &self.ink else { return false };
        if self.laid != t.laid || t.laid == 0 || row.serial != t.serial || row.nodes.len() != t.nodes.len()
            || self.shared.is_some() || self.label.is_some() || !row.chunk.symbols.is_empty()
        { return false; }
        let dy = (row.scroll.y - scroll_y) * row.scale;
        row.scroll.y == scroll_y || self.prefix_clip.is_some() && dy.is_finite() && dy.fract() == 0.0
    }

    fn prefix_matches(&self, t: &Tree, cell: Rect, clip: Rect, can_split: impl FnOnce() -> bool) -> bool {
        self.prefix_clip.is_none_or(|saved| saved == clip && self.current(t, cell) && can_split())
    }

    fn remember(&mut self, t: &Tree, cell: Rect) {
        if self.placed != t.laid && t.rects.first() != Some(&cell) && !t.embeds && t.nodes.len() <= 256
            && t.nodes.iter().all(|n| matches!(n.kind(t), Kind::Box | Kind::Text(_) | Kind::Image(ImageSrc::Symbol(_))))
        {
            self.cell = cell;
            self.placed = t.laid;
        }
    }

    /// Keep at most two heavy rows immediately outside each end, borrowing
    /// existing spare trees. No handlers, images, native views, overlays or
    /// other closures (including any unattached builder nodes) may stay alive.
    #[allow(clippy::vec_box, reason = "recycle the Box<Tree> allocation itself")]
    fn fringe(set: &mut crate::app::ItemSet, serial: u32, visible: &[(u32, Rect)], pool: &mut Vec<Box<Tree>>) {
        if set.serial != serial {
            for mut t in set.tapes.iter_mut().filter_map(|t| t.warm.take()) {
                t.recycle();
                pool.push(t);
            }
            return;
        }
        let (Some(&(first, _)), Some(&(last, _))) = (visible.first(), visible.last()) else { return };
        let tapes = &mut set.tapes;
        let near = |i: u32| i.abs_diff(first).min(i.abs_diff(last)) <= 2;
        let fits = (last - first) as usize + 4 < tapes.len();
        for tape in &mut *tapes {
            if tape.warm.is_none() { continue; }
            let ItemInk::Row(row) = &tape.ink else { unreachable!() };
            let i = row.index as u32;
            let inside = (first..=last).contains(&i);
            if fits && !inside && near(i) { continue; }
            let mut t = tape.warm.take().unwrap();
            if inside && t.layout_epoch == crate::layout::measure_epoch()
                && set.items.len() < set.items.capacity() && visible.binary_search_by_key(&i, |p| p.0).is_ok()
            {
                let pos = set.items.partition_point(|(j, _)| *j < i);
                set.items.insert(pos, (i, t));
            } else {
                t.recycle();
                pool.push(t);
            }
        }
        if !fits || pool.len() < 4 { return; }
        for (i, mut t) in set.items.extract_if(.., |(i, t)| {
            !(first..=last).contains(i) && near(*i) && (BIG..=256).contains(&t.nodes.len())
        }) {
            let slot = Self::slot(i, tapes);
            let tape = &mut tapes[slot];
            if t.kinds.is_empty() && t.cold_nodes.is_empty() && t.gradients.is_empty()
                && !t.has_transitions && t.strings.len() <= 4096 && tape.laid == t.laid && t.laid != 0
                && let ItemInk::Row(r) = &tape.ink && r.serial == t.serial && r.index == i as usize
                && r.passive && r.hover_ids == 0 && r.chunk.symbols.is_empty()
            {
                tape.warm = Some(t);
            } else {
                t.recycle();
                pool.push(t);
            }
        }
    }

    /// In a contiguous, forward-moving splice only the two slots just
    /// behind the viewport can age out of the fringe. A reversal, a jump,
    /// or restoring a warm tree still uses the general merge.
    #[allow(clippy::vec_box, reason = "recycle the Box<Tree> allocation itself")]
    fn advance(set: &mut crate::app::ItemSet, visible: &[(u32, Rect)], pool: &mut Vec<Box<Tree>>) -> Option<usize> {
        let first = visible.first()?.0;
        let old = set.items.first()?.0;
        let gone = first.checked_sub(old)? as usize;
        let kept = set.items.len().checked_sub(gone)?;
        if gone > 2 || kept == 0 || visible.len() + 4 >= set.tapes.len()
            || visible.get(kept..)?.iter().any(|(i, _)| set.tapes[Self::slot(*i, &set.tapes)].warm.is_some())
        { return None; }
        for i in old.saturating_sub(2)..first.saturating_sub(2) {
            let slot = Self::slot(i, &set.tapes);
            if let Some(mut t) = set.tapes[slot].warm.take() {
                t.recycle();
                pool.push(t);
            }
        }
        let stash = pool.len() >= 4;
        for (i, mut t) in set.items.drain(..gone) {
            let slot = Self::slot(i, &set.tapes);
            if stash && t.kinds.is_empty() && t.cold_nodes.is_empty() && t.gradients.is_empty() && t.strings.len() <= 4096 {
                set.tapes[slot].warm = Some(t);
            } else {
                t.recycle();
                pool.push(t);
            }
        }
        Some(kept)
    }

    /// Pre-size card slots from the entire first viewport, not the first
    /// (possibly shortest) card. A slot rotates through all card variants.
    /// Bound speculative reservations on collections with large text or nodes.
    fn warm_rows(tapes: &mut [Self], items: &[(u32, Box<Tree>)]) {
        let mut nodes = 0;
        let mut ink = 0;
        for (_, t) in items {
            if !(2..=256).contains(&t.nodes.len()) || t.text_nodes == 0 || !t.cold_nodes.is_empty()
                || !(t.kinds.is_empty() || Self::image_prefix(t))
            { return; }
            nodes = nodes.max(t.nodes.len());
            let bytes = t.nodes.iter().filter_map(|n| n.plain_text()).map(|s| s.len as usize).sum::<usize>();
            ink = ink.max(bytes + t.nodes.len());
        }
        if ink == 0 || ink > 256 { return; }
        let ink = room(ink.max(16));
        SCRATCH.with_borrow_mut(|s| reserve_exact(&mut s.owners, ink));
        for tape in tapes {
            let mut row = Row::default();
            reserve_exact(Rc::get_mut(&mut row.nodes).unwrap(), nodes);
            let chunk = Rc::get_mut(&mut row.chunk).unwrap();
            reserve_exact(&mut chunk.ink, ink);
            reserve_exact(&mut chunk.owners, ink);
            chunk.compiled.get_mut().reserve(ink, ink);
            tape.ink = ItemInk::Row(row);
        }
    }

    fn writable(tapes: &mut [Self], slot: usize, grow: bool) -> Option<&mut Self> {
        Self::acquire(tapes, slot, grow, false, &[])
    }

    fn acquire<'a>(tapes: &'a mut [Self], slot: usize, grow: bool, share: bool, visible: &[(u32, Rect)]) -> Option<&'a mut Self> {
        let free = |r: &Row| Rc::strong_count(&r.nodes) == 1 && (share || Rc::strong_count(&r.chunk) == 1);
        if tapes[slot].warm.is_some() { return None; }
        let retired = |r: &Row| r.serial == 0 || visible.is_empty()
            || r.index < visible[0].0 as usize || r.index > visible.last().unwrap().0 as usize;
        if !matches!(&tapes[slot].ink, ItemInk::Row(r) if visible.is_empty() || free(r))
            && let Some(donor) = tapes.iter().position(|t| t.warm.is_none() && matches!(&t.ink, ItemInk::Row(r) if retired(r) && free(r)))
        {
            tapes[donor].shared = None;
            tapes[donor].prefix_clip = None;
            if visible.is_empty() {
                tapes[slot].ink = std::mem::take(&mut tapes[donor].ink);
            } else {
                tapes.swap(slot, donor);
                tapes[donor].shared = None;
                tapes[donor].placed = 0;
                tapes[donor].laid = 0;
                if let ItemInk::Row(row) = &mut tapes[donor].ink { row.serial = 0; }
            }
        }
        let tape = &mut tapes[slot];
        match &tape.ink {
            ItemInk::Row(r) if free(r) => {}
            ItemInk::Empty | ItemInk::Image { .. } if grow => tape.ink = ItemInk::Row(Row::default()),
            _ => return None,
        }
        tape.shared = None;
        tape.prefix_clip = None;
        tape.laid = 0;
        Some(tape)
    }
}

/// A leaf view is a row with one more dependency: the layout stamp of its
/// own tree (the embedding tree's stamp says nothing about its children).
/// Empty slots don't own any Rc allocations.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(crate) struct ViewTape {
    row: Option<Row>,
    laid: u64,
    root_rect: Rect,
    /// A scroller keeps the root itself live; only its children are recorded.
    stationary: bool,
    #[cfg(target_os = "macos")]
    culled: bool,
    /// The build whose whole recording failed: don't try it again every frame.
    impure: u32,
    /// Last stationary paint, including a failed capture or a spliced label.
    seen_serial: u32,
    /// Only dirty views need this: the last presented Scene still owns its ink.
    spare: Option<Rc<scene::RetainedChunk>>,
    live: Option<Box<LiveLabel>>,
    /// Don't continually try a new split for a view that also changes other ink.
    attempted: bool,
}

/// A stationary, passive view rebuilt around one fixed-size label. The label
/// is painted normally between two immutable runs; Row owns the second run
/// and *all* the hit nodes, bound to the current frame's tree serial.
/// Only allocate a proof after a rebuild has actually reused the layout.
#[cfg(not(target_arch = "wasm32"))]
struct LiveLabel {
    idx: u32,
    prefix: Rc<scene::RetainedChunk>,
    boxes: Vec<BoxInk>,
    labels: Vec<(Style, crate::node::Str)>,
    strings: String,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(PartialEq)]
struct BoxInk {
    first: u32,
    next: u32,
    fill: [u32; 4],
    radius: [u32; 4],
    curve: Curve,
    text: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl BoxInk {
    fn of(n: &crate::node::NodeData, text: bool) -> Option<Self> {
        let styled: &crate::node::Styled = n;
        let s = &styled.style;
        if n.hit() != Hit::Target || n.titlebar_drag() || n.above() || s.opacity != 1.0
            || s.overflow != Overflow::Visible || s.flags & Style::HIDDEN != 0
            || s.cursor != crate::style::Cursor::Arrow || s.transition != crate::style::Spring::NONE
            || styled.paint_flags().0 & (StyleFlags::BOX | StyleFlags::BORDER | StyleFlags::MOVES) != 0
        { return None; }
        let fill = [s.bg.r, s.bg.g, s.bg.b, s.bg.a].map(f32::to_bits);
        Some(Self { first: n.first_child, next: n.next, fill, radius: s.radius.map(f32::to_bits), curve: s.curve, text })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl LiveLabel {
    fn eligible(tree: &Tree) -> bool {
        tree.cold_nodes.is_empty() && tree.nodes.len() <= 256 && tree.text_nodes <= 16 && tree.strings.len() <= 4096
    }

    fn new(tree: &Tree, idx: u32, prefix: &[scene::Primitive]) -> Option<Box<Self>> {
        if !Self::eligible(tree) { return None; }
        let mut boxes = Vec::with_capacity(tree.nodes.len());
        let mut labels = Vec::with_capacity(tree.text_nodes as usize);
        for n in &tree.nodes {
            let text = match n.kind(tree) {
                Kind::Box => false,
                Kind::Text(s) => {
                    labels.push((n.style, s));
                    true
                }
                _ => return None,
            };
            boxes.push(BoxInk::of(n, text)?);
        }
        let prefix = Rc::new(scene::RetainedChunk { ink: prefix.to_vec(), ..Default::default() });
        Some(Box::new(Self { idx, prefix, boxes, labels, strings: tree.strings.clone() }))
    }

    fn matches(&self, tree: &Tree) -> bool {
        if !tree.layout_reused || !tree.cold_nodes.is_empty() || self.boxes.len() != tree.nodes.len() { return false; }
        let mut labels = self.labels.iter();
        for (i, (n, old)) in tree.nodes.iter().zip(&self.boxes).enumerate() {
            match (n.kind(tree), old.text) {
                (Kind::Box, false) => {}
                (Kind::Text(s), true) => {
                    let (style, was) = labels.next().unwrap();
                    let start = was.start as usize;
                    if n.style != *style || (i as u32 != self.idx && tree.str(s) != &self.strings[start..start + was.len as usize]) {
                        return false;
                    }
                }
                _ => return false,
            }
            if BoxInk::of(n, old.text).as_ref() != Some(old) { return false; }
        }
        true
    }

    fn append(&self, tree: &Tree, ctx: Ctx, scale: f32, scene: &mut Scene) {
        if !self.prefix.ink.is_empty() { scene.retain_draw(&self.prefix, ctx.clip_id, 0.0); }
        let i = self.idx as usize;
        let n = &tree.nodes[i];
        let Kind::Text(s) = n.kind(tree) else { unreachable!() };
        let node = Some(crate::text::TextNode { serial: tree.serial, idx: self.idx, memo: n.text_memo(tree) });
        let rect = tree.rects[i].offset(-ctx.scroll_x, -ctx.scroll_y);
        paint_text(node, tree.str(s), &n.style, content_box(rect, &n.style), fade(n.style.color, 1.0), scale, ctx.clip_id, scene);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn id_bit(id: u64) -> u64 {
    1 << ((id ^ (id >> 32)) & 63)
}

#[cfg(not(target_arch = "wasm32"))]
impl ViewTape {
    fn invalidate_slabs(&self) {
        if let Some(row) = &self.row { row.chunk.compiled.borrow_mut().invalidate(); }
        if let Some(live) = &self.live { live.prefix.compiled.borrow_mut().invalidate(); }
    }

    /// After a stationary miss, record the first paint or a settled build. A
    /// changing view gets one chance to split off a live label, not a new slab
    /// for each build that the next frame will immediately discard.
    fn should_record_stationary(&mut self, tree: &Tree) -> bool {
        let prev_seen = std::mem::replace(&mut self.seen_serial, tree.serial);
        if prev_seen == 0 || prev_seen == tree.serial { return true; }
        let can_probe_live = tree.layout_reused && LiveLabel::eligible(tree) && !self.attempted
            && self.laid == tree.laid && self.row.as_ref().is_some_and(|r| r.serial != 0);
        if can_probe_live { return true; }
        self.attempted = true;
        self.invalidate_slabs();
        self.live = None;
        if let Some(row) = &mut self.row { row.serial = 0; }
        false
    }

    #[allow(clippy::too_many_arguments)]
    fn record(&mut self, tree: &Tree, ctx: Ctx, scale: f32, out: &mut Out, start: usize, first: usize, whole: bool) -> &Row {
        let row = self.row.as_mut().unwrap();
        self.live = None;
        self.stationary = false;
        let mut first = first;
        if whole || self.laid != tree.laid || row.serial == 0 {
            self.attempted = false;
        } else if !self.attempted && row.serial != tree.serial && tree.layout_reused && ctx.scroll_y == 0.0 {
            self.attempted = true;
            if let Some((idx, begin, end)) = out.live_label && out.scene.primitives.len() - end >= 16 {
                self.live = LiveLabel::new(tree, idx, &out.scene.primitives[first..begin]);
                if self.live.is_some() { first = end; }
            }
        }
        row.capture(ctx, scale, tree, out, start, first, whole);
        self.laid = tree.laid;
        self.root_rect = tree.rects[tree.root as usize];
        row.hover_ids = if whole && !tree.has_transitions {
            row.nodes.iter().fold(0, |mask, n| {
                let extra = tree.nodes[n.idx()].extra(tree);
                if extra.hover != NONE || extra.active != NONE { mask | id_bit(n.id()) } else { mask }
            })
        } else { row.id_bloom() };
        row
    }

    #[inline]
    fn matches(&self, tree: &Tree, ctx: Ctx, scale: f32, bounds: Rect) -> Option<&Row> {
        let row = self.row.as_ref()?;
        let dy = row.scroll.y - ctx.scroll_y;
        (!self.stationary && self.laid == tree.laid && row.scale == scale
            && row.parent_id == ctx.parent_id && row.scroll.x == ctx.scroll_x
            && self.root_rect == tree.rects[tree.root as usize] && row.font_epoch == FONT_EPOCH.get()
            && (dy == 0.0 || (row.scroll.y != 0.0 && (dy * scale).fract() == 0.0
                && row.can_shift(bounds, ctx) && bounds.y.min(bounds.y - dy) * scale >= if row.whole() { -8192.0 } else { 1.0 }))
            && (row.serial == tree.serial || self.live.as_ref().is_some_and(|l| l.matches(tree))))
            .then_some(row)
    }

    #[inline]
    fn replay(&self, row: &Row, tree: &Tree, ctx: Ctx, input: &crate::input::InputState, out: &mut Out, inside: bool) -> bool {
        if !inside {
            if ctx.scroll_y != 0.0 && row.whole() {
                reserve_room(&mut out.scene.primitives, row.chunk.ink.len());
            }
            return row.whole() && row.append_cut(ctx, tree, out, input);
        }
        if row.hot_overlay(tree, input, out) { return false; }
        #[cfg(target_os = "macos")]
        if self.culled && !row.whole() && row.nodes.iter().any(|n| out.keep.contains(&n.id())) { return false; }
        if let Some(live) = &self.live { live.append(tree, ctx, row.scale, out.scene); }
        row.append(ctx, out);
        true
    }

    fn ensure_slot(tapes: &mut Vec<Self>, slot: usize, slots: usize) {
        if slot >= tapes.len() {
            tapes.resize_with((slot + 1).next_power_of_two().max(8).min(slots), Self::default);
        }
    }

    /// Recycle the span of a scrolled-away view instead of growing the cache
    /// with every screenful. Never edit a published Scene or FrameList.
    fn writable(tapes: &mut [Self], slot: usize, scrolling: bool) -> Option<&mut Self> {
        if scrolling && tapes[slot].row.is_none()
            && let Some(donor) = tapes.iter().position(|t| t.row.as_ref().is_some_and(|r|
                Rc::strong_count(&r.nodes) == 1 && Rc::strong_count(&r.chunk) == 1))
        {
            tapes.swap(slot, donor);
            tapes[slot].live = None;
            tapes[slot].attempted = false;
            tapes[slot].seen_serial = 0;
            tapes[donor].seen_serial = 0;
        }
        let tape = &mut tapes[slot];
        let row = tape.row.get_or_insert_with(Row::default);
        if Rc::strong_count(&row.nodes) != 1 { return None; }
        if Rc::strong_count(&row.chunk) != 1 {
            let spare = tape.spare.get_or_insert_with(Rc::default);
            if Rc::strong_count(spare) != 1 { return None; }
            std::mem::swap(&mut row.chunk, spare);
        }
        Some(tape)
    }
}

#[derive(Clone, Copy)]
struct Kid {
    idx: u32,
    leaf: bool,
    runs_hidden: bool,
    /// Layout bounds equal the node rect: paint_node repeats the same rejection.
    bounds_are_rect: bool,
    #[cfg(not(target_arch = "wasm32"))]
    row: u8,
}

impl BigKids {
    fn matches(&self, tree: &Tree, view: u32, idx: u32) -> bool {
        self.idx == idx && self.serial != 0 && (self.serial == tree.serial ||
            (view != NONE && self.view == view && tree.layout_reused && tree.laid != 0 && self.laid == tree.laid))
    }

    fn check_layout(&mut self, tree: &Tree) {
        self.laid = tree.laid;
        #[cfg(not(target_arch = "wasm32"))]
        for k in &mut self.kids {
            k.row = u8::MAX;
        }
        self.sorted_y = false;
        self.tops.clear();
        self.prefix_height.clear();
        self.first_nonleaf = NONE;
        self.nonleaf_end = 0;
        if tree.laid == 0 {
            return;
        }
        self.tops.reserve(self.kids.len());
        self.prefix_height.reserve(self.kids.len());
        let mut prev_y = 0.0;
        let mut max_height = 0.0f32;
        for (i, k) in self.kids.iter_mut().enumerate() {
            let Some(b) = tree.bounds.get(k.idx as usize) else { return };
            if k.runs_hidden || b.y < prev_y || ![b.x, b.y, b.w, b.h].iter().all(|&v| v.is_finite() && v >= 0.0) {
                return;
            }
            k.bounds_are_rect = tree.rects.get(k.idx as usize) == Some(b);
            prev_y = b.y;
            max_height = max_height.max(b.h);
            self.tops.push(b.y);
            self.prefix_height.push(max_height);
            if !k.leaf {
                self.first_nonleaf = self.first_nonleaf.min(i as u32);
                self.nonleaf_end = i as u32 + 1;
            }
        }
        self.sorted_y = true;
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn warm_labels(&self, tree: &Tree, scale: f32, budget: &mut usize) {
        for k in &self.kids {
            if *budget == 0 { break; }
            let row = &tree.nodes[k.idx as usize];
            if k.leaf || (row.extra(tree).hover == NONE && row.extra(tree).active == NONE) { continue; }
            let idx = row.first_child;
            let n = &tree.nodes[idx as usize];
            let Kind::Text(text) = n.kind(tree) else { continue };
            if n.first_child != NONE || text.len > 64 || n.style.font != crate::style::Font::MONO { continue; }
            let width = content_box(tree.rects[idx as usize], &n.style).w;
            let node = Some(crate::text::TextNode { serial: tree.serial, idx, memo: n.text_memo(tree) });
            crate::text::with_layout_node(node, tree.str(text), &n.style, Some(width), scale, |_| {});
            *budget -= 1;
        }
    }

    /// Only skip whole runs that the per-child intersection would reject. The tallest child
    /// through each index gives a monotone bottom bound even for overlapping rows.
    /// Translate before adding height, just as `Rect::offset` then `Rect::intersect` do.
    #[inline(never)]
    fn candidates(&self, ctx: &Ctx) -> (std::ops::Range<usize>, bool) {
        let clip = ctx.clip.rect;
        let bottom = clip.y + clip.h;
        if !self.sorted_y
            || ![ctx.scroll_x, ctx.scroll_y, clip.x, clip.y, clip.w, clip.h, bottom].iter().all(|v| v.is_finite())
        {
            return (0..self.kids.len(), false);
        }
        let (mut start, mut hi) = (0, self.tops.len());
        if hi != 0 && (self.tops[0] - ctx.scroll_y) + self.prefix_height[0] > clip.y {
            hi = 0;
        }
        while start < hi {
            let i = usize::midpoint(start, hi);
            if (self.tops[i] - ctx.scroll_y) + self.prefix_height[i] <= clip.y {
                start = i + 1;
            } else {
                hi = i;
            }
        }
        let rest = &self.tops[start..];
        let mut end = start;
        for chunk in rest.as_chunks::<8>().0.iter().take(8) {
            if chunk[7] - ctx.scroll_y >= bottom {
                return (start..end + chunk.iter().filter(|&&y| y - ctx.scroll_y < bottom).count(), true);
            }
            end += 8;
        }
        end += self.tops[end..].partition_point(|&y| y - ctx.scroll_y < bottom);
        (start..end, true)
    }

    /// Return the kept non-leaves outside the binary search, in painter order.
    /// Usually at most one child per path (focus, hover). Look up ids rather
    /// than arena positions: keyed children may share an id even across paths.
    /// More than two matches fall back to the ordinary ordered-by-child walk.
    fn kept(&mut self, tree: &Tree, parent: u64, keep: &[u64], range: &std::ops::Range<usize>) -> Option<[usize; 2]> {
        let mut extra = [usize::MAX; 2];
        if !keep.is_empty() && self.nonleaf_end != 0 {
            let id = |i: usize| n_id(tree.nodes[self.kids[i].idx as usize].extra(tree).key, parent, i as u64);
            let mask = (2 * self.kids.len()).next_power_of_two() - 1;
            if self.id_slots.is_empty() || self.id_parent != parent {
                self.id_parent = parent;
                self.id_slots.clear();
                self.id_slots.resize(mask + 1, NONE);
                for (i, k) in self.kids.iter().enumerate() {
                    if k.leaf { continue; }
                    let mut at = (id(i) >> 1) as usize & mask;
                    while self.id_slots[at] != NONE { at = (at + 1) & mask; }
                    self.id_slots[at] = i as u32;
                }
            }
            for &key in keep {
                let mut at = (key >> 1) as usize & mask;
                while self.id_slots[at] != NONE {
                    let i = self.id_slots[at] as usize;
                    if !range.contains(&i) && id(i) == key && !extra.contains(&i) {
                        *extra.iter_mut().find(|v| **v == usize::MAX)? = i;
                    }
                    at = (at + 1) & mask;
                }
            }
            extra.sort_unstable();
        }
        Some(extra)
    }

    fn skipped_nonleaf(&self, range: &std::ops::Range<usize>, extra: [usize; 2]) -> bool {
        let skipped = |i: usize| !extra.contains(&i) && !self.kids[i].leaf;
        (self.first_nonleaf as usize..range.start).any(skipped)
            || (range.end..self.nonleaf_end as usize).rev().any(skipped)
    }
}

/// Radii clamped to fit the box (`rounded_full` stores infinity).
fn fit_radii(r: [f32; 4], rect: Rect) -> [f32; 4] {
    let max = rect.w.min(rect.h) / 2.0;
    r.map(|v| v.min(max).max(0.0))
}

/// Whether a node's background and border can go out as one quad ahead of its contents: it has a solid
/// background and a border, and nothing it holds can paint into the border band, where a second quad over the
/// background would apply the edge's coverage twice and tint the edge pixels with the page behind it.
fn merges_border(s: &Style, kind: &Kind, tree: &Tree, idx: u32) -> bool {
    if !s.bg.paints() || s.gradient != 0 || !has_border(s) || s.overflow != Overflow::Visible || !matches!(kind, Kind::Box | Kind::Text(_)) {
        return false;
    }
    let r = tree.rects[idx as usize];
    let (x0, y0, x1, y1) = (r.x + s.border[3], r.y + s.border[0], r.x + r.w - s.border[1], r.y + r.h - s.border[2]);
    tree.children(idx).all(|c| tree.bounds.get(c as usize).is_some_and(|b| b.x >= x0 && b.y >= y0 && b.x + b.w <= x1 && b.y + b.h <= y1))
}

/// The box as the GPU draws it, its edges on whole device pixels: the size a radius has to fit, so a capsule's ends are half circles of the box that is drawn.
fn snapped(r: Rect, scale: f32) -> Rect {
    let px = |v: f32| crate::gpu::round_px(v * scale) / scale;
    let (x0, y0, x1, y1) = (px(r.x), px(r.y), px(r.x + r.w), px(r.y + r.h));
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

fn fade(c: Color, opacity: f32) -> Color {
    c.alpha(opacity)
}

/// Predicates depending only on the style, shared by nodes that share a builder style.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StyleFlags(u8);

impl StyleFlags {
    const RADIUS: u8 = 1;
    const BORDER: u8 = 2;
    const BOX: u8 = 4;
    const SOLID: u8 = 8;
    const CAPTURE: u8 = 16;
    const EFFECT: u8 = 32;
    /// An effect or an offset draws it away from where layout put it.
    const MOVES: u8 = 64;

    pub(crate) fn of(s: &Style) -> Self {
        let sh = s.shadow;
        let shadow = sh.color.paints() && (sh.blur > 0.0 || sh.spread != 0.0 || sh.x != 0.0 || sh.y != 0.0);
        let fill = if shadow || s.backdrop_blur > 0.0 || s.gradient != 0 {
            Self::BOX
        } else if s.bg.paints() {
            Self::SOLID
        } else {
            0
        };
        Self(if s.radius != [0.0; 4] { Self::RADIUS } else { 0 }
            | if s.effect() { Self::EFFECT } else { 0 }
            | if has_border(s) { Self::BORDER } else { 0 }
            | if cfg!(not(target_arch = "wasm32")) && s.cursor == crate::style::Cursor::Arrow
                && s.flags & Style::HIDDEN == 0 && s.overflow == Overflow::Visible
                && s.transition == crate::style::Spring::NONE
                && !s.moves() && s.bg.a >= 0.0 && s.color.a >= 0.0 { Self::CAPTURE } else { 0 }
            | if s.moves() { Self::MOVES } else { 0 }
            | fill)
    }
}

/// A square clip can share the recording's clip if it cuts neither unsnapped
/// hits nor snapped fills. Leave room for glyph bearings around text boxes.
#[cfg(not(target_arch = "wasm32"))]
fn vacuous_clip(tree: &Tree, idx: u32, scale: f32) -> bool {
    let n = &tree.nodes[idx as usize];
    let s = &n.style;
    let flags = n.paint_flags();
    if !matches!(n.kind(tree), Kind::Box) || s.overflow != Overflow::Clip
        || s.cursor != crate::style::Cursor::Arrow || s.flags & Style::HIDDEN != 0 || s.transition != crate::style::Spring::NONE
        || s.radius != [0.0; 4] || s.fade != [0.0; 4]
        || flags.0 & (StyleFlags::RADIUS | StyleFlags::BOX | StyleFlags::BORDER | StyleFlags::MOVES) != 0
        || tree.rects.len() != tree.nodes.len()
    { return false; }
    let raw_outer = tree.rects[idx as usize];
    let outer = snapped(raw_outer, scale);
    if !(raw_outer.w > 0.0 && raw_outer.h > 0.0 && outer.w > 0.0 && outer.h > 0.0) { return false; }
    if n.first_child == NONE { return true; }

    let inside = |r: Rect, b: Rect| r.x >= b.x && r.y >= b.y && r.x + r.w <= b.x + b.w && r.y + r.h <= b.y + b.h;
    let mut d = n.first_child;
    for _ in 0..32 {
        let dn = &tree.nodes[d as usize];
        let ds = &dn.style;
        let df = dn.paint_flags();
        if dn.above() || df.0 & (StyleFlags::BOX | StyleFlags::BORDER | StyleFlags::MOVES) != 0 || ds.fade != [0.0; 4]
            || ds.transition != crate::style::Spring::NONE || ds.flags & Style::HIDDEN != 0
            || !matches!(ds.overflow, Overflow::Visible | Overflow::Clip) || ds.cursor != crate::style::Cursor::Arrow
        { return false; }
        let dr = tree.rects[d as usize];
        let ds_snap = snapped(dr, scale);
        if !inside(dr, raw_outer) || !inside(ds_snap, outer) { return false; }
        match dn.kind(tree) {
            Kind::Box => {}
            Kind::Text(_) => {
                if ds.italic || ds.stroke != 0.0 || !ds.font.is_permanent() { return false; }
                let mx = (0.3 * ds.font_size).max(2.5);
                let my = (0.2 * ds.font_size).max(1.5);
                if !(dr.x >= raw_outer.x + mx && dr.y >= raw_outer.y + my
                    && dr.x + dr.w + mx <= raw_outer.x + raw_outer.w && dr.y + dr.h + my <= raw_outer.y + raw_outer.h)
                { return false; }
            }
            _ => return false,
        }
        if dn.first_child != NONE {
            d = dn.first_child;
            continue;
        }
        while tree.nodes[d as usize].next == NONE {
            d = tree.nodes[d as usize].parent;
            if d == idx { return true; }
        }
        d = tree.nodes[d as usize].next;
    }
    false
}

/// Where paint writes: the node list for input, the scene for the GPU, and the rects of nodes with
/// tooltips. And whether it may skip subtrees outside the clip, the ids it must not skip, and
/// whether it did.
struct Out<'a> {
    #[cfg(target_os = "macos")]
    splice: Option<&'a mut ScrollerSplice>,
    #[cfg(target_os = "macos")]
    unstyled_hover: bool,
    nodes: &'a mut FrameList,
    scene: &'a mut Scene,
    /// What `.above_native()` nodes paint, for the layer above the hosted views.
    upper: &'a mut Scene,
    tips: &'a mut Vec<Rect>,
    lenses: &'a mut Vec<Lens>,
    inside: &'a mut Vec<Inside>,
    #[cfg(not(target_arch = "wasm32"))]
    natives: &'a mut Vec<Placement>,
    /// The frame's text for the native controls, kept from frame to frame: a placement names a span
    /// in it, so no control's text is copied into a `String` for layout or paint.
    #[cfg(not(target_arch = "wasm32"))]
    texts: &'a mut String,
    /// Coffee's own drawing that lies over a hosted view and takes the pointer, with the native
    /// views it was painted over.
    #[cfg(not(target_arch = "wasm32"))]
    chrome: &'a mut Vec<Piece>,
    cull: bool,
    /// Off while a press goes on or once a kept node's tree was rebuilt: such a frame culls, but
    /// its ink isn't drawn again, so see `retains`.
    #[cfg(not(target_arch = "wasm32"))]
    retain: bool,
    keep: &'a [u64],
    culled: bool,
    passive: bool,
    /// Some while proving a row or view pure; a failing proof still paints normally.
    #[cfg(not(target_arch = "wasm32"))]
    recording: Option<bool>,
    #[cfg(not(target_arch = "wasm32"))]
    recording_unhovered_view: bool,
    #[cfg(not(target_arch = "wasm32"))]
    /// First fixed-size leaf label in this recording: node and primitive range.
    live_label: Option<(u32, usize, usize)>,
    #[cfg(not(target_arch = "wasm32"))]
    symbols: Symbols,
    #[cfg(not(target_arch = "wasm32"))]
    hot_bloom: u64,
    #[cfg(not(target_arch = "wasm32"))]
    hover_root: u32,
    #[cfg(not(target_arch = "wasm32"))]
    first_bottom: f32,
    #[cfg(not(target_arch = "wasm32"))]
    wrapped: bool,
    #[cfg(not(target_arch = "wasm32"))]
    tie_top: f32,
    #[cfg(not(target_arch = "wasm32"))]
    warm_budget: usize,
    /// Nodes `paint_node` visited in this paint (`debug_assertions` only).
    #[cfg(debug_assertions)]
    painted: usize,
}

/// Only a live paint can fall through to paint_node. Probing an entrant
/// must not run a failed node's side effects before the full-paint fallback.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
enum Capture {
    Paint(usize),
    Whole(usize),
    #[cfg(target_os = "macos")]
    Splice(f32),
    #[cfg(target_os = "macos")]
    Card(f32),
}

/// Where a recording started in each list paint fills.
#[cfg(not(target_arch = "wasm32"))]
struct Mark {
    images: usize,
    quads: usize,
    shadows: usize,
    fills: usize,
    colors: usize,
    blurs: usize,
    nodes: usize,
    first: usize,
    whole: bool,
}

/// A hit-intercepting piece of Coffee's own drawing, and how many native views were painted before
/// it: those are the ones it lies over.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
pub(crate) struct Piece {
    pub rect: Rect,
    pub over: u32,
}

impl Out<'_> {
    #[inline]
    fn push_node(&mut self, ctx: Ctx, tree: CompactTreeRef, hit: Hit, idx: u32, id: u64, rect: Rect) -> u32 {
        let me = self.nodes.len() as u32;
        self.nodes.push(FrameNode::new(id, tree, idx, rect, ctx.clip_slot, hit), ctx.parent);
        me
    }

    /// Whether to record rows, tapes and tiles, and warm them.
    #[cfg(not(target_arch = "wasm32"))]
    fn retains(&self) -> bool {
        self.cull && self.retain
    }

    #[cfg(target_os = "macos")]
    fn allows_splice(&self) -> bool {
        self.retains() && (self.hot_bloom == 0 || self.unstyled_hover)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn hot(&self, id: u64, input: &crate::input::InputState) -> bool {
        self.hot_bloom & id_bit(id) != 0
            && (input.hovered.contains(&id) || input.pressed == Some(id) || self.keep.contains(&id))
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    fn capture_label(&mut self, whole: bool, ctx: &Ctx, tree: &Tree, idx: u32, text: &str, rect: Rect, opacity: f32, scale: f32) {
        let n = &tree.nodes[idx as usize];
        let style = &n.style;
        let node = Some(crate::text::TextNode { serial: tree.serial, idx, memo: n.text_memo(tree) });
        let content = content_box(rect, style);
        let color = fade(style.color, opacity);
        let eligible = style.font.is_permanent()
            && (style.pad[0] == 0.0 || self.recording_unhovered_view && self.hover_root != NONE && ctx.scroll_y == 0.0)
            && style.border[0] == 0.0 && !text.is_empty() && color.a > 0.0;
        if !eligible {
            self.recording = Some(false);
            if !whole { paint_text(node, text, style, content, color, scale, ctx.clip_id, self.scene); }
            return;
        }
        crate::text::with_layout_node(node, text, style, Some(content.w), scale, |laid| {
            let complete = match laid.lines.len() {
                1 => true,
                2..=32 if whole => true,
                2..=32 => {
                    self.wrapped = true;
                    let c = ctx.clip.rect;
                    rect.y >= c.y && rect.y + rect.h <= c.y + c.h && content.h * scale >= 1.0
                        && laid.lines.iter().all(|l| l.glyphs.is_empty() || (l.raster_y[0].is_finite() && l.raster_y[1].is_finite()
                            && l.raster_y[1] >= 0.0 && l.raster_y[0] <= content.h - 1.0 / scale))
                }
                _ => false,
            };
            let stationary = self.recording_unhovered_view && ctx.scroll_y == 0.0;
            self.recording = Some(complete && (stationary || laid.glyphs.iter().all(|g| {
                let y = g.y * scale;
                let gap = (y.fract() - 0.5).abs();
                if gap == 0.0 {
                    self.first_bottom = self.first_bottom.min(rect.y * scale + y);
                    if whole {
                        self.tie_top = self.tie_top.max(if rect.y < 0.0 { f32::INFINITY } else { rect.h });
                    }
                }
                (0.0..=4096.0).contains(&y) && (gap == 0.0 || gap > 0.001)
            })));
            if whole && self.recording != Some(true) { return; }
            let begin = self.scene.primitives.len();
            paint_text_lines(laid, style, content, color, scale, ctx.clip_id, self.scene, whole);
            if !whole && stationary && laid.lines.len() == 1 && self.live_label.is_none() && n.first_child == NONE
                && matches!((style.w, style.h), (crate::style::Len::Px(_), crate::style::Len::Px(_)))
            {
                self.live_label = Some((idx, begin, self.scene.primitives.len()));
            }
        });
    }

    #[cfg(target_os = "macos")]
    fn item_after_fill(&self, id: ClipId) -> bool {
        matches!(self.scene.primitives.last(), Some(scene::Primitive::Solid { clip, .. }) if clip.clip() == id)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn single_clip(&self, clip_id: ClipId, first: usize, start: usize) -> bool {
        let ink = &self.scene.primitives[first..];
        !ink.is_empty() && ink.len() <= 4096 && self.nodes.len() - start <= 4096 && ink.iter().all(|p| match p {
            scene::Primitive::Solid { clip, .. } => !clip.rich() && clip.clip() == clip_id,
            scene::Primitive::Glyph(g) => !g.rich() && g.clip() == clip_id,
            _ => false,
        })
    }

    /// The recording ended: true if all its ink is plain and on `clip_id`.
    #[cfg(not(target_arch = "wasm32"))]
    fn end_recording(&mut self, mark: &Mark, clip_id: ClipId, first: usize, start: usize) -> bool {
        let pure = self.recording.take() == Some(true);
        if !mark.whole {
            return pure && self.single_clip(clip_id, first, start);
        }
        let ink = &self.scene.primitives[first..];
        pure && SCRATCH.with_borrow(|s| s.owners.len() == ink.len()) && self.single_clip_ink(ink, clip_id, start)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn single_clip_ink(&self, ink: &[scene::Primitive], clip_id: ClipId, start: usize) -> bool {
        self.checked_ink(ink, clip_id, start, true)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn checked_ink(&self, ink: &[scene::Primitive], clip_id: ClipId, start: usize, mut after_fill: bool) -> bool {
        !ink.is_empty() && ink.len() <= 4096 && self.nodes.len() - start <= 4096 && ink.iter().all(|p| {
            let ok = match p {
                scene::Primitive::Solid { clip, .. } => !clip.rich() && clip.clip() == clip_id,
                scene::Primitive::Glyph(g) => !g.rich() && g.clip() == clip_id,
                scene::Primitive::Image(i) => {
                    let im = &self.scene.images[*i as usize];
                    !after_fill && im.clip == clip_id && im.uv == Rect::new(0.0, 0.0, 1.0, 1.0)
                        && im.tint == Color::TRANSPARENT && !im.crop && !im.p3 && im.opacity >= 0.0
                }
                _ => false,
            };
            after_fill = matches!(p, scene::Primitive::Solid { radius, .. } if *radius == 0.0);
            ok
        })
    }

    /// Undoes a whole recording that failed: the primitives, images, side tables
    /// and nodes painted from `at` on.
    #[cfg(not(target_arch = "wasm32"))]
    fn discard(&mut self, at: &Mark) {
        let scene = &mut *self.scene;
        debug_assert!(at.whole);
        scene.primitives.truncate(at.first);
        scene.images.truncate(at.images);
        scene.quads.truncate(at.quads);
        scene.shadows.truncate(at.shadows);
        scene.fills.truncate(at.fills);
        scene.colors.truncate(at.colors);
        scene.blurs.truncate(at.blurs);
        self.nodes.discard_recording(at.nodes);
    }

    /// Starts a recording at `first`/`start`. A whole one gets an unbounded clip.
    #[cfg(not(target_arch = "wasm32"))]
    fn record<'a>(&mut self, ctx: Ctx<'a>, whole: bool) -> (Ctx<'a>, Mark) {
        self.recording = Some(true);
        let s = &*self.scene;
        let mark = Mark {
            first: s.primitives.len(), images: s.images.len(), quads: s.quads.len(), shadows: s.shadows.len(),
            fills: s.fills.len(), colors: s.colors.len(), blurs: s.blurs.len(), nodes: self.nodes.len(), whole: false,
        };
        self.symbols.len = 0;
        if !whole { return (ctx, mark); }
        self.tie_top = f32::NEG_INFINITY;
        SCRATCH.with_borrow_mut(|s| {
            s.owners.clear();
            s.first = mark.first;
        });
        (Ctx { clip: &Clip::NONE, ..ctx }, Mark { whole: true, ..mark })
    }

    /// The scene a node at `upper` paints into.
    fn scene(&mut self, upper: bool) -> &mut Scene {
        if upper { self.upper } else { self.scene }
    }
}

/// The stationary pieces on either side of one grid or list. Tiles can change
/// the image count, rows the retained draw count, and both the flat hit count.
/// The other tables (including clips) keep their full-paint indices.
#[cfg(target_os = "macos")]
#[derive(Default)]
pub(crate) struct ScrollerSplice {
    pub(crate) presented: bool,
    /// A list of passive retained rows instead of individual tiles.
    rows: bool,
    /// Whole variable-height rows, with optional live image prefixes.
    cards: bool,
    /// Scratch for recording the largest entering card, in either frame scene.
    card_ink: usize,
    cells_mode: bool,
    /// Distance to a potential equal row. Only a hint: verify every new build.
    repeat: usize,
    tiles: Vec<ReadyTile>,
    /// Direct-mapped by item number. The owner build and geometry are pinned;
    /// invalidate on every entering item (including one returning after a gap).
    slots: Vec<Option<TileSlot>>,
    last: Point,
    valid: bool,
    view: u32,
    idx: u32,
    item: u32,
    id: u64,
    parent: u32,
    clip: ClipId,
    slot: u32,
    outer: Point,
    views: Vec<(u32, u32, u64)>,
    scrolls: Vec<(u64, Point, bool)>,
    fields: Vec<(u64, u64)>,
    symbols: Vec<(u64, scene::ImageId)>,
    scale: f32,
    bounds: Rect,
    epochs: (u64, u64, u32),
    ink: Scene,
    suffix_retained: Vec<scene::RetainedDraw>,
    prefix: FrameList,
    suffix: Vec<(FrameNode, u32)>,
    start: Cut,
    end: Cut,
    natives: usize,
    passive: bool,
    culled: bool,
}

#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Default)]
struct Cut { ink: usize, images: usize, nodes: usize, retained: usize }

#[cfg(target_os = "macos")]
impl Cut {
    fn at(scene: &Scene, nodes: &FrameList) -> Self {
        Self { ink: scene.primitives.len(), images: scene.images.len(), nodes: nodes.len(), retained: scene.retained.len() }
    }
}

#[cfg(target_os = "macos")]
impl ScrollerSplice {
    fn epochs() -> (u64, u64, u32) { (image::epoch(), FONT_EPOCH.get(), crate::layout::measure_epoch()) }

    fn candidate(cx: &Cx, window: usize, out: &Out) -> bool {
        let w = &cx.windows[window];
        out.allows_splice() && cx.running.is_none() && !cx.shooting && !w.moved && !w.needs_layout
            && w.hot_morph.is_none() && w.active_field.is_none() && w.input.focus.is_none()
            && !w.ever_indicators && w.views.len() <= 32 && w.item_trees.len() == 1
            && w.item_trees.values().next().is_some_and(|s| !s.may_embed && s.items.first().is_some_and(|(i, t)| {
                tile_source(t).is_some() || (2..=256).contains(&t.nodes.len()) && s.tapes.get(ItemTape::slot(*i, &s.tapes))
                    .is_some_and(|tape| matches!(&tape.ink, ItemInk::Row(r) if r.passive))
            }))
    }

    /// Only built-in fonts and symbols can be stationary. Keep file images in
    /// the live loop: newly completed decodes are requested there every frame.
    fn begin(&mut self, cx: &Cx, window: usize, bounds: Rect) -> bool {
        use crate::style::Font;
        let w = &cx.windows[window];
        self.valid = false;
        self.presented = false;
        self.rows = false;
        self.cards = false;
        self.cells_mode = false;
        self.tiles.clear();
        self.slots.clear();
        self.id = 0;
        self.views.clear();
        self.scrolls.clear();
        self.fields.clear();
        self.symbols.clear();
        self.ink.clear();
        self.suffix_retained.clear();
        self.prefix.clear();
        self.bounds = bounds;
        self.scale = w.scale as f32;
        self.epochs = Self::epochs();
        let mut items = false;
        for &view in &w.views {
            let slot = &cx.slots[view as usize];
            let Some(t) = slot.tree.as_deref() else { return false };
            if view >= 8192 || t.laid == 0 || t.serial == 0 || slot.dirty || slot.value.is_none() || t.nodes.len() > 2048 || t.any_effects() { return false; }
            for n in &t.nodes {
                if n.above() || n.style.flags & Style::INDICATORS != 0 { return false; }
                match n.kind(t) {
                    Kind::Items { .. } if !items => items = true,
                    Kind::Image(ImageSrc::Symbol(_)) | Kind::View { .. } | Kind::Box | Kind::Native(_) => {}
                    Kind::Text(_) | Kind::Input { .. } if matches!(n.style.font, Font::SYSTEM | Font::MONO | Font::TABULAR | Font::TABULAR_SLASHED) => {}
                    _ => return false,
                }
            }
            self.views.push((view, t.serial, t.laid));
        }
        self.valid = items;
        items
    }

    fn current(&self, cx: &mut Cx, window: usize, bounds: Rect) -> bool {
        let w = &cx.windows[window];
        if !self.valid || self.bounds != bounds || self.scale != w.scale as f32 || self.epochs != Self::epochs()
            || w.views.len() != self.views.len() || !w.item_trees.contains_key(&self.id)
            || !w.native.stationary(self.natives) || !self.views.iter().zip(&w.views).all(|(&(view, serial, laid), &v)| {
                let slot = &cx.slots[v as usize];
                v == view && !slot.dirty && slot.value.is_some() && slot.tree.as_ref().is_some_and(|t| t.serial == serial && t.laid == laid)
            }) || !self.fields.iter().all(|&(id, version)| w.fields.get(&id).is_some_and(|f| {
                let m = f.model.borrow();
                m.version() == version && m.marked().is_none()
            }))
        { return false; }
        let images = cx.images.get_mut();
        let draws = self.ink.retained.iter().chain(&self.suffix_retained);
        self.symbols.iter().chain(draws.flat_map(|d| d.chunk.symbols.iter())).all(|&(k, id)| images.touch_symbol(k, id))
    }

    /// Copy every stationary side table. Register retained draws through the
    /// Scene API to keep the logical length and texture residency flags exact.
    fn copy_tables(dst: &mut Scene, src: &Scene, a: Cut) {
        dst.clear();
        for d in &src.retained[..a.retained] { dst.retain_draw(&d.chunk, d.clip, d.dy); }
        dst.primitives.clear();
        dst.primitives.extend_from_slice(&src.primitives[..a.ink]);
        dst.images.extend_from_slice(&src.images[..a.images]);
        dst.clips.clone_from(&src.clips);
        dst.colors.extend_from_slice(&src.colors);
        dst.quads.extend_from_slice(&src.quads);
        dst.shadows.extend_from_slice(&src.shadows);
        dst.blurs.extend_from_slice(&src.blurs);
        dst.fills.extend_from_slice(&src.fills);
    }

    fn capture(&mut self, cx: &Cx, out: &Out) {
        let s = &*out.scene;
        let (a, b) = (self.start, self.end);
        self.valid = self.valid && self.id != 0 && !cx.paint_skipped && out.upper.clips.len() == 1
            && s.points.is_empty() && s.edges.is_empty() && out.tips.is_empty() && out.lenses.is_empty();
        if !self.valid { return; }
        if self.cards {
            self.card_ink = s.retained[a.retained..b.retained].iter().map(|d| d.chunk.ink.capacity()).max().unwrap_or(0);
        } else if !self.rows {
            let room = (b.nodes - a.nodes + 16).next_power_of_two();
            self.tiles.reserve(room);
            self.slots.resize_with(room.min(128), || None);
        }
        self.natives = out.natives.len();
        self.passive = out.passive;
        #[cfg(feature = "preheat")]
        { self.prefix.has_preloads = out.nodes.has_preloads; }
        self.culled = out.culled;
        for &(v, serial, _) in &self.views { self.prefix.track(TreeRef::View(v), serial); }
        self.suffix.clear();
        self.suffix.extend((b.nodes as u32..out.nodes.len() as u32).map(|i| (out.nodes.node_at(i), out.nodes.parent_at(i))));
        Self::copy_tables(&mut self.ink, s, a);
        self.ink.primitives.extend_from_slice(&s.primitives[b.ink..]);
        self.ink.images.extend_from_slice(&s.images[b.images..]);
        self.suffix_retained.extend_from_slice(&s.retained[b.retained..]);
        self.valid = self.ink.images.iter().all(|i| self.symbols.iter().any(|&(_, id)| id == i.id));
    }

    fn append_suffix(&self, scene: &mut Scene, nodes: &mut FrameList, displaced: bool) {
        let image_delta = (scene.images.len() as u32).wrapping_sub(self.end.images as u32);
        scene.images.extend_from_slice(&self.ink.images[self.start.images..]);
        for &p in &self.ink.primitives[self.start.ink..] {
            match p {
                scene::Primitive::Image(i) => scene.primitives.push(scene::Primitive::Image(i.wrapping_add(image_delta))),
                scene::Primitive::Retained(i) if !displaced => {
                    let d = &self.suffix_retained[i as usize - self.end.retained];
                    scene.retain_draw(&d.chunk, d.clip, d.dy);
                }
                _ => scene.primitives.push(p),
            }
        }
        let node_delta = (nodes.len() as u32).wrapping_sub(self.end.nodes as u32);
        for &(n, parent) in &self.suffix {
            let moved = parent != NONE && parent >= self.end.nodes as u32;
            nodes.push(n, if moved { parent.wrapping_add(node_delta) } else { parent });
        }
    }

    /// Same visible set and every texture still live: only the unrounded hit
    /// origins and tile bounds change. Validate the whole range before
    /// editing the last presented scene, including both snapped edges.
    fn translate(&mut self, cx: &mut Cx, window: usize, scroll: Point, scene: &mut Scene) -> bool {
        let w = &mut cx.windows[window];
        let visible = &cx.visible_scratch;
        if !self.presented || self.tiles.len() != visible.len() || visible.is_empty()
            || self.last.x != scroll.x || self.last.y == scroll.y || w.drawn_at.is_none()
        { return false; }
        let clip = self.ink.clips[self.clip.0 as usize].rect;
        if w.drawn.images.len() == self.ink.images.len() {
            if !self.move_solids(visible, clip, scroll.y) { return false; }
            let nodes = w.input.tile_nodes(self.start.nodes, visible.len());
            let ink = &mut w.drawn.primitives[self.start.ink..][..visible.len()];
            for ((tile, n), p) in self.tiles.iter().zip(nodes).zip(ink) {
                let scene::Primitive::Solid { bounds, .. } = p else { unreachable!() };
                n.rect.y = tile.y;
                bounds.y = tile.y;
            }
        } else {
            if w.drawn.images.len() != self.ink.images.len() + visible.len() { return false; }
            let images = cx.images.get_mut();
            let drawn = &mut w.drawn.images[self.start.images..][..visible.len()];
            let scale = self.scale;
            let mut changed = false;
            for ((tile, &(i, cell)), im) in self.tiles.iter_mut().zip(visible).zip(&*drawn) {
                if tile.i != i || !images.touch_ready(tile.key, im.id) { return false; }
                let y = cell.y - scroll.y;
                if y >= clip.y + clip.h || y + cell.h <= clip.y { return false; }
                let top = crate::gpu::round_px(y * scale) / scale;
                let bottom = crate::gpu::round_px((y + cell.h) * scale) / scale;
                if bottom - top != im.bounds.h { return false; }
                changed |= top != im.bounds.y;
                tile.y = y;
                tile.top = top;
            }
            if !changed { return false; }
            let nodes = w.input.tile_nodes(self.start.nodes, visible.len());
            for ((tile, n), im) in self.tiles.iter().zip(nodes).zip(drawn) {
                n.rect.y = tile.y;
                im.bounds.y = tile.top;
            }
        }
        std::mem::swap(scene, &mut w.drawn);
        self.last = scroll;
        true
    }

    /// Solids keep unsnapped origins, but a different snapped height can
    /// change a fitted radius. On any mismatch replay replaces all tiles.
    fn move_solids(&mut self, visible: &[(u32, Rect)], clip: Rect, scroll: f32) -> bool {
        let mut changed = false;
        for (tile, &(i, cell)) in self.tiles.iter_mut().zip(visible) {
            let y = cell.y - scroll;
            if tile.i != i || y >= clip.y + clip.h || y + cell.h <= clip.y { return false; }
            let top = crate::gpu::round_px(y * self.scale) / self.scale;
            let bottom = crate::gpu::round_px((y + cell.h) * self.scale) / self.scale;
            if bottom - top != tile.height { return false; }
            changed |= tile.y != y;
            tile.y = y;
        }
        changed
    }

    /// Can we keep the presented chrome in place while replacing its tiles?
    /// The new set can lose tiles to culling or a pending image, but each
    /// contributes at most one primitive. To match the old scene's length,
    /// its first tile must therefore be among the first `extra + 1` cells.
    fn displaced(&self, drawn: &Scene, visible: &[(u32, Rect)], scroll: f32) -> bool {
        if !self.presented || self.tiles.is_empty() { return false; }
        let Some(extra) = visible.len().checked_sub(self.tiles.len()) else { return true };
        let first = &visible[..=extra];
        match drawn.primitives[self.start.ink] {
            scene::Primitive::Solid { bounds, .. } => first.iter().all(|(_, r)| r.y - scroll != bounds.y),
            scene::Primitive::Image(i) => {
                let y = drawn.images[i as usize].bounds.y;
                first.iter().all(|(_, r)| crate::gpu::round_px((r.y - scroll) * self.scale) / self.scale != y)
            }
            _ => false,
        }
    }

    /// The fast case just appends. On reversal (or a jump) recover the warm
    /// fringe, recycle both ends first, then merge the sorted survivors.
    fn reconcile_rows(cx: &mut Cx, set: &mut crate::app::ItemSet, serial: u32, visible: &[(u32, Rect)]) {
        if ItemTape::advance(set, visible, &mut cx.tree_pool).is_some() { return; }
        ItemTape::fringe(set, serial, visible, &mut cx.tree_pool);
        let mut wanted = visible.iter().peekable();
        cx.recycle(set.items.extract_if(.., |(j, _)| {
            while wanted.next_if(|(i, _)| i < j).is_some() {}
            wanted.next_if(|(i, _)| i == j).is_none()
        }));
        if let Some((last, _)) = set.items.last() && *last != visible[set.items.len() - 1].0 {
            std::mem::swap(&mut set.items, &mut set.prev);
        }
    }

    fn fill_rows(cx: &mut Cx, set: &mut crate::app::ItemSet, visible: &[(u32, Rect)], built: &mut [bool],
                 mut build: impl FnMut(&mut Cx, u32, &mut Tree)) {
        let mut prev = set.prev.drain(..).peekable();
        for (pos, &(i, _)) in visible.iter().enumerate().skip(set.items.len()) {
            let t = if let Some((_, t)) = prev.next_if(|&(j, _)| j == i) {
                t
            } else {
                let mut t = cx.tree_pool.pop().unwrap_or_default();
                build(cx, i, &mut t);
                set.may_embed |= t.embeds;
                built[pos] = true;
                t
            };
            set.items.push((i, t));
        }
        debug_assert!(prev.next().is_none());
    }

    fn replay_rows(&mut self, cx: &mut Cx, window: usize, scroll: Point, scene: &mut Scene) -> Option<bool> {
        let y = scroll.y * self.scale;
        if scroll.x != self.last.x || !(0.0..4194304.0).contains(&y) || y.fract() != 0.0 || cx.anims.has_targets()
            || cx.visible_scratch.len() + 4 >= cx.windows[window].item_trees.get(&self.id)?.tapes.len()
        { return None; }
        let mut set = cx.windows[window].item_trees.remove(&self.id)?;
        let visible = std::mem::take(&mut cx.visible_scratch);
        let serial = cx.slots[self.view as usize].tree.as_ref().unwrap().serial;
        Self::reconcile_rows(cx, &mut set, serial, &visible);
        let mut built = [false; 256];
        if set.items.len() < visible.len() {
            let tree = cx.slots[self.view as usize].tree.take().unwrap();
            let mut batch = ItemBatch::default();
            Self::fill_rows(cx, &mut set, &visible, &mut built, |cx, i, t| {
                cx.build_item(window, self.view, &tree, self.item, i, t, &mut batch);
            });
            cx.slots[self.view as usize].tree = Some(tree);
            if !self.cells_mode && !set.may_embed {
                let entrants = (0..visible.len()).filter(|&pos| built[pos]);
                cx.layout_selected(window, self.view, &mut set.items, &visible, entrants);
            }
        }
        let mut nodes = cx.windows[window].input.take_nodes();
        let keep = std::mem::take(&mut cx.windows[window].input.hovered);
        let ok = !set.may_embed && self.emit_rows(cx, &mut set, &visible, &built, scroll, scene, &mut nodes, &keep);
        cx.windows[window].input.hovered = keep;
        if !ok { nodes.clear(); }
        cx.windows[window].input.publish_nodes(nodes);
        cx.windows[window].item_trees.insert(self.id, set);
        cx.visible_scratch = visible;
        self.last = scroll;
        ok.then_some(false)
    }

    /// The owner, layout and measurement epochs are pinned. A survivor needs
    /// only its serial, retained ink and translated hit span, not a tree walk.
    #[allow(clippy::too_many_arguments)]
    fn emit_rows(&self, cx: &mut Cx, set: &mut crate::app::ItemSet, visible: &[(u32, Rect)], built: &[bool],
                 scroll: Point, scene: &mut Scene, nodes: &mut FrameList, keep: &[u64]) -> bool {
        if !nodes.copy_prefix(&self.prefix, self.start.nodes) { return false; }
        Self::copy_tables(scene, &self.ink, self.start);
        let clip = &self.ink.clips[self.clip.0 as usize];
        let scale = self.scale;
        if self.cards {
            nodes.reserve_tiles(64);
            scene.primitives.reserve(self.card_ink + 3 * set.tapes.len());
        }
        let mut out = Out { splice: None, unstyled_hover: false, scene, nodes, upper: &mut Scene::default(), tips: &mut Vec::new(),
            natives: &mut Vec::new(), texts: &mut String::new(), chrome: &mut Vec::new(), lenses: &mut Vec::new(), inside: &mut Vec::new(), cull: true, retain: true, keep,
            culled: false, passive: true, recording: None, recording_unhovered_view: false, live_label: None,
            symbols: Symbols::default(), hot_bloom: 0, hover_root: NONE, first_bottom: f32::NEG_INFINITY,
            wrapped: false, tie_top: f32::NEG_INFINITY, warm_budget: 0,
            #[cfg(debug_assertions)]
            painted: 0 };
        for (pos, &(i, cell)) in visible.iter().enumerate() {
            let slot = ItemTape::slot(i, &set.tapes);
            let index = std::num::NonZeroU32::new(i + 1).unwrap();
            let item = TreeRef::Item { view: self.view, items: self.id, index };
            let (j, t) = &set.items[pos];
            if *j != i { return false; }
            let serial = t.serial;
            let r = out.nodes.track(item, serial);
            #[cfg(feature = "preheat")]
            { out.nodes.has_preloads |= t.has_preloads; }
            if self.cards {
                let ctx = Ctx { parent: self.parent, parent_id: child_id(self.id, i as u64), clip, clip_id: self.clip,
                    clip_slot: self.slot, opacity: 1.0, scroll_x: scroll.x, scroll_y: scroll.y, passthrough: false, upper: false, lens: 0 };
                if !cx.paint_card(r, t, i, cell, ctx, scale, &mut out, &mut set.tapes, false, visible) { return false; }
                continue;
            }
            if built[pos] {
                let top = if self.cells_mode { cell.y } else {
                    let Some(b) = t.bounds.get(t.root as usize) else { return false };
                    b.y
                };
                let rec_y = scroll.y.min(((top - clip.rect.y.max(0.0)) * scale).floor() / scale);
                if rec_y < 0.0 { return false; }
                let ctx = Ctx { parent: self.parent, parent_id: child_id(self.id, i as u64), clip, clip_id: self.clip,
                    clip_slot: self.slot, opacity: 1.0, scroll_x: scroll.x, scroll_y: rec_y, passthrough: false, upper: false, lens: 0 };
                if self.cells_mode {
                    let (prior, tail) = set.items.split_at_mut(pos);
                    let t = &mut tail[0].1;
                    if t.root != 0 || !(BIG..=256).contains(&t.nodes.len()) || t.has_transitions
                        || !t.kinds.is_empty() || !t.cold_nodes.is_empty() || t.text_nodes < 32
                        || !matches!(t.nodes[2].style.font, crate::Font::SYSTEM | crate::Font::MONO)
                    { return false; }
                    debug_assert!(t.rects.is_empty() && t.bounds.is_empty() && t.laid == 0);
                    let shared = prior.get(pos.wrapping_sub(self.repeat)).and_then(|(j, source)| {
                        let donor = &set.tapes[ItemTape::slot(*j, &set.tapes)];
                        donor.match_cells(t, source, cell, ctx, scale)
                    });
                    let Some(tape) = ItemTape::acquire(&mut set.tapes, slot, false, shared.is_some(), visible) else { return false };
                    if !tape.record_cells(t, i, cell, r, ctx, scale, out.nodes, shared) { return false; }
                } else {
                    let Some(tape) = ItemTape::acquire(&mut set.tapes, slot, false, false, visible) else { return false };
                    if !tape.record_row(cx, t, i, cell, r, ctx, scale, &mut out) { return false; }
                }
            }
            let tape = &set.tapes[slot];
            let Some(row) = tape.splice_row(i, serial) else { return false };
            let dy = row.scroll.y - scroll.y;
            let top = tape.last_top - scroll.y;
            if !(top < clip.rect.y + clip.rect.h && top * scale >= -8192.0
                    && row.first_bottom + dy * scale > clip.rect.y.max(0.0) * scale)
            { return false; }
            out.scene.retain_draw(tape.shared.as_ref().unwrap_or(&row.chunk), self.clip, dy);
            out.nodes.append_row(self.parent, r, self.slot, dy, &row.nodes);
        }
        self.append_suffix(scene, nodes, false);
        true
    }

    fn replay(&mut self, cx: &mut Cx, window: usize, scene: &mut Scene) -> Option<bool> {
        let mut scroll = self.outer;
        for &(id, last, listens) in &self.scrolls {
            let repeat = cx.scroller_repeat(window, id);
            let s = &cx.windows[window].scrollers[&id];
            let p = cx.scroll_offset_for_paint(window, id, true, repeat, listens, s.axes, s.viewport, s.content, self.scale);
            if id == self.id {
                scroll.x += p.x;
                scroll.y += p.y;
            } else if p != last { return None; }
        }
        let clip = self.ink.clips[self.clip.0 as usize].rect;
        let tree = cx.slots[self.view as usize].tree.as_deref().unwrap();
        cx.windows[window].layout.visible_items(self.view, tree, self.idx, scroll, clip, &mut cx.visible_scratch);
        if self.rows { return self.replay_rows(cx, window, scroll, scene); }
        if self.translate(cx, window, scroll, scene) { return Some(true); }
        self.last = scroll;
        let mut set = cx.windows[window].item_trees.remove(&self.id).unwrap();
        let visible = std::mem::take(&mut cx.visible_scratch);
        let mut nodes = cx.windows[window].input.take_nodes();
        nodes.copy_prefix(&self.prefix, self.start.nodes);
        let matched = set.items.iter().zip(&visible).take_while(|(a, b)| a.0 == b.0).count();
        if matched < set.items.len() {
            let mut wanted = visible[matched..].iter().peekable();
            cx.recycle(set.items.extract_if(matched.., |(j, _)| {
                while wanted.next_if(|(i, _)| i < j).is_some() {}
                wanted.next_if(|(i, _)| i == j).is_none()
            }));
        }
        if set.items.len() < visible.len() {
            if let Some((last, _)) = set.items.last() && *last != visible[set.items.len() - 1].0 {
                std::mem::swap(&mut set.items, &mut set.prev);
            }
            let tree = cx.slots[self.view as usize].tree.take().unwrap();
            let mut batch = ItemBatch::default();
            let mut prev = set.prev.drain(..).peekable();
            for &(i, cell) in &visible[set.items.len()..] {
                let t = match prev.next_if(|&(j, _)| j == i) {
                    Some((_, t)) => t,
                    None => {
                        let bucket = i as usize & (self.slots.len() - 1);
                        self.slots[bucket] = None;
                        let mut t = cx.tree_pool.pop().unwrap_or_default();
                        cx.build_item(window, self.view, &tree, self.item, i, &mut t, &mut batch);
                        set.may_embed |= t.embeds;
                        if !crate::layout::layout_tile(&mut t, cell) || tile_source(&t).is_none() { self.valid = false; }
                        t
                    }
                };
                set.items.push((i, t));
            }
            cx.slots[self.view as usize].tree = Some(tree);
        }
        let w = &mut cx.windows[window];
        let displaced = self.valid && w.drawn_at.is_some() && self.displaced(&w.drawn, &visible, scroll.y);
        self.tiles.clear();
        if self.valid {
            if displaced {
                std::mem::swap(scene, &mut w.drawn);
                scene.primitives.truncate(self.start.ink);
                scene.images.truncate(self.start.images);
            } else {
                Self::copy_tables(scene, &self.ink, self.start);
            }
            for ((i, t), &(_, cell)) in set.items.iter().zip(&visible) {
                let index = std::num::NonZeroU32::new(*i + 1).unwrap();
                let bucket = *i as usize & (self.slots.len() - 1);
                let cached = &mut self.slots[bucket];
                if cached.as_ref().is_none_or(|c| c.i != *i) {
                    let kind = tile_source(t).unwrap();
                    let solid = if let TileKind::Solid = kind {
                        let s = &t.nodes[0].style;
                        let bg = scene::pack_color(fade(s.bg, s.opacity)).unwrap();
                        Some((s.radius[0], scene::ClipCurve::new(self.clip, s.curve, false), bg))
                    } else { None };
                    *cached = Some(TileSlot { i: *i, id: child_id(child_id(self.id, *i as u64), 0), serial: t.serial, solid });
                }
                let cached = cached.as_ref().unwrap();
                let r = nodes.track(TreeRef::Item { view: self.view, items: self.id, index }, cached.serial);
                let rect = cell.offset(-scroll.x, -scroll.y);
                if rect.intersect(&clip).is_empty() { continue; }
                nodes.push(FrameNode::new(cached.id, r, 0, rect, self.slot, Hit::Target), self.parent);
                let bounds = snapped(rect, self.scale);
                let ready = ReadyTile { i: *i, height: bounds.h, key: 0, top: 0.0, y: rect.y };
                if let Some((radius, clip, bg)) = cached.solid {
                    let radius = radius.min(bounds.w.min(bounds.h) / 2.0).max(0.0);
                    scene.primitives.push(scene::Primitive::Solid { bounds: rect, radius, clip, bg });
                    self.tiles.push(ready);
                    continue;
                }
                let slot = ItemTape::slot(*i, &set.tapes);
                let tape = &mut set.tapes[slot];
                if let ItemInk::Image { key, serial, scale, image } = &tape.ink
                    && *serial == cached.serial && *scale == self.scale && tape.cell == cell
                    && image.bounds.w == bounds.w && image.bounds.h == bounds.h && cx.images.get_mut().touch_ready(*key, image.id)
                {
                    scene.image(scene::Image { bounds, clip: self.clip, ..*image });
                    self.tiles.push(ReadyTile { key: *key, ..ready });
                } else if let Some(key) = cx.tile_miss(t, rect, bounds, self.scale, self.clip, scene, tape) {
                    self.tiles.push(ReadyTile { key, ..ready });
                }
            }
            if self.tiles.len() != visible.len() { self.tiles.clear(); }
            self.append_suffix(scene, &mut nodes, displaced);
        }
        cx.windows[window].input.publish_nodes(nodes);
        cx.windows[window].item_trees.insert(self.id, set);
        cx.visible_scratch = visible;
        self.valid.then_some(displaced)
    }
}

#[cfg(target_os = "macos")]
struct ReadyTile { key: u64, i: u32, y: f32, top: f32, height: f32 }

#[cfg(target_os = "macos")]
struct TileSlot { i: u32, id: u64, serial: u32, solid: Option<(f32, scene::ClipCurve, u32)> }

#[cfg(target_os = "macos")]
enum TileKind { Image(ImageSrc), Solid }

#[cfg(target_os = "macos")]
impl Cx {
    fn unstyled_onscreen_hover(&self, window: usize) -> bool {
        self.windows[window].input.unstyled_onscreen_hover(|n| self.tree_of(window, n))
    }

    /// A screen frame only: snapshots, accessibility and paint-only calls
    /// always run a complete walk. A miss falls back before any item paints.
    pub(crate) fn paint_spliced(&mut self, window: usize, scene: &mut Scene, upper: &mut Scene) -> Option<bool> {
        let w = &mut self.windows[window];
        let mut saved = w.splice.take()?;
        let bounds = Rect::new(0., 0., w.size.width as f32, w.size.height as f32);
        w.input.materialize_hover();
        let input = &w.input;
        let eligible = !self.a11y_paint && input.focus.is_none()
            && input.dragging.is_none() && !input.drag_entered && input.drag_over.is_empty()
            && w.slides.is_empty() && w.active_field.is_none() && w.hot_morph.is_none() && !w.moved
            && self.running.is_none() && !self.shooting && w.item_trees.len() == 1 && self.unstyled_onscreen_hover(window);
        let result = if eligible && saved.current(self, window, bounds) {
            self.paint_pass += 1;
            self.paint_skipped = false;
            self.paint_effects = false;
            self.images.get_mut().take_waiting();
            crate::text::take_waiting();
            upper.clear();
            saved.replay(self, window, scene)
        } else { None };
        let w = &mut self.windows[window];
        if result.is_some() {
            w.item_trees.get_mut(&saved.id).unwrap().painted = self.paint_pass;
            w.native_wrote = false;
            w.input.set_passive(saved.passive);
            w.culled = saved.culled || saved.cards;
            w.waiting = self.images.get_mut().take_waiting() | crate::text::take_waiting();
        }
        w.splice = Some(saved);
        result
    }
}

#[cfg(target_os = "macos")]
fn tile_source(t: &Tree) -> Option<TileKind> {
    if t.nodes.len() != 1 || t.root != 0 || t.serial == 0 { return None; }
    tile_kind(t, &t.nodes[0])
}

#[cfg(target_os = "macos")]
fn tile_kind(t: &Tree, n: &crate::node::NodeData) -> Option<TileKind> {
    let extra = n.extra(t);
    if extra.key != 0 || extra.first_handler != NONE || extra.hover != NONE || extra.active != NONE || extra.ax != NONE
        || n.hit() != Hit::Target || n.above() || n.titlebar_drag() { return None; }
    let flags = n.paint_flags().0 & !StyleFlags::RADIUS;
    let s = &n.style;
    match n.kind(t) {
        Kind::Image(src @ (ImageSrc::Path(_) | ImageSrc::Bytes(_) | ImageSrc::Pixels(_)))
            if flags == StyleFlags::CAPTURE && s.fit != Fit::Contain => Some(TileKind::Image(src)),
        Kind::Box if flags == StyleFlags::CAPTURE | StyleFlags::SOLID && s.radius == [s.radius[0]; 4]
            && scene::pack_color(fade(s.bg, s.opacity)).is_some() => Some(TileKind::Solid),
        _ => None,
    }
}

thread_local! {
    /// One old keep path, innermost first, reused across paints.
    static KEEP_PATH: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
}

impl Cx {
    /// The new-tree index and child ordinal of a stale frame node `n`, found by structure: the
    /// tree root at a view boundary, else the child of the already resolved parent whose id is
    /// `n.id` (its key, or `child_id(parent_id, ordinal)`). A twin that moves the repeat is
    /// handled at paint time.
    fn resolve_stale(&self, input: &crate::input::InputState, n: &FrameNode, p: u32, parent_idx: Option<u32>) -> Option<(u32, Option<u64>)> {
        let (TreeRef::View(v), _) = input.nodes.painted_tree(n.tree()) else { return None };
        let t = self.slots.get(v as usize).and_then(|s| s.tree.as_deref())?;
        let above = (p != NONE).then(|| input.nodes.node_at(p));
        let (idx, ordinal) = if let Some(a) = above
            && a.tree() == n.tree()
        {
            let parent = parent_idx?;
            let mut hit = None;
            for (at, c) in t.children(parent).enumerate() {
                let key = t.nodes[c as usize].extra(t).key;
                if n_id(key, a.id, at as u64) == n.id {
                    hit = Some((c, at as u64));
                    break;
                }
            }
            let (idx, at) = hit?;
            (idx, Some(at))
        } else {
            (t.root, None)
        };
        t.nodes.get(idx as usize)?;
        Some((idx, ordinal))
    }

    /// Whether `n`, painted from an older build at its resolved new-tree index `idx`, has the same
    /// id, parent and child view in the current one.
    #[allow(clippy::too_many_arguments)]
    fn same_place(&self, window: usize, input: &crate::input::InputState, n: &FrameNode, idx: u32, p: u32, parent_idx: Option<u32>, ordinal: Option<u64>, below: Option<TreeRef>) -> bool {
        let (TreeRef::View(v), _) = input.nodes.painted_tree(n.tree()) else { return false };
        let Some(t) = self.slots.get(v as usize).and_then(|s| s.tree.as_deref()) else { return false };
        let Some(d) = t.nodes.get(idx as usize) else { return false };
        match below {
            Some(TreeRef::Item { .. }) => return false,
            Some(TreeRef::View(c)) if c != v && !matches!(d.kind(t), Kind::View { entity, .. } if entity == c) => return false,
            _ => {}
        }
        let key = d.extra(t).key;
        let above = (p != NONE).then(|| input.nodes.node_at(p));
        n.id == match above {
            Some(a) if a.tree() == n.tree() => {
                let Some(parent_idx) = parent_idx else { return false; };
                if d.parent != parent_idx { return false; }
                if key != 0 { key } else {
                    let Some(at) = ordinal else { return false; };
                    child_id(a.id, at)
                }
            }
            _ if idx != t.root => return false,
            Some(a) => n_id(key, child_id(a.id, v as u64), 0),
            None if v != self.windows[window].root => return false,
            None => n_id(key, v as u64, 0),
        }
    }

    /// Rebuilds `window`'s FrameNode list and `scene` from the current trees and layout.
    /// Item trees of lists that weren't painted this frame are dropped.
    pub(crate) fn paint_window(&mut self, window: usize, scene: &mut Scene, upper: &mut Scene) {
        self.windows[window].input.materialize_hover();
        #[cfg(not(target_arch = "wasm32"))]
        self.windows[window].bar_wake.paint_starts();
        let mut keep = std::mem::take(&mut self.keep_scratch);
        keep.clear();
        let input = &self.windows[window].input;
        let mut cull = !self.a11y_paint
            && input.dragging.is_none()
            && !input.drag_entered
            && input.drag_over.is_empty()
            && self.windows[window].slides.is_empty();
        #[cfg(not(target_arch = "wasm32"))]
        let mut retain = input.pressed.is_none();
        let mut path = KEEP_PATH.with(|p| std::mem::take(&mut *p.borrow_mut()));
        for &id in input.focus.iter().chain(input.hovered.first()).chain(input.pressed.iter()) {
            if !cull {
                break;
            }
            let mut i = input.find(id).unwrap_or(NONE);
            if i == NONE {
                cull = false;
                break;
            }
            path.clear();
            while i != NONE {
                path.push(i);
                i = input.nodes.parent_at(i);
            }
            let mut parent_idx = None;
            let mut ok = true;
            let (mut stale, mut repeated) = (false, false);
            for j in (0..path.len()).rev() {
                let fi = path[j];
                let n = input.nodes.node_at(fi);
                let p = input.nodes.parent_at(fi);
                if let Some(t) = self.tree_of(window, &n) {
                    let key = t.nodes[n.idx() as usize].extra(t).key;
                    repeated |= key != 0 && n.id != key;
                    parent_idx = Some(n.idx());
                    continue;
                }
                stale = true;
                let below = (j > 0).then(|| input.nodes.painted_tree(input.nodes.node_at(path[j - 1]).tree()).0);
                let Some((idx, ordinal)) = self.resolve_stale(input, &n, p, parent_idx) else {
                    ok = false;
                    break;
                };
                if !self.same_place(window, input, &n, idx, p, parent_idx, ordinal, below) {
                    ok = false;
                    break;
                }
                parent_idx = Some(idx);
            }
            if !ok || (stale && repeated) {
                cull = false;
                break;
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                retain &= !stale;
            }
            for &fi in &path {
                keep.push(input.nodes.node_at(fi).id);
            }
        }
        KEEP_PATH.with(|p| *p.borrow_mut() = path);
        #[cfg(target_os = "macos")]
        let unstyled_hover = cull && retain && input.focus.is_none() && self.windows[window].item_trees.len() == 1
            && self.unstyled_onscreen_hover(window);
        let mut nodes = self.windows[window].input.take_nodes();
        let mut tips = std::mem::take(&mut self.tips_scratch);
        tips.clear();
        let mut lenses = std::mem::take(&mut self.windows[window].input.lenses);
        lenses.clear();
        let mut inside = std::mem::take(&mut self.windows[window].input.inside);
        inside.clear();
        #[cfg(not(target_arch = "wasm32"))]
        let (mut natives, mut texts, mut chrome) = {
            let mut natives = std::mem::take(&mut self.natives_scratch);
            natives.clear();
            let mut texts = std::mem::take(&mut self.native_texts);
            texts.clear();
            let mut chrome = std::mem::take(&mut self.chrome_scratch);
            chrome.clear();
            (natives, texts, chrome)
        };
        self.paint_skipped = false;
        #[cfg(target_os = "macos")]
        { self.paint_effects = false; }
        scene.clear();
        upper.clear();
        self.images.get_mut().take_waiting();
        crate::text::take_waiting();
        #[cfg(target_os = "macos")]
        let mut splice = self.windows[window].splice.take();
        let w = &self.windows[window];
        let bounds = Rect::new(0.0, 0.0, w.size.width as f32, w.size.height as f32);
        let root = w.root;
        let clip = Clip { rect: bounds, rounded: None, fades: [None; 2] };
        let clip_id = scene.clip(clip);
        let ctx = Ctx { parent: NONE, parent_id: root as u64, clip: &clip, clip_id, clip_slot: nodes.push_clip(bounds),
            opacity: 1.0, scroll_x: 0.0, scroll_y: 0.0, passthrough: false, upper: false, lens: 0 };
        self.paint_pass += 1;
        let mut out = Out {
            #[cfg(target_os = "macos")]
            splice: None,
            #[cfg(target_os = "macos")]
            unstyled_hover,
            nodes: &mut nodes,
            scene,
            upper,
            tips: &mut tips,
            lenses: &mut lenses,
            inside: &mut inside,
            #[cfg(not(target_arch = "wasm32"))]
            natives: &mut natives,
            #[cfg(not(target_arch = "wasm32"))]
            texts: &mut texts,
            #[cfg(not(target_arch = "wasm32"))]
            chrome: &mut chrome,
            cull,
            #[cfg(not(target_arch = "wasm32"))]
            retain,
            keep: &keep,
            culled: false,
            passive: true,
            #[cfg(not(target_arch = "wasm32"))]
            recording: None,
            #[cfg(not(target_arch = "wasm32"))]
            recording_unhovered_view: false,
            #[cfg(not(target_arch = "wasm32"))]
            live_label: None,
            #[cfg(not(target_arch = "wasm32"))]
            symbols: Symbols::default(),
            #[cfg(not(target_arch = "wasm32"))]
            hot_bloom: w.input.hovered.iter().chain(&w.input.pressed).chain(&keep).fold(0, |mask, &id| mask | id_bit(id)),
            #[cfg(not(target_arch = "wasm32"))]
            hover_root: NONE,
            #[cfg(not(target_arch = "wasm32"))]
            first_bottom: f32::NEG_INFINITY,
            #[cfg(not(target_arch = "wasm32"))]
            wrapped: false,
            #[cfg(not(target_arch = "wasm32"))]
            tie_top: f32::NEG_INFINITY,
            #[cfg(not(target_arch = "wasm32"))]
            warm_budget: 2048,
            #[cfg(debug_assertions)]
            painted: 0,
        };
        #[cfg(target_os = "macos")]
        if splice.is_some() || !self.windows[window].item_trees.is_empty() {
            if ScrollerSplice::candidate(self, window, &out) {
                let saved = splice.get_or_insert_with(Default::default);
                if saved.begin(self, window, bounds) { out.splice = Some(saved); }
            } else if let Some(saved) = &mut splice {
                saved.valid = false;
            }
        }
        self.paint_view(window, root, ctx, &mut out);
        #[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
        crate::probe::note_paint(out.painted, out.cull);
        #[cfg(target_os = "macos")]
        if let Some(saved) = out.splice.take() { saved.capture(self, &out); }
        let passive = out.passive;
        self.windows[window].culled = out.culled;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(m) = self.windows[window].hot_morph.as_deref()
            && let Some(e) = &m.exit
        {
            let (ww, wh) = (e.win.w.max(1.0), e.win.h.max(1.0));
            let opacity = (1.0 - m.progress).clamp(0.0, 1.0);
            for &(r, crop_clip) in &e.crops {
                let clip_id = scene.clip(Clip { rect: crop_clip.intersect(&bounds), rounded: None, fades: [None; 2] });
                let uv = Rect::new(r.x / ww, r.y / wh, r.w / ww, r.h / wh);
                scene.image(scene::Image { id: e.image, bounds: r, radii: [0.0; 4], curve: Curve::default(), uv, opacity, grayscale: false, tint: Color::TRANSPARENT, crop: true, p3: false, clip: clip_id });
            }
        }
        if !self.paint_skipped {
            let pass = self.paint_pass;
            self.windows[window].slides.retain(|s| s.2 == pass || s.2 == u64::MAX);
            for s in &mut self.windows[window].slides {
                if s.2 == u64::MAX {
                    s.2 = 0;
                }
            }
        }
        self.keep_scratch = keep;
        let pass = self.paint_pass;
        self.windows[window].item_trees.retain(|_, set| set.painted == pass);
        for b in self.windows[window].big_kids.iter_mut().filter(|b| b.pass != pass) {
            b.serial = 0;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut overlays = std::mem::take(&mut self.overlay_scratch);
            overlays.clear();
            for piece in &chrome {
                let over = if piece.over == u32::MAX { natives.len() } else { piece.over as usize };
                for p in natives.iter().take(over) {
                    let rect = piece.rect.intersect(&p.clip);
                    if !rect.is_empty() {
                        overlays.push(Overlay { node: p.id, rect });
                    }
                }
            }
            if cfg!(target_os = "macos") && natives.is_empty() && self.windows[window].native.is_empty() {
                self.windows[window].native_wrote = false;
            } else {
                self.place_natives(window, &natives, &texts, &overlays);
            }
            self.overlay_scratch = overlays;
            self.native_texts = texts;
            self.chrome_scratch = chrome;
            self.natives_scratch = natives;
        }
        let w = &mut self.windows[window];
        if w.tips != tips {
            w.platform.set_tool_tips(&tips);
            std::mem::swap(&mut w.tips, &mut tips);
        }
        self.tips_scratch = tips;
        let waiting = self.images.get_mut().take_waiting() | crate::text::take_waiting();
        let w = &mut self.windows[window];
        #[cfg(target_os = "macos")]
        if self.paint_pass == pass && w.splice.is_none() { w.splice = splice; }
        w.input.publish_nodes(nodes);
        (w.input.lenses, w.input.inside) = (lenses, inside);
        w.input.set_passive(passive);
        w.waiting = waiting;
    }

    /// Puts the native views where their nodes were painted, removes ones that are gone, and runs
    /// what asked to run as its view is placed.
    #[cfg(not(target_arch = "wasm32"))]
    fn place_natives(&mut self, window: usize, natives: &[Placement], texts: &str, overlays: &[Overlay]) {
        let w = &self.windows[window];
        let host = w.native.clone();
        #[cfg(target_os = "macos")]
        w.platform.before_hosting(natives);
        let mut wrote = host.sync(w.platform.view.id(), w.scale as f32, natives, texts, overlays, !self.paint_skipped);
        let prev = self.current_window.replace(window);
        let mut i = 0;
        while let Some((view, f)) = host.hook(i) {
            let before = crate::platform::native::frame_of(view);
            f(view, self);
            wrote |= crate::platform::native::frame_of(view) != before;
            i += 1;
        }
        self.windows[window].native_wrote = wrote;
        self.current_window = prev;
    }

    fn paint_view(&mut self, window: usize, view: u32, ctx: Ctx, out: &mut Out) {
        if self.slots[view as usize].value.is_none() {
            self.paint_skipped = true;
            return;
        }
        let Some(tree) = self.slots[view as usize].tree.take() else { return };
        if tree.root != NONE && tree.rects.len() == tree.nodes.len() {
            let r = out.nodes.track(TreeRef::View(view), tree.serial);
            #[cfg(all(feature = "preheat", target_os = "macos"))]
            { out.nodes.has_preloads |= tree.has_preloads; }
            #[cfg(not(target_arch = "wasm32"))]
            let retained = view != self.windows[window].root && view < 8192 && !tree.embeds
                && (4..=2048).contains(&tree.nodes.len()) && !self.slots[view as usize].dirty
                && self.paint_embedded(window, r, &tree, ctx, out);
            #[cfg(target_arch = "wasm32")]
            let retained = false;
            if !retained {
                self.paint_node(window, r, &tree, tree.root, 0, ctx, out);
            }
        }
        self.slots[view as usize].tree = Some(tree);
    }

    /// Return true for a replay or a recording attempt: even a failed proof
    /// leaves the ordinary, fully painted frame in place.
    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    fn paint_embedded(&mut self, window: usize, r: CompactTreeRef, tree: &Tree, ctx: Ctx, out: &mut Out) -> bool {
        let view = r.inline_view().unwrap();
        let w = &self.windows[window];
        let scale = w.scale as f32;
        let scroll = ctx.scroll_y * scale;
        if !out.retains() || out.recording.is_some() || ctx.upper || ctx.lens != 0 || tree.any_effects() || ctx.opacity != 1.0 || ctx.passthrough
            || self.a11y_paint || w.hot_morph.is_some() || !w.slides.is_empty() || !cfg!(target_os = "macos")
            || tree.has_transitions || self.anims.has_morphs_for(view) || tree.laid == 0 || tree.serial == 0
            || !matches!(scale, 1.0 | 2.0) || scroll.abs() >= 4194304.0 || scroll.fract() != 0.0
        {
            return false;
        }
        if tree.nodes[tree.root as usize].style.overflow != Overflow::Visible { return false; }
        let Some(b) = tree.bounds.get(tree.root as usize) else { return false };
        let bounds = b.offset(-ctx.scroll_x, -ctx.scroll_y);
        let c = ctx.clip.rect;
        let slot = view as usize;
        let inside = bounds.y >= c.y && bounds.y + bounds.h <= c.y + c.h;
        let whole = (scroll != 0.0 || !inside) && bounds.h >= WHOLE && tree.nodes.len() <= 256
            && w.view_tapes.get(slot).is_none_or(|t| t.impure != tree.serial);
        if !(bounds.x >= c.x && bounds.x + bounds.w <= c.x + c.w && (inside || whole)
            && (scroll == 0.0 || bounds.y * scale >= if whole { -8192.0 } else { 1.0 }) && (bounds.y + bounds.h) * scale <= 8192.0)
        {
            if let Some(tape) = w.view_tapes.get(slot) { tape.invalidate_slabs(); }
            return false;
        }
        if let Some(tape) = w.view_tapes.get(slot)
            && let Some(row) = tape.matches(tree, ctx, scale, bounds)
            && (inside || row.whole())
            && (row.chunk.symbols.is_empty() || row.live(self.images.get_mut()))
        {
            let replayed = tape.replay(row, tree, ctx, &w.input, out, inside);
            if scroll == 0.0 && !whole && tape.seen_serial != tree.serial {
                self.windows[window].view_tapes[slot].seen_serial = tree.serial;
            }
            return replayed;
        }
        if whole {
            return self.record_whole_view(window, r, tree, ctx, out, inside, bounds);
        }
        if scroll == 0.0 {
            let tapes = &mut self.windows[window].view_tapes;
            ViewTape::ensure_slot(tapes, slot, self.slots.len());
            if !tapes[slot].should_record_stationary(tree) { return false; }
        }
        let start = out.nodes.len();
        let first = out.scene.primitives.len();
        let passive = std::mem::replace(&mut out.passive, true);
        out.recording = Some(true);
        out.symbols.len = 0;
        out.recording_unhovered_view = true;
        out.live_label = None;
        out.hover_root = NONE;
        self.capture_node(Capture::Paint(window), r, tree, tree.root, 0, &ctx, out);
        out.recording_unhovered_view = false;
        let pure = out.recording.take() == Some(true);
        let view_passive = out.passive;
        out.passive &= passive;
        let tapes = &mut self.windows[window].view_tapes;
        if !pure || !out.single_clip(ctx.clip_id, first, start) {
            if scroll == 0.0 { tapes[slot].attempted = true; }
            return true;
        }
        if scroll != 0.0 { ViewTape::ensure_slot(tapes, slot, self.slots.len()); }
        let Some(tape) = ViewTape::writable(tapes, slot, scroll != 0.0) else {
            if scroll == 0.0 { tapes[slot].attempted = true; }
            return true;
        };
        let row = tape.row.as_mut().unwrap();
        row.view = r;
        row.passive = view_passive;
        tape.record(tree, ctx, scale, out, start, first, false).append(ctx, out);
        true
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn record_whole_view(&mut self, window: usize, r: CompactTreeRef, tree: &Tree, ctx: Ctx, out: &mut Out, inside: bool, bounds: Rect) -> bool {
        let slot = r.inline_view().unwrap() as usize;
        let scale = self.windows[window].scale as f32;
        let c = ctx.clip.rect;
        let start = out.nodes.len();
        let first = out.scene.primitives.len();
        let passive = std::mem::replace(&mut out.passive, true);
        let (wide, mark) = out.record(ctx, true);
        out.recording_unhovered_view = true;
        out.hover_root = NONE;
        self.capture_node(Capture::Whole(window), r, tree, tree.root, 0, &wide, out);
        out.recording_unhovered_view = false;
        let pure = out.end_recording(&mark, ctx.clip_id, first, start);
        let view_passive = std::mem::replace(&mut out.passive, passive);
        let w = &mut self.windows[window];
        let (tapes, input) = (&mut w.view_tapes, &w.input);
        ViewTape::ensure_slot(tapes, slot, self.slots.len());
        if !pure {
            out.discard(&mark);
            tapes[slot].impure = tree.serial;
            return false;
        }
        let Some(tape) = ViewTape::writable(tapes, slot, ctx.scroll_y != 0.0) else {
            out.discard(&mark);
            return false;
        };
        let row = tape.row.as_mut().unwrap();
        row.view = r;
        row.passive = view_passive;
        tape.record(tree, ctx, scale, out, start, first, true);
        if ctx.scroll_y != 0.0 {
            let need = ((c.h / bounds.h).ceil() as usize).saturating_add(1).min(8);
            let len = tapes[slot].row.as_ref().unwrap().chunk.ink.len();
            let have = tapes.iter().filter(|t| t.row.as_ref().is_some_and(|r| r.chunk.ink.capacity() >= len)).count();
            let mut at = 0;
            for _ in have..need {
                let Some(i) = (at..tapes.len()).find(|&i| i != slot && tapes[i].row.is_none()) else { break };
                let mut spare = Row::default();
                spare.reserve_like(tapes[slot].row.as_ref().unwrap());
                tapes[i].row = Some(spare);
                at = i + 1;
            }
        }
        let row = tapes[slot].row.as_ref().unwrap();
        if inside {
            row.append(ctx, out);
            return true;
        }
        tapes[slot].replay(row, tree, ctx, input, out, false)
    }

    /// Flat boxes and labels need neither overlay resolution nor clip or
    /// scroll state. All capture sites have excluded slides and upper ink;
    /// any allowed overlay was proved inactive before using its base style.
    /// On the first failed proof, paint that node and the remaining siblings
    /// normally. The already emitted prefix is also valid as ordinary ink.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    fn capture_node(&mut self, mode: Capture, r: CompactTreeRef, tree: &Tree, mut idx: u32, mut index: u64, ctx: &Ctx, out: &mut Out) {
        let mut ctx = *ctx;
        while let Some(child) = self.capture_one(mode, r, tree, idx, index, &ctx, out) {
            let n = &tree.nodes[idx as usize];
            if n.first_child == n.last_child && out.recording == Some(true) {
                (ctx, idx, index) = (child, n.first_child, 0);
                continue;
            }
            for (i, c) in tree.children(idx).enumerate() {
                if out.recording == Some(true) {
                    self.capture_node(mode, r, tree, c, i as u64, &child, out);
                } else if let Capture::Paint(window) = mode {
                    self.paint_node(window, r, tree, c, i as u64, child, out);
                } else {
                    break;
                }
            }
            return;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn capture_one<'a>(&mut self, mode: Capture, r: CompactTreeRef, tree: &Tree, idx: u32, index: u64, ctx: &Ctx<'a>, out: &mut Out) -> Option<Ctx<'a>> {
        let n = &tree.nodes[idx as usize];
        let extra = n.extra(tree);
        let kind = n.kind(tree);
        let id = n_id(extra.key, ctx.parent_id, index);
        let rect = tree.rects[idx as usize].offset(-ctx.scroll_x, -ctx.scroll_y);
        let whole = matches!(mode, Capture::Whole(_));
        #[cfg(target_os = "macos")]
        let whole = whole || matches!(mode, Capture::Card(_));
        let scale = match mode {
            Capture::Paint(w) | Capture::Whole(w) => self.windows[w].scale as f32,
            #[cfg(target_os = "macos")]
            Capture::Splice(scale) | Capture::Card(scale) => {
                if !matches!(kind, Kind::Box | Kind::Text(_))
                    || (whole && n.style.overflow != Overflow::Visible)
                {
                    out.recording = Some(false);
                    return None;
                }
                scale
            }
        };
        let base = &**n;
        let style = &base.style;
        let flags = base.paint_flags();
        let cold = (extra.hover == NONE && extra.active == NONE) || if out.recording_unhovered_view {
            out.hot_bloom == 0 || matches!(mode, Capture::Paint(w) | Capture::Whole(w) if !out.hot(id, &self.windows[w].input))
        } else {
            idx == out.hover_root
        };
        let plain = (matches!(kind, Kind::Box | Kind::Text(_)) || (matches!(kind, Kind::Image(ImageSrc::Symbol(_)))
                && (whole || matches!(out.nodes.painted_tree(r).0, TreeRef::Item { .. }))))
            && !rect.intersect(&ctx.clip.rect).is_empty()
            && (flags.0 & (StyleFlags::CAPTURE | StyleFlags::BOX | StyleFlags::BORDER) == StyleFlags::CAPTURE
                || vacuous_clip(tree, idx, scale))
            && extra.first_handler == NONE && cold && !n.titlebar_drag() && !n.above()
            && (extra.ax == NONE || tree.ax[extra.ax as usize].tooltip.len == 0)
            && match out.nodes.painted_tree(r).0 {
                TreeRef::View(view) => style.transition == crate::style::Spring::NONE && !self.anims.has_morphs_for(view),
                TreeRef::Item { .. } => true,
            }
            && ((out.recording_unhovered_view && ctx.scroll_y == 0.0)
                || (r.inline_view().is_none() && rect.y >= 0.0 && (rect.y + rect.h) * scale <= 8192.0
                    && (!style.bg.paints() || (((rect.y + rect.h) * scale).fract() - 0.5).abs() > 0.001))
                || ((tree.rects[idx as usize].y * scale * 1024.0).fract() == 0.0
                    && (!style.bg.paints() || (rect.h * scale * 1024.0).fract() == 0.0)));
        if !plain {
            out.recording = Some(false);
            if let Capture::Paint(window) = mode { self.paint_node(window, r, tree, idx, index, *ctx, out); }
            return None;
        }
        if whole {
            let tie = |v: f32| (v * scale).abs().fract() == 0.5;
            if (matches!(kind, Kind::Text(_)) && tie(rect.y))
                || (flags.0 & StyleFlags::RADIUS != 0 && (tie(rect.y) || tie(rect.y + rect.h)))
            {
                out.tie_top = out.tie_top.max(if rect.y < 0.0 { f32::INFINITY } else { rect.h });
            }
        }
        if out.first_bottom > 0.0 {
            let top = rect.y * scale;
            let height = rect.h * scale;
            out.first_bottom = if top.fract() == 0.0 && height.fract() == 0.0 {
                out.first_bottom.min(top + height)
            } else {
                f32::NEG_INFINITY
            };
        }

        let interactive = extra.hover != NONE || extra.active != NONE;
        let hit = node_hit(n.hit(), false, interactive, ctx.passthrough);
        out.passive &= extra.hover == NONE;
        let me = out.push_node(*ctx, r, hit, idx, id, rect);
        let opacity = ctx.opacity * style.opacity;
        if flags.0 & StyleFlags::SOLID != 0 {
            let radii = if flags.0 & StyleFlags::RADIUS != 0 { fit_radii(style.radius, snapped(rect, scale)) } else { [0.0; 4] };
            self.paint_fill(style, flags, tree, rect, radii, opacity, false, ctx.clip_id, out.scene);
        }
        if let Kind::Text(label) = kind {
            let text = tree.str(label);
            if text.is_empty() && !whole && n.first_child == NONE && !out.recording_unhovered_view { return None; }
            out.capture_label(whole, ctx, tree, idx, text, rect, opacity, scale);
        } else if let Kind::Image(src) = kind {
            let symbol = self.paint_image(tree, src, style, rect, None, [0.0; 4], opacity, scale, ctx.clip_id, out.scene);
            out.recording = Some(symbol.is_some_and(|s| out.symbols.add(s)));
        }
        if whole && out.recording == Some(true) {
            let owner = [rect.y, rect.h];
            SCRATCH.with_borrow_mut(|s| s.owners.resize(out.scene.primitives.len() - s.first, owner));
        }
        (n.first_child != NONE).then(|| ctx.child(me, id, opacity, n.hit()))
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_node(&mut self, window: usize, r: CompactTreeRef, tree: &Tree, idx: u32, index: u64, mut ctx: Ctx, out: &mut Out) {
        #[cfg(debug_assertions)]
        {
            out.painted += 1;
        }
        let n = &tree.nodes[idx as usize];
        let extra = n.extra(tree);
        let kind = n.kind(tree);
        let own_id = n_id(extra.key, ctx.parent_id, index);
        if !self.windows[window].slides.is_empty()
            && let pass = self.paint_pass
            && let Some(s) = self.windows[window].slides.iter_mut().find(|s| s.0 == own_id || (extra.key != 0 && s.0 == extra.key))
        {
            s.2 = pass;
            ctx.scroll_x -= s.1.x;
            ctx.scroll_y -= s.1.y;
        }
        let mut rect = tree.rects[idx as usize].offset(-ctx.scroll_x, -ctx.scroll_y);
        let mut clipped = rect.intersect(&ctx.clip.rect);
        let mut visible = !clipped.is_empty();
        if !visible && !runs_hidden(&kind) {
            let outside = || tree.bounds.get(idx as usize).is_some_and(|b| b.offset(-ctx.scroll_x, -ctx.scroll_y).intersect(&ctx.clip.rect).is_empty());
            if n.first_child == NONE {
                if !tree.any_effects() || outside() {
                    return;
                }
            } else if out.cull
                && outside()
                && !out.keep.contains(&own_id)
            {
                out.culled = true;
                return;
            }
        }
        let base = &**n;
        let repeat = if extra.key != 0 && crate::scrolling::scroll_axes(base.style.overflow).is_some() { self.scroller_repeat(window, extra.key) } else { 0 };
        let id = repeat_id(own_id, repeat);
        let keep_subtree = repeat > 0 && out.cull && out.keep.contains(&own_id);
        if keep_subtree {
            out.cull = false;
        }
        let resolved;
        let (style, flags) = if extra.hover == NONE && extra.active == NONE {
            (&base.style, base.paint_flags())
        } else {
            let input = &self.windows[window].input;
            resolved = Self::resolved_style(input, id, idx, n, tree);
            match &resolved {
                Cow::Borrowed(s) => (*s, base.paint_flags()),
                Cow::Owned(s) => (s, StyleFlags::of(s)),
            }
        };
        if style.flags & Style::HIDDEN != 0 {
            if keep_subtree {
                out.cull = true;
            }
            return;
        }
        if cfg!(debug_assertions) && extra.key == 0 && matches!(kind, Kind::Input { .. }) {
            warn_once(id, &format!(
                "warning: {} has no key, so its caret and selection reset every render\n  = help: add `.key(\"search\")` (any name unique in the window)",
                crate::node::describe(tree, idx)
            ));
        }
        if n.above() && !ctx.upper && ctx.lens == 0 {
            ctx.upper = true;
            ctx.clip_id = out.upper.clip(*ctx.clip);
        }
        let scale = self.windows[window].scale as f32;
        let me = out.nodes.len() as u32;
        let picture;
        let mut ctx: Ctx = ctx;
        let effect = if flags.0 & StyleFlags::EFFECT != 0 {
            let (i, clip) = begin_effect(style, rect, &mut ctx, out);
            picture = clip;
            ctx.clip = &picture;
            Some(i)
        } else {
            None
        };
        if flags.0 & StyleFlags::MOVES != 0 && style.offset != [0.0; 2] {
            let [dx, dy] = style.offset.map(|v| crate::gpu::round_px(v * scale) / scale);
            ctx.scroll_x -= dx;
            ctx.scroll_y -= dy;
            rect = rect.offset(dx, dy);
            clipped = rect.intersect(&ctx.clip.rect);
            visible = !clipped.is_empty();
        }
        let (mut shown, mut zoom) = (rect, Zoom::ONE);
        if ctx.lens != 0 {
            let l = out.lenses[ctx.lens as usize - 1];
            zoom = l.zoom;
            shown = zoom.rect(rect);
            clipped = shown.intersect(&zoom.rect(ctx.clip.rect).intersect(&l.clip));
            visible = !rect.intersect(&ctx.clip.rect).is_empty();
            out.inside.push(Inside { node: me, lens: ctx.lens - 1, rect, clip: ctx.clip.rect });
        }
        let interactive = extra.first_handler != NONE || extra.hover != NONE || extra.active != NONE || n.titlebar_drag() || style.cursor != crate::style::Cursor::Arrow;
        let hit = node_hit(n.hit(), matches!(kind, Kind::View { .. }), interactive, ctx.passthrough);
        out.passive &= extra.first_handler == NONE && extra.hover == NONE && base.style.cursor == crate::style::Cursor::Arrow;
        out.push_node(ctx, r, hit, idx, id, shown);

        let opacity = if effect.is_some() { 1.0 } else { ctx.opacity * style.opacity };
        #[cfg(not(target_arch = "wasm32"))]
        if let Kind::Native(control) = kind {
            let (clip, opacity) = match ctx.lens {
                0 => (ctx.clip.rect, opacity),
                l => (ctx.clip.rect.intersect(&out.lenses[l as usize - 1].clip), opacity * out.lenses[l as usize - 1].opacity),
            };
            out.natives.push(Placement { id, control: control.intern(tree, out.texts), rect, clip, opacity, below: n.below() });
        } else if cfg!(not(target_os = "macos"))
            && hit != Hit::Pass
            && (interactive || style.bg.paints() || style.gradient != 0)
            && (ctx.upper || !out.natives.is_empty())
        {
            let over = if ctx.upper { u32::MAX } else { out.natives.len() as u32 };
            out.chrome.push(Piece { rect: clipped, over });
        }
        let rounded = (flags.0 & StyleFlags::RADIUS != 0).then(|| snapped(rect, scale));
        let radii = rounded.map_or([0.0; 4], |r| fit_radii(style.radius, r));
        let merged = flags.0 & StyleFlags::BORDER != 0 && merges_border(style, &kind, tree, idx);
        if visible {
            if extra.ax != NONE && tree.ax[extra.ax as usize].tooltip.len > 0 && !clipped.is_empty() {
                out.tips.push(clipped);
            }
            self.paint_fill(style, flags, tree, rect, radii, opacity, merged, ctx.clip_id, out.scene(ctx.upper));
            match kind {
                Kind::Image(src) => {
                    let _symbol = self.paint_image(tree, src, style, rect, rounded, radii, opacity, scale, ctx.clip_id, out.scene(ctx.upper));
                    #[cfg(target_os = "macos")]
                    if let Some(rec) = &mut out.splice && matches!(src, ImageSrc::Symbol(_)) {
                        if let Some(symbol) = _symbol { rec.symbols.push(symbol); } else { rec.valid = false; }
                    }
                    #[cfg(target_os = "macos")]
                    if out.recording == Some(true) && out.recording_unhovered_view {
                        out.recording = Some(_symbol.is_some_and(|s| out.symbols.add(s)));
                    }
                }
                Kind::Text(s) => {
                    let node = Some(crate::text::TextNode { serial: tree.serial, idx, memo: n.text_memo(tree) });
                    let content = content_box(rect, style);
                    let color = fade(style.color, opacity);
                    paint_text(node, tree.str(s), style, content, color, scale, ctx.clip_id, out.scene(ctx.upper));
                }
                Kind::Input { value, placeholder, multiline, line_style, edit } => {
                    let content = content_box(rect, style);
                    let clip = out.scene(ctx.upper).clip(ctx.clip.within(content, [0.0; 4], Curve::default()));
                    let caret_clip = out.scene(ctx.upper).clip(ctx.clip.within(rect, radii, style.curve));
                    let (v, p) = (tree.str(value), tree.str(placeholder));
                    self.paint_field(window, id, v, p, multiline, line_style, edit, style, content, zoom, opacity, scale, clip, caret_clip, out.scene(ctx.upper));
                    #[cfg(target_os = "macos")]
                    if let Some(rec) = &mut out.splice {
                        let model = self.windows[window].fields[&id].model.borrow();
                        rec.valid &= model.marked().is_none() && !rec.fields.iter().any(|f| f.0 == id);
                        rec.fields.push((id, model.version()));
                    }
                }
                Kind::Canvas(i) => self.run_canvas(tree, i, ctx.clip.within(rect, radii, style.curve), opacity, scale, content_box(rect, style), out.scene(ctx.upper)),
                _ => {}
            }
        } else if let Kind::Canvas(i) = kind {
            let scale = self.windows[window].scale as f32;
            self.run_canvas(tree, i, ctx.clip.within(rect, radii, style.curve), opacity, scale, content_box(rect, style), out.scene(ctx.upper));
        }

        if n.first_child != NONE || style.overflow != Overflow::Visible || !matches!(kind, Kind::Box | Kind::Text(_) | Kind::Image(_)) {
            let mut child = ctx.child(me, id, opacity, n.hit());
            let mut indicators = None;
            let narrowed;
            #[cfg(not(target_arch = "wasm32"))]
            let skip_clip = out.recording == Some(true) && style.overflow == Overflow::Clip && vacuous_clip(tree, idx, scale);
            #[cfg(target_arch = "wasm32")]
            let skip_clip = false;
            if style.overflow != Overflow::Visible && !skip_clip {
                narrowed = ctx.clip.within(rect, radii, style.curve).faded(rect, style.fade, style.fade_strength);
                child.clip = &narrowed;
                child.clip_id = out.scene(ctx.upper).clip(narrowed);
                if narrowed.rect != ctx.clip.rect {
                    let shows = match ctx.lens {
                        0 => narrowed.rect,
                        l => zoom.rect(narrowed.rect).intersect(&out.lenses[l as usize - 1].clip),
                    };
                    child.clip_slot = out.nodes.push_clip(shows);
                    #[cfg(target_os = "macos")]
                    if let Some(rec) = &mut out.splice && rec.valid && rec.id != 0 {
                        rec.valid = rec.prefix.push_clip(shows) == child.clip_slot;
                    }
                }
            }
            if let Some(axes) = crate::scrolling::scroll_axes(style.overflow) {
                let view = crate::scrolling::viewport(rect, style.border);
                let content = tree.scroll_size.get(idx as usize).copied().unwrap_or_default();
                let scale = self.windows[window].scale as f32;
                let listens = tree.has_handler(idx, crate::node::HandlerKind::Scroll);
                let p = self.scroll_offset_for_paint(window, own_id, extra.key != 0, repeat, listens, axes, view, content, scale);
                #[cfg(target_os = "macos")]
                if let Some(rec) = &mut out.splice {
                    rec.valid &= repeat == 0 && extra.key != 0 && !rec.scrolls.iter().any(|s| s.0 == own_id);
                    rec.scrolls.push((own_id, p, listens));
                }
                child.scroll_x += p.x;
                child.scroll_y += p.y;
                indicators = (style.flags & Style::INDICATORS != 0).then_some((view, content, p, axes));
            }
            match kind {
                Kind::View { entity, generation, .. } => {
                    if self.slots[entity as usize].generation == generation {
                        child.parent_id = child_id(id, entity as u64);
                        self.paint_view(window, entity, child, out);
                    }
                }
                Kind::Items { item, .. } if item != NONE => {
                    let view = out.nodes.painted_tree(r).0.view();
                    #[cfg(target_os = "macos")]
                    if let Some(rec) = &mut out.splice {
                        let start = Cut::at(out.scene, out.nodes);
                        rec.valid &= rec.id == 0 && child.opacity == 1.0 && !child.passthrough && !child.upper
                            && crate::scrolling::scroll_axes(style.overflow).is_some();
                        rec.id = id;
                        rec.view = view;
                        rec.item = item;
                        rec.idx = idx;
                        rec.outer = Point { x: ctx.scroll_x, y: ctx.scroll_y };
                        rec.parent = child.parent;
                        rec.clip = child.clip_id;
                        rec.slot = child.clip_slot;
                        rec.start = start;
                    }
                    self.paint_items(window, view, tree, idx, id, item, child, out);
                    #[cfg(target_os = "macos")]
                    if let Some(rec) = &mut out.splice {
                        rec.end = Cut::at(out.scene, out.nodes);
                    }
                }
                _ if n.first_child != NONE && n.first_child == n.last_child => self.paint_node(window, r, tree, n.first_child, 0, child, out),
                #[cfg(target_os = "macos")]
                Kind::Box if n.first_child != NONE && style.overflow == Overflow::Clip && rect == child.clip.rect
                    && self.paint_clipped_labels(window, r, tree, idx, index as usize, child, out) => {}
                _ if n.first_child != NONE => self.paint_children(window, r, tree, idx, child, out),
                _ => {}
            }
            if visible && let Some((view, content, offset, axes)) = indicators {
                self.paint_indicators(window, own_id, rect, style.border, view, content, offset, axes, opacity, zoom, child.clip.rect, child.clip_id, out.scene(ctx.upper));
            }
        }
        if visible && flags.0 & StyleFlags::BORDER != 0 && !merged {
            out.scene(ctx.upper).quad(scene::Quad {
                bounds: rect,
                radii,
                curve: style.curve,
                bg: Color::TRANSPARENT,
                border: style.border,
                border_color: fade(style.border_color, opacity),
                gradient: 0,
                clip: ctx.clip_id,
            });
        }
        if let Some(i) = effect {
            out.scene(ctx.upper).end(i);
        }
        if keep_subtree {
            out.cull = true;
        }
    }

    /// The root of a clipped line stays live (including its hover style and
    /// both clip tables). Inside it the labels can move as one span. Translate
    /// their flat ink here: moving the clip would invalidate a GPU slab on
    /// every frame, while ordinary glyph runs can still batch across the pane.
    #[cfg(target_os = "macos")]
    #[allow(clippy::too_many_arguments)]
    fn paint_clipped_labels(&mut self, window: usize, view: CompactTreeRef, tree: &Tree, idx: u32, i: usize, ctx: Ctx, out: &mut Out) -> bool {
        let Some(id) = view.inline_view() else { return false };
        let w = &self.windows[window];
        let scale = w.scale as f32;
        let rect = ctx.clip.rect;
        let scroll = ctx.scroll_y * scale;
        if w.frames <= 1 || !out.retains() || out.recording.is_some() || ctx.upper || ctx.lens != 0 || ctx.passthrough || ctx.opacity != 1.0
            || tree.laid == 0 || tree.serial == 0 || tree.has_transitions || w.hot_morph.is_some() || self.anims.has_morphs_for(id)
            || !matches!(scale, 1.0 | 2.0) || scroll.fract() != 0.0 || scroll.abs() >= 4194304.0
            || rect.y < 0.0 || (rect.y + rect.h) * scale > 8192.0 || tree.nodes[idx as usize].style.overflow != Overflow::Clip
        { return false; }
        let Some(b) = w.big_kids.iter().position(|t| t.pass == self.paint_pass && t.sorted_y && t.serial == tree.serial
            && t.laid == tree.laid && t.view == id && t.kids.get(i).is_some_and(|k| k.idx == idx)) else { return false };
        let table = &w.big_kids[b];
        let slot = table.kids[i].row;
        if let Some(row) = table.rows.get(slot as usize)
            && row.serial == tree.serial && row.index == i && row.scale == scale && row.view == view
            && row.parent_id == ctx.parent_id && row.font_epoch == FONT_EPOCH.get() && row.scroll.x == ctx.scroll_x
        {
            row.append_labels(ctx, out);
            return true;
        }
        if slot == IMPURE || !tree.children(idx).enumerate().all(|(j, child)| {
            let n = &tree.nodes[child as usize];
            let r = tree.rects[child as usize].offset(-ctx.scroll_x, -ctx.scroll_y);
            j < 16 && n.first_child == NONE && matches!(n.kind(tree), Kind::Text(_))
                && n.paint_flags().0 == StyleFlags::CAPTURE && r.h * scale >= 1.0 && r.y >= rect.y && r.y + r.h <= rect.y + rect.h
        }) { return false; }
        let (start, first) = (out.nodes.len(), out.scene.primitives.len());
        out.hover_root = NONE;
        let (_, mark) = out.record(ctx, false);
        for (j, c) in tree.children(idx).enumerate() {
            if out.recording == Some(true) {
                self.capture_node(Capture::Paint(window), view, tree, c, j as u64, &ctx, out);
            } else {
                self.paint_node(window, view, tree, c, j as u64, ctx, out);
            }
        }
        let bottom = self.windows[window].size.height as f32;
        let table = &mut self.windows[window].big_kids[b];
        if !out.end_recording(&mark, ctx.clip_id, first, start) {
            table.kids[i].row = IMPURE;
            return true;
        }
        let free = table.rows.iter().position(|r| Rc::strong_count(&r.chunk) == 1 && Rc::strong_count(&r.nodes) == 1
            && (r.serial != tree.serial || r.index <= i || r.index >= table.kids.len()
                || tree.rects[table.kids[r.index].idx as usize].y - ctx.scroll_y >= bottom));
        let slot = match free {
            Some(s) => s,
            None if table.rows.len() < 128 => {
                table.rows.push(Row::default());
                table.rows.len() - 1
            }
            None => return true,
        };
        let row = &mut table.rows[slot];
        row.view = view;
        row.index = i;
        row.hover_ids = 0;
        row.fixed = false;
        let ink = &mut Rc::get_mut(&mut row.chunk).unwrap().ink;
        reserve_room(ink, out.scene.primitives.len() - first);
        row.capture(ctx, scale, tree, out, start, first, false);
        table.kids[i].row = slot as u8;
        out.nodes.append_row(ctx.parent, view, ctx.clip_slot, 0.0, &row.nodes);
        out.scene.primitives.extend_from_slice(&row.chunk.ink);
        true
    }

    /// A stationary, independently scrolling pane can replay its visible children
    /// even if another pane moves. Keep the root, scroller and indicators live.
    #[cfg(target_os = "macos")]
    fn paint_stationary_children(&mut self, window: usize, r: CompactTreeRef, view: u32, tree: &Tree, ctx: Ctx, out: &mut Out) -> bool {
        let w = &self.windows[window];
        let scale = w.scale as f32;
        let slot = view as usize;
        if ctx.scroll_y != 0.0 || ctx.scroll_x != 0.0 || ctx.upper || ctx.lens != 0 || tree.any_effects() || ctx.opacity != 1.0 || ctx.passthrough
            || !out.retains() || out.hot_bloom != 0 || view == w.root || tree.embeds || tree.has_transitions
            || tree.laid == 0 || tree.serial == 0 || !(4..=2048).contains(&tree.nodes.len())
            || w.hot_morph.is_some() || self.anims.has_morphs_for(view) || self.slots[slot].dirty
        { return false; }
        let root = tree.rects[tree.root as usize];
        if root != ctx.clip.rect { return false; }
        if let Some(t) = w.view_tapes.get(slot) {
            if t.impure == tree.serial { return false; }
            if t.stationary && t.root_rect == root && t.laid == tree.laid
                && let Some(row) = &t.row && row.serial == tree.serial && row.parent_id == ctx.parent_id
                && row.scale == scale && row.font_epoch == FONT_EPOCH.get() && row.live(self.images.get_mut())
            {
                out.culled |= t.culled;
                row.append(ctx, out);
                return true;
            }
        }
        let tapes = &mut self.windows[window].view_tapes;
        if tapes.len() <= slot { tapes.resize_with(slot + 1, ViewTape::default); }
        if !tree.nodes.iter().enumerate().all(|(i, n)| {
            if i == tree.root as usize { return true; }
            let extra = n.extra(tree);
            (n.paint_flags().0 & StyleFlags::CAPTURE != 0 || vacuous_clip(tree, i as u32, scale)) && !n.above()
                && (extra.ax == NONE || tree.ax[extra.ax as usize].tooltip.len == 0)
                && match n.kind(tree) {
                    Kind::Box | Kind::Image(ImageSrc::Symbol(_)) => true,
                    Kind::Text(_) => n.style.font.is_permanent(),
                    _ => false,
                }
        }) {
            tapes[slot].impure = tree.serial;
            return false;
        }
        let (start, first) = (out.nodes.len(), out.scene.primitives.len());
        let passive = std::mem::replace(&mut out.passive, true);
        let culled = std::mem::take(&mut out.culled);
        out.symbols.len = 0;
        out.recording = Some(true);
        out.recording_unhovered_view = true;
        for (i, c) in tree.children(tree.root).enumerate() {
            self.paint_node(window, r, tree, c, i as u64, ctx, out);
        }
        out.recording_unhovered_view = false;
        let (pane_passive, pane_culled) = (out.passive, out.culled);
        out.passive &= passive;
        out.culled |= culled;
        let tapes = &mut self.windows[window].view_tapes;
        if out.recording.take() != Some(true) || !out.single_clip_ink(&out.scene.primitives[first..], ctx.clip_id, start) {
            tapes[slot].impure = tree.serial;
            return true;
        }
        let Some(t) = ViewTape::writable(tapes, slot, false) else { return true };
        t.live = None;
        t.laid = tree.laid;
        t.root_rect = root;
        t.stationary = true;
        t.culled = pane_culled;
        let row = t.row.as_mut().unwrap();
        row.view = r;
        row.passive = pane_passive;
        row.capture(ctx, scale, tree, out, start, first, false);
        row.append(ctx, out);
        true
    }

    /// Paints `idx`'s children. While culling, a container with many steps over the ones whose
    /// bounds miss the clip from its `BigKids`, as `paint_node` would have returned on each.
    #[inline(never)]
    fn paint_children(&mut self, window: usize, r: CompactTreeRef, tree: &Tree, idx: u32, ctx: Ctx, out: &mut Out) {
        #[cfg(not(target_arch = "wasm32"))]
        if !out.cull || out.recording.is_some() {
            for (i, c) in tree.children(idx).enumerate() {
                self.paint_node(window, r, tree, c, i as u64, ctx, out);
            }
            return;
        }
        let pass = self.paint_pass;
        let n = &tree.nodes[idx as usize];
        let view = r.inline_view().unwrap_or(NONE);
        #[cfg(target_os = "macos")]
        if idx == tree.root && view < 8192 && n.style.overflow != Overflow::Visible
            && self.paint_stationary_children(window, r, view, tree, ctx, out)
        { return; }
        let found = if out.cull && n.first_child != n.last_child {
            self.windows[window].big_kids.iter().position(|b| b.matches(tree, view, idx))
        } else {
            None
        };
        let b = if let Some(b) = found.filter(|&b| self.windows[window].big_kids[b].ready) {
            b
        } else {
            #[cfg(not(target_arch = "wasm32"))]
            if !out.retains() {
                for (i, c) in tree.children(idx).enumerate() {
                    self.paint_node(window, r, tree, c, i as u64, ctx, out);
                }
                return;
            }
            let all = &self.windows[window].big_kids;
            let scroll = out.cull && view != NONE && crate::scrolling::scroll_axes(n.style.overflow).is_some();
            let spans = scroll && cfg!(target_os = "macos") && {
                let extra = tree.nodes[n.first_child as usize].extra(tree);
                (extra.hover != NONE || extra.active != NONE)
                    && tree.children(n.first_child).nth(2).is_some_and(|i| matches!(tree.nodes[i as usize].kind(tree), Kind::Text(_)))
            };
            let prime = scroll && (tree.has_transitions || spans || (cfg!(target_os = "macos") && tree.children(n.first_child).nth(BIG - 1).is_some()));
            let reuse = if prime { found.or_else(|| all.iter().position(|b| b.view == view && b.idx == idx && b.pass != pass)) } else { found };
            let limit = if spans { 2048 } else { 512 };
            let mut count = if prime && found.is_none() { tree.children(idx).take(limit + 1).count() } else { 0 };
            let eager = (BIG..=limit).contains(&count);
            if !eager {
                for (i, c) in tree.children(idx).enumerate() {
                    self.paint_node(window, r, tree, c, i as u64, ctx, out);
                    count = i + 1;
                }
                if !out.cull || count < BIG { return; }
            }
            let all = &mut self.windows[window].big_kids;
            let slot = match reuse.or_else(|| all.iter().position(|b| b.serial == 0)) {
                Some(b) => b,
                None => {
                    all.push(BigKids::default());
                    all.len() - 1
                }
            };
            let b = &mut all[slot];
            (b.serial, b.view, b.idx, b.laid, b.pass) = (tree.serial, view, idx, tree.laid, pass);
            b.kids.clear();
            b.id_slots.clear();
            b.ready = eager || found.is_some();
            if !b.ready { return; }
            b.kids.reserve(count);
            b.kids.extend(tree.children(idx).map(|c| {
                let n = &tree.nodes[c as usize];
                Kid { idx: c, leaf: n.first_child == NONE, runs_hidden: runs_hidden(&n.kind(tree)), bounds_are_rect: false,
                    #[cfg(not(target_arch = "wasm32"))]
                    row: u8::MAX,
                }
            }));
            b.check_layout(tree);
            #[cfg(not(target_arch = "wasm32"))]
            if eager && b.sorted_y {
                for (slot, row) in b.rows.iter().enumerate() {
                    if row.serial != tree.serial && let Some(k) = b.kids.get_mut(row.index) {
                        k.row = slot as u8;
                    }
                }
            }
            if !eager { return; }
            #[cfg(not(target_arch = "wasm32"))]
            if b.sorted_y {
                let visible = b.candidates(&ctx).0.len();
                out.scene.primitives.reserve(visible + 3 * Row::SHORT_INK);
                if !spans {
                    let scale = self.windows[window].scale as f32;
                    self.windows[window].big_kids[slot].warm_labels(tree, scale, &mut out.warm_budget);
                }
            }
            slot
        };
        let table = &mut self.windows[window].big_kids[b];
        table.pass = pass;
        #[cfg(not(target_arch = "wasm32"))]
        let fresh = table.serial != tree.serial || table.laid != tree.laid;
        if table.serial != tree.serial {
            table.id_slots.clear();
            table.serial = tree.serial;
        }
        if table.laid != tree.laid {
            table.check_layout(tree);
        }
        let (mut candidates, mut ordered) = table.candidates(&ctx);
        let mut extra = [usize::MAX; 2];
        if ordered {
            if let Some(keep) = table.kept(tree, ctx.parent_id, out.keep, &candidates) {
                extra = keep;
                out.culled |= table.skipped_nonleaf(&candidates, extra);
            } else {
                ordered = false;
                candidates = 0..table.kids.len();
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        let retain = {
            let w = &self.windows[window];
            let scale = w.scale as f32;
            let scroll = ctx.scroll_y * scale;
            out.retains() && ordered && view != NONE && !ctx.upper && ctx.lens == 0 && ctx.opacity == 1.0 && !ctx.passthrough
                && w.hot_morph.is_none() && w.slides.is_empty() && (cfg!(target_os = "macos") || out.natives.is_empty())
                && !self.anims.has_morphs_for(view)
                && matches!(scale, 1.0 | 2.0) && scroll.abs() < 4194304.0 && scroll.fract() == 0.0
        };
        #[cfg(target_os = "macos")]
        let table = &mut self.windows[window].big_kids[b];
        #[cfg(target_os = "macos")]
        if retain && let Some(row) = table.rows.first() && row.hover_ids != 0 && row.nodes.len() > 3
            && !row.whole() && (row.scroll.y - ctx.scroll_y).abs() > ctx.clip.rect.h * 2.0
        {
            for row in &mut table.rows {
                if !candidates.contains(&row.index) { row.retire_line(); }
            }
        }
        let (start, end) = (candidates.start, candidates.end);
        let before = extra.into_iter().filter(|&i| i < start);
        let after = extra.into_iter().filter(|&i| i >= end && i != usize::MAX);
        for i in before.chain(candidates).chain(after) {
            let k = self.windows[window].big_kids[b].kids[i];
            let off = !(ordered && k.bounds_are_rect) && (ordered || !k.runs_hidden)
                && tree.bounds.get(k.idx as usize).is_some_and(|bd| bd.offset(-ctx.scroll_x, -ctx.scroll_y).intersect(&ctx.clip.rect).is_empty())
                && (k.leaf || out.keep.is_empty() || !out.keep.contains(&n_id(tree.nodes[k.idx as usize].extra(tree).key, ctx.parent_id, i as u64)));
            if off {
                if cfg!(debug_assertions) {
                    let n = &tree.nodes[k.idx as usize];
                    assert!((n.first_child == NONE) == k.leaf && !runs_hidden(&n.kind(tree)), "paint: a BigKids table outlived its tree");
                }
                out.culled |= !k.leaf;
                continue;
            }
            #[cfg(not(target_arch = "wasm32"))]
            if retain && !k.leaf && self.paint_row(window, r, tree, b, i, k, ctx, out, fresh) {
                continue;
            }
            self.paint_node(window, r, tree, k.idx, i as u64, ctx, out);
        }
    }

    /// A row entering at the bottom can record as soon as every node is
    /// visible. A row leaving at the top can replay while they all still are.
    /// A tall row records all of its ink once, including what the clip hides.
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    fn paint_row(&mut self, window: usize, view: CompactTreeRef, tree: &Tree, b: usize, i: usize, k: Kid, ctx: Ctx, out: &mut Out, fresh: bool) -> bool {
        let scale = self.windows[window].scale as f32;
        let bounds = tree.bounds[k.idx as usize].offset(-ctx.scroll_x, -ctx.scroll_y);
        let c = ctx.clip.rect;
        if bounds.x < c.x || bounds.x + bounds.w > c.x + c.w || (bounds.y + bounds.h) * scale > 8192.0
        {
            return false;
        }
        let interior_top = bounds.y >= c.y && bounds.y >= 0.0;
        #[cfg(target_os = "macos")]
        if tree.nodes[k.idx as usize].style.overflow == Overflow::Clip { return false; }
        let rows = &self.windows[window].big_kids[b].rows;
        if let Some(row) = rows.get(k.row as usize)
            && (!row.fixed || row.scroll.y == ctx.scroll_y)
            && row.serial == tree.serial && row.index == i && row.scale == scale && row.view == view && row.parent_id == ctx.parent_id
            && row.font_epoch == FONT_EPOCH.get() && row.scroll.x == ctx.scroll_x
            && (row.chunk.symbols.is_empty() || row.live(self.images.get_mut()))
        {
            if row.whole() {
                if bounds.y * scale < -8192.0 || !row.can_shift(bounds, ctx) { return false; }
                if bounds.y < c.y || bounds.y + bounds.h > c.y + c.h {
                    return row.append_cut(ctx, tree, out, &self.windows[window].input);
                }
            } else {
                if bounds.y + bounds.h > c.y + c.h || !(interior_top || (!row.wrapped && bounds.y * scale >= -8192.0
                    && row.first_bottom + (row.scroll.y - ctx.scroll_y) * scale > c.y.max(0.0) * scale))
                { return false; }
            }
            if row.hover_ids & out.hot_bloom != 0 && row.hovered_or_pressed(&self.windows[window].input) {
                return false;
            }
            row.append(ctx, out);
            return true;
        }
        let root = &tree.nodes[k.idx as usize];
        let extra = root.extra(tree);
        let interactive = extra.hover != NONE || extra.active != NONE;
        let vertical = cfg!(target_os = "macos") && !interactive
            && matches!(tree.nodes[self.windows[window].big_kids[b].idx as usize].style.overflow, Overflow::ScrollY | Overflow::Scroll);
        let tall = vertical && bounds.h >= WHOLE;
        let labels = vertical && !tall && !fresh && matches!(tree.nodes[root.first_child as usize].kind(tree), Kind::Text(_));
        let whole = (tall || labels) && k.row != IMPURE && !fresh;
        if (tall && fresh) || !(interior_top || whole && bounds.y * scale >= -8192.0) {
            return false;
        }
        let fixed = cfg!(target_os = "macos") && interactive && ctx.scroll_y == 0.0 && !fresh && self.windows[window].frames > 1
            && bounds.y + bounds.h <= c.y + c.h && matches!(tree.nodes[root.first_child as usize].kind(tree), Kind::Box);
        if interactive && !fixed && !Row::cold_labels(tree, k.idx, ctx.parent_id, i as u64, &self.windows[window].input) {
            return false;
        }
        if !(labels || interactive || tree.children(k.idx).nth(15).is_some()
            || !vertical && tree.embeds && root.first_child == root.last_child
                && matches!(tree.nodes[root.first_child as usize].kind(tree), Kind::Text(s) if s.len >= 8))
        {
            return false;
        }
        let start = out.nodes.len();
        let first = out.scene.primitives.len();
        let passive = std::mem::replace(&mut out.passive, true);
        if interactive { out.scene.primitives.reserve(Row::SHORT_INK); }
        out.hover_root = if interactive { k.idx } else { NONE };
        out.first_bottom = f32::INFINITY;
        out.wrapped = false;
        let (wide, mark) = out.record(ctx, whole);
        out.recording_unhovered_view = fixed;
        let mode = if whole { Capture::Whole(window) } else { Capture::Paint(window) };
        self.capture_node(mode, view, tree, k.idx, i as u64, &wide, out);
        out.recording_unhovered_view = false;
        let pure = out.end_recording(&mark, ctx.clip_id, first, start) && (!out.wrapped || bounds.y + bounds.h <= c.y + c.h);
        let row_passive = std::mem::replace(&mut out.passive, passive);
        let first_bottom = std::mem::replace(&mut out.first_bottom, f32::NEG_INFINITY);
        let w = &mut self.windows[window];
        let (table, input) = (&mut w.big_kids[b], &w.input);
        let ink = out.scene.primitives.len() - first;
        if pure && interactive && !fixed && let Some(row) = table.rows.get_mut(k.row as usize)
            && !row.fixed && row.wrapped == out.wrapped
            && row.hover_ids != 0 && !row.whole() && row.serial != tree.serial && row.index == i && row.scale == scale
            && row.view == view && row.parent_id == ctx.parent_id && row.font_epoch == FONT_EPOCH.get()
            && row.scroll.x == ctx.scroll_x && row.chunk.ink.len() == ink && row.nodes.len() == out.nodes.len() - start
        {
            let dy = row.scroll.y - ctx.scroll_y;
            let draw = scene::RetainedDraw { chunk: row.chunk.clone(), clip: ctx.clip_id, dy };
            if row.chunk.images.is_empty() && out.scene.images.len() == mark.images
                && row.chunk.ink.iter().zip(&out.scene.primitives[first..]).all(|(&p, &q)| draw.place(p) == q)
                && row.nodes.iter().zip(out.nodes.recording(start)).all(|(a, (b, &parent))| {
                    a.place(view, ctx.clip_slot, dy) == *b && a.parent().map_or(ctx.parent, |p| start as u32 + p) == parent
                })
            {
                row.serial = tree.serial;
                row.passive = row_passive;
                out.scene.primitives.truncate(first);
                out.passive &= row_passive;
                out.scene.retain_draw(&row.chunk, ctx.clip_id, dy);
                return true;
            }
        }
        let unused = |r: &Row| Rc::strong_count(&r.chunk) == 1 && Rc::strong_count(&r.nodes) == 1;
        let free = || table.rows.iter().position(|r| unused(r) && r.chunk.ink.capacity() >= ink)
            .or_else(|| table.rows.iter().position(unused));
        let slot = match if pure { free() } else { None } {
            _ if !pure => None,
            Some(s) => Some(s),
            None if table.rows.len() < 128 => {
                table.rows.push(Row::default());
                Some(table.rows.len() - 1)
            }
            None => None,
        };
        let Some(slot) = slot else {
            if !whole {
                out.passive &= row_passive;
                return true;
            }
            out.discard(&mark);
            if !pure { table.kids[i].row = IMPURE; }
            return false;
        };
        let row = &mut table.rows[slot];
        row.passive = row_passive;
        row.fixed = fixed;
        row.first_bottom = first_bottom;
        row.wrapped = out.wrapped;
        row.index = i;
        row.view = view;
        row.capture(ctx, scale, tree, out, start, first, whole);
        row.hover_ids = if interactive || whole { row.id_bloom() } else { 0 };
        table.kids[i].row = slot as u8;
        if tall && whole && ctx.scroll_y != 0.0 {
            let need = ((c.h / bounds.h).ceil() as usize).saturating_add(1).min(8);
            let len = table.rows[slot].chunk.ink.len();
            let have = table.rows.iter().filter(|r| r.chunk.ink.capacity() >= len).count();
            for _ in have..need {
                if table.rows.len() >= 128 { break; }
                let mut spare = Row::default();
                spare.reserve_like(&table.rows[slot]);
                table.rows.push(spare);
            }
        }
        let row = &table.rows[slot];
        if !whole || (bounds.y >= c.y && bounds.y + bounds.h <= c.y + c.h) {
            row.append(ctx, out);
            return true;
        }
        row.whole() && row.append_cut(ctx, tree, out, input)
    }

    #[allow(clippy::too_many_arguments)]
    fn run_canvas(&mut self, tree: &Tree, i: u32, clip: Clip, opacity: f32, scale: f32, bounds: Rect, scene: &mut Scene) {
        #[cfg(target_os = "macos")]
        { self.paint_effects = true; }
        let clip = scene.clip(clip);
        let mut scratch = std::mem::take(&mut self.canvas_scratch);
        let images = crate::canvas::Images { cache: &self.images, gpu: &self.gpu };
        let mut c = crate::canvas::Canvas { scene, clip, opacity, scratch: &mut scratch, scale, images: Some(images) };
        tree.paint_canvas(i, &mut c, bounds);
        self.canvas_scratch = scratch;
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn paint_fill(&self, style: &Style, flags: StyleFlags, tree: &Tree, rect: Rect, radii: [f32; 4], opacity: f32, merged: bool, clip: ClipId, scene: &mut Scene) {
        if flags.0 & StyleFlags::SOLID != 0 && !merged && radii == [radii[0]; 4] {
            scene.solid(rect, radii[0], style.curve, fade(style.bg, opacity), clip);
        } else if flags.0 & (StyleFlags::BOX | StyleFlags::SOLID) != 0 {
            self.paint_box(style, tree, rect, radii, opacity, merged, clip, scene);
        }
    }

    /// Shadow, backdrop blur, then background. The border goes on after the node's contents, unless it is `merged` into the background's quad.
    #[allow(clippy::too_many_arguments)]
    fn paint_box(&self, s: &Style, tree: &Tree, rect: Rect, radii: [f32; 4], opacity: f32, merged: bool, clip: ClipId, scene: &mut Scene) {
        let sh = s.shadow;
        if sh.color.paints() && (sh.blur > 0.0 || sh.spread != 0.0 || sh.x != 0.0 || sh.y != 0.0) {
            scene.shadow(scene::Shadow {
                bounds: rect,
                radii,
                curve: s.curve,
                offset: Point { x: sh.x, y: sh.y },
                blur: sh.blur,
                spread: sh.spread,
                color: fade(sh.color, opacity),
                clip,
            });
        }
        if s.backdrop_blur > 0.0 {
            scene.backdrop_blur(scene::BackdropBlur { bounds: rect, radii, curve: s.curve, radius: s.backdrop_blur, clip });
        }
        if s.bg.paints() {
            let (border, border_color) = if merged { (s.border, fade(s.border_color, opacity)) } else { ([0.0; 4], Color::TRANSPARENT) };
            scene.quad(scene::Quad { bounds: rect, radii, curve: s.curve, bg: fade(s.bg, opacity), border, border_color, gradient: 0, clip });
        }
        if let Some(g) = (s.gradient as usize).checked_sub(1).and_then(|i| tree.gradients.get(i)) {
            let gradient = scene.fill(g.alpha(opacity), rect);
            scene.quad(scene::Quad { bounds: rect, radii, curve: s.curve, bg: Color::TRANSPARENT, border: [0.0; 4], border_color: Color::TRANSPARENT, gradient, clip });
        }
    }

    /// An image file scaled per `style.fit`, or an SF Symbol tinted with `style.color`.
    #[allow(clippy::too_many_arguments)]
    fn paint_image(
        &self,
        tree: &Tree,
        src: ImageSrc,
        style: &Style,
        rect: Rect,
        rounded: Option<Rect>,
        radii: [f32; 4],
        opacity: f32,
        scale: f32,
        clip: ClipId,
        scene: &mut Scene,
    ) -> Option<(u64, scene::ImageId)> {
        let opacity = opacity.max(0.0);
        let mut images = self.images.borrow_mut();
        let upload = &mut |w, h, px: image::Upload| {
            let mut gpu = self.gpu.borrow_mut();
            match px {
                image::Upload::Bytes(b) => gpu.upload_image(w, h, b),
                image::Upload::Texture(t) => gpu.add_image(t),
            }
        };
        match src {
            ImageSrc::Symbol(name) => {
                let adds = style.color.a < 0.0;
                let color = Color { a: style.color.a.abs(), ..style.color };
                let opacity = if adds { -opacity } else { opacity };
                let d = images.request_symbol(tree.str(name), style.font_size, style.weight, color, scale, upload)?;
                let m = d.metrics;
                let content = content_box(rect, style);
                let bounds = Rect::new(content.x - m.align.x, content.y - m.align.y, m.width, m.height);
                scene.image(scene::Image { id: d.id, bounds, radii: [0.0; 4], curve: Curve::default(), uv: Rect::new(0.0, 0.0, 1.0, 1.0), opacity, grayscale: false, tint: Color::TRANSPARENT, crop: false, p3: false, clip });
                #[cfg(not(target_arch = "wasm32"))]
                { Some((d.key, d.id)) }
                #[cfg(target_arch = "wasm32")]
                { None }
            }
            ImageSrc::Path(_) | ImageSrc::Bytes(_) | ImageSrc::Pixels(_) => {
                let source = image_source(tree, src);
                let pixels = match src {
                    ImageSrc::Pixels(i) => Some(&tree.pixels[i as usize]),
                    _ => None,
                };
                let p3 = pixels.is_some_and(|p| p.is_p3());
                let mut intrinsic = None;
                let vector = image::is_vector(&source);
                let px = |i| {
                    intrinsic = i;
                    if vector {
                        image::vector_target_px(rect.w, rect.h, scale, style.fit, i)
                    } else {
                        image::target_px(rect.w, rect.h, scale, style.fit, i)
                    }
                };
                let Lookup::Ready { id, width, height } = images.request(source, px, upload) else { return None };
                let drawn = rounded.unwrap_or_else(|| snapped(rect, scale));
                let (w, h) = intrinsic.unwrap_or((width, height));
                let (bounds, uv) = fit_image(drawn, w as f32, h as f32, style.fit);
                let (uv, crop) = pixels.map_or((uv, false), |p| p.in_texture(uv));
                scene.image(scene::Image { id, bounds, radii, curve: style.curve, uv, opacity, grayscale: style.flags & Style::GRAYSCALE != 0, tint: fade(style.tint, 1.0), crop, p3, clip });
                None
            }
        }
    }

    /// The node's style with hover and active overlays applied for its current state. Borrowed
    /// unless an overlay applies, so most nodes don't copy their style.
    pub(crate) fn resolved_style<'t>(input: &crate::input::InputState, id: u64, idx: u32, n: &'t crate::node::NodeData, tree: &Tree) -> Cow<'t, Style> {
        let mut s = Cow::Borrowed(&n.style);
        if n.extra(tree).hover != NONE && input.hovered.contains(&id) {
            let (before, after) = tree.overlay(idx, n.extra(tree).hover);
            s = Cow::Owned(s.overlay(before, after));
        }
        if n.extra(tree).active != NONE && input.pressed == Some(id) {
            let (before, after) = tree.overlay(idx, n.extra(tree).active);
            s = Cow::Owned(s.overlay(before, after));
        }
        s
    }

    /// Replay a passive, unkeyed image. Re-snap both edges, even at integer
    /// offsets: a half-pixel tie can round differently passing through zero.
    /// The cached UVs and radii are exact only for the same snapped size.
    #[cfg(target_os = "macos")]
    #[inline]
    fn paint_tile(&mut self, r: CompactTreeRef, t: &Tree, ctx: Ctx, out: &mut Out, tape: &mut ItemTape, scale: f32) -> bool {
        let rect = t.rects[0].offset(-ctx.scroll_x, -ctx.scroll_y);
        if let ItemInk::Image { key, serial, scale: at, image } = &tape.ink
            && *serial == t.serial && *at == scale && tape.laid == t.laid && tape.cell == t.rects[0]
        {
            if rect.intersect(&ctx.clip.rect).is_empty() { return true; }
            let bounds = snapped(rect, scale);
            if image.bounds.w == bounds.w && image.bounds.h == bounds.h && self.images.get_mut().touch_ready(*key, image.id) {
                out.push_node(ctx, r, Hit::Target, 0, child_id(ctx.parent_id, 0), rect);
                out.scene.image(scene::Image { bounds, clip: ctx.clip_id, ..*image });
                return true;
            }
        }
        if !matches!(tile_source(t), Some(TileKind::Image(_))) { return false; }
        if rect.intersect(&ctx.clip.rect).is_empty() { return true; }
        out.push_node(ctx, r, Hit::Target, 0, child_id(ctx.parent_id, 0), rect);
        self.tile_miss(t, rect, snapped(rect, scale), scale, ctx.clip_id, out.scene, tape);
        true
    }

    #[cfg(target_os = "macos")]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn tile_miss(&mut self, t: &Tree, rect: Rect, bounds: Rect, scale: f32, clip: ClipId, scene: &mut Scene, tape: &mut ItemTape) -> Option<u64> {
        let Some(TileKind::Image(src)) = tile_source(t) else { unreachable!() };
        let style = &t.nodes[0].style;
        let first = scene.images.len();
        self.paint_image(t, src, style, rect, Some(bounds), fit_radii(style.radius, bounds), style.opacity, scale, clip, scene);
        if tape.warm.is_some() || matches!(src, ImageSrc::Pixels(_)) { return None; }
        let &image = scene.images.get(first)?;
        let key = self.images.get_mut().ready_key(image_source(t, src), image.id)?;
        tape.cell = t.rects[0];
        tape.placed = 0;
        tape.laid = t.laid;
        tape.prefix_clip = None;
        tape.ink = ItemInk::Image { key, serial: t.serial, scale, image };
        Some(key)
    }

    /// Replay only the live ink. Request the image even if it missed at
    /// capture, and let the normal image path fit and crop the current result.
    #[cfg(target_os = "macos")]
    fn paint_image_prefix(&self, t: &Tree, ctx: Ctx, scale: f32, scene: &mut Scene) {
        let root = &t.nodes[t.root as usize];
        let image = &t.nodes[root.first_child as usize];
        let Kind::Image(src) = image.kind(t) else { unreachable!() };
        let rect = |i: u32| t.rects[i as usize].offset(-ctx.scroll_x, -ctx.scroll_y);
        let opacity = ctx.opacity * root.style.opacity;
        if !rect(t.root).intersect(&ctx.clip.rect).is_empty() {
            self.paint_fill(&root.style, root.paint_flags(), t, rect(t.root), [0.0; 4], opacity, false, ctx.clip_id, scene);
        }
        let rect = rect(root.first_child);
        if rect.intersect(&ctx.clip.rect).is_empty() { return; }
        let rounded = snapped(rect, scale);
        self.paint_image(t, src, &image.style, rect, Some(rounded), fit_radii(image.style.radius, rounded),
            opacity * image.style.opacity, scale, ctx.clip_id, scene);
    }

    /// Both a full walk and a splice use the same recorder and edge proof.
    /// A failed proof leaves no ink or nodes in the frame.
    #[cfg(target_os = "macos")]
    #[allow(clippy::too_many_arguments)]
    fn paint_card(&mut self, r: CompactTreeRef, t: &Tree, i: u32, cell: Rect, ctx: Ctx, scale: f32, out: &mut Out,
                  tapes: &mut [ItemTape], grow: bool, visible: &[(u32, Rect)]) -> bool {
        let Some(b) = t.bounds.get(t.root as usize) else { return false };
        let c = ctx.clip.rect;
        let bounds = b.offset(-ctx.scroll_x, -ctx.scroll_y);
        if t.laid == 0 || t.embeds || t.has_transitions || !(2..=256).contains(&t.nodes.len())
            || !(bounds.x >= c.x && bounds.x + bounds.w <= c.x + c.w && bounds.y * scale >= -8192.0
                && (bounds.y + bounds.h) * scale <= 8192.0)
        { return false; }
        let slot = ItemTape::slot(i, tapes);
        let tape = &tapes[slot];
        if !(tape.laid == t.laid && tape.current(t, cell) && tape.splice_row(i, t.serial).is_some_and(|row| {
            row.whole() && row.scale == scale && row.font_epoch == FONT_EPOCH.get() && row.scroll.x == ctx.scroll_x
                && row.parent_id == ctx.parent_id
        })) {
            if !out.retains() { return false; }
            let Some(tape) = ItemTape::acquire(tapes, slot, grow, false, visible) else { return false };
            if !tape.record_card(self, t, i, cell, r, ctx, scale, out) { return false; }
        }
        let tape = &tapes[slot];
        let ItemInk::Row(row) = &tape.ink else { unreachable!() };
        if !row.can_shift(bounds, ctx) { return false; }
        let dy = row.scroll.y - ctx.scroll_y;
        if bounds.y >= c.y && bounds.y + bounds.h <= c.y + c.h {
            out.nodes.append_row(ctx.parent, r, ctx.clip_slot, dy, &row.nodes);
        } else if !row.card_hits(r, ctx, t, out) { return false; }
        if tape.prefix_clip.is_some() { self.paint_image_prefix(t, ctx, scale, out.scene); }
        out.scene.retain_draw(&row.chunk, ctx.clip_id, dy);
        true
    }

    #[cfg(target_os = "macos")]
    #[allow(clippy::too_many_arguments)]
    fn paint_item(&mut self, window: usize, r: CompactTreeRef, t: &Tree, i: u32, cell: Rect, ctx: Ctx, out: &mut Out, tapes: &mut [ItemTape], grow: bool, batch: &mut ItemBatch) -> bool {
        let scale = self.windows[window].scale as f32;
        let slot = ItemTape::slot(i, tapes);
        let tape = &mut tapes[slot];
        if out.retains() {
            tape.remember(t, cell);
        } else if !tape.complete_row(t, ctx.scroll_y) {
            return false;
        }
        let Some(b) = t.bounds.get(t.root as usize) else { return false };
        let bounds = b.offset(-ctx.scroll_x, -ctx.scroll_y);
        let c = ctx.clip.rect;
        if !(bounds.x >= c.x && bounds.x + bounds.w <= c.x + c.w && (bounds.y + bounds.h) * scale <= 8192.0)
        { return false; }
        let interior = bounds.y >= c.y.max(0.0);
        let inside = interior && bounds.y + bounds.h <= c.y + c.h;
        if !out.retains() && !inside { return false; }
        let can_split = || inside && ctx.clip.rounded.is_none() && ctx.clip.fades == [None; 2] && !self.anims.has_targets();
        if t.laid != 0 && tape.last_top - ctx.scroll_y < c.y + c.h
            && tape.prefix_matches(t, cell, c, can_split)
            && let ItemInk::Row(row) = &mut tape.ink
            && (tape.laid == t.laid || tape.label.is_some() && row.serial == t.serial)
            && row.parent_id == ctx.parent_id && row.scale == scale && row.font_epoch == FONT_EPOCH.get() && row.scroll.x == ctx.scroll_x
        {
            if row.wrapped {
                if !interior || bounds.y + bounds.h > c.y + c.h { return false; }
            } else if !(interior || bounds.y * scale >= -8192.0
                && row.first_bottom + (row.scroll.y - ctx.scroll_y) * scale > c.y.max(0.0) * scale)
            { return false; }
            if let Some((x, width)) = tape.label && row.serial == t.serial {
                let rect = t.rects[0];
                let visible = rect.offset(-ctx.scroll_x, -ctx.scroll_y);
                if rect.x != x || rect.y != tape.last_top || rect.w < width || visible.intersect(&c).is_empty() {
                    return false;
                }
                let n = &t.nodes[0];
                out.push_node(ctx, r, n.hit(), 0, n_id(n.extra(t).key, ctx.parent_id, 0), visible);
                out.scene.retain_draw(&row.chunk, ctx.clip_id, row.scroll.y - ctx.scroll_y);
                return true;
            }
            if row.hover_ids & out.hot_bloom != 0 && row.hovered_or_pressed(&self.windows[window].input) { return false; }
            if let Some(chunk) = &tape.shared && row.serial == t.serial {
                let dy = row.scroll.y - ctx.scroll_y;
                out.scene.retain_draw(chunk, ctx.clip_id, dy);
                out.nodes.append_row(ctx.parent, r, ctx.clip_slot, dy, &row.nodes);
                return true;
            }
            if !row.chunk.symbols.is_empty() && (row.scroll.y != ctx.scroll_y || out.item_after_fill(ctx.clip_id) || !row.live(self.images.get_mut())) {
                return false;
            }
            if row.serial != t.serial && !t.layout_reused && tape.first_label != 0 {
                out.nodes.append_row(ctx.parent, r, ctx.clip_slot, row.scroll.y - ctx.scroll_y, &row.nodes);
                for image in &row.chunk.images { out.scene.image(scene::Image { clip: ctx.clip_id, ..*image }); }
                let opacity = t.nodes[t.root as usize].style.opacity;
                let mut idx = tape.first_label - 1;
                while idx != NONE {
                    let n = &t.nodes[idx as usize];
                    let Kind::Text(s) = n.kind(t) else { unreachable!() };
                    let style = &n.style;
                    let node = crate::text::TextNode { serial: t.serial, idx, memo: n.text_memo(t) };
                    let rect = t.rects[idx as usize].offset(-ctx.scroll_x, -ctx.scroll_y);
                    batch.paint(node, t.str(s), style, rect, fade(style.color, opacity * style.opacity), scale, ctx.clip_id, out.scene);
                    idx = n.next;
                }
                return true;
            }
            if row.serial == t.serial {
                if tape.prefix_clip.is_some() { self.paint_image_prefix(t, ctx, scale, out.scene); }
                row.view = r;
                row.append(ctx, out);
                return true;
            }
        }
        if !out.retains() { return false; }
        let label = t.nodes.len() == 1 && t.text_nodes == 1;
        if !interior || t.embeds || t.laid == 0 || (!label && !(2..=256).contains(&t.nodes.len())) { return false; }
        let extra = t.nodes[t.root as usize].extra(t);
        let interactive = extra.hover != NONE || extra.active != NONE;
        if label && interactive { return false; }
        if interactive && !Row::cold_labels(t, t.root, ctx.parent_id, 0, &self.windows[window].input) { return false; }
        let start = out.nodes.len();
        let mut first = out.scene.primitives.len();
        out.hover_root = if interactive { t.root } else { NONE };
        out.recording = Some(true);
        out.first_bottom = f32::INFINITY;
        out.wrapped = false;
        out.symbols.len = 0;
        let after_fill = out.item_after_fill(ctx.clip_id);
        let wide = t.nodes.len() >= BIG && !self.anims.has_targets();
        let cells = wide && ItemTape::cells(t, r, ctx, scale, out);
        let split = !cells && !t.kinds.is_empty() && can_split() && ItemTape::image_prefix(t);
        if !cells {
            if wide {
                out.nodes.discard_recording(start);
                out.scene.primitives.truncate(first);
                out.first_bottom = f32::INFINITY;
            }
            if split {
                if let Some(child) = self.capture_one(Capture::Paint(window), r, t, t.root, 0, &ctx, out) {
                    self.paint_node(window, r, t, t.nodes[t.root as usize].first_child, 0, child, out);
                    first = out.scene.primitives.len();
                    for (j, idx) in t.children(t.root).enumerate().skip(1) {
                        if out.recording == Some(true) {
                            self.capture_node(Capture::Paint(window), r, t, idx, j as u64, &child, out);
                        } else {
                            self.paint_node(window, r, t, idx, j as u64, child, out);
                        }
                    }
                }
            } else {
                self.capture_node(Capture::Paint(window), r, t, t.root, 0, &ctx, out);
            }
        }
        let first_bottom = std::mem::replace(&mut out.first_bottom, f32::NEG_INFINITY);
        if out.recording.take() != Some(true) || (out.wrapped && bounds.y + bounds.h > c.y + c.h) { return true; }
        if split && (out.nodes.len() - start != t.nodes.len() || out.symbols.len != 0) { return true; }
        if out.symbols.len != 0 {
            if !out.checked_ink(&out.scene.primitives[first..], ctx.clip_id, start, after_fill) { return true; }
        } else if !out.single_clip(ctx.clip_id, first, start) { return true; }
        let Some(tape) = ItemTape::writable(tapes, slot, grow) else { return true };
        tape.laid = t.laid;
        tape.cells = cells;
        tape.first_label = ItemTape::labels(t);
        tape.label = if out.wrapped { None } else { ItemTape::label(t, scale) };
        tape.last_top = t.rects.iter().fold(f32::NEG_INFINITY, |a, b| a.max(b.y));
        let ItemInk::Row(row) = &mut tape.ink else { unreachable!() };
        row.index = i as usize;
        row.first_bottom = first_bottom;
        row.wrapped = out.wrapped;
        row.view = r;
        row.passive = extra.hover == NONE;
        row.capture(ctx, scale, t, out, start, first, false);
        tape.cell = cell;
        tape.placed = t.laid;
        tape.prefix_clip = split.then_some(c);
        row.hover_ids = if interactive { row.id_bloom() } else { 0 };
        row.append(ctx, out);
        true
    }

    fn layout_item(&mut self, window: usize, view: u32, t: &mut Tree, rect: Rect) {
        #[cfg(target_os = "macos")]
        if crate::layout::layout_tile(t, rect) { return; }
        let images = &self.images;
        let w = &mut self.windows[window];
        let scale = w.scale as f32;
        let root = t.root;
        crate::layout::layout_subtree(&mut self.slots, view, t, root, rect, &mut w.layout, &mut |tr, n, w| {
            crate::app::measure_leaf(tr, n, w, scale, &mut images.borrow_mut())
        });
    }

    fn layout_selected(&mut self, window: usize, view: u32, items: &mut [(u32, Box<Tree>)], visible: &[(u32, Rect)],
                       positions: impl Iterator<Item = usize> + Clone) {
        let strings = positions.clone()
            .flat_map(|i| { let t = &items[i].1; t.nodes.iter().map(move |n| n.kind(t)) })
            .filter(|n| matches!(n, Kind::Text(_) | Kind::Input { .. }))
            .take(crate::text::MIN_BATCH)
            .count();
        crate::text::prepare_items(strings, &mut |add| {
            for i in positions.clone() { item_texts(&items[i].1, add); }
        });
        for i in positions { self.layout_item(window, view, &mut items[i].1, visible[i].1); }
    }

    /// Builds, lays out, and paints only the visible items of list/masonry `idx` (node id `id`).
    /// A re-render rebuilds surviving indices in place and discards any offscreen fringe.
    #[allow(clippy::too_many_arguments)]
    fn paint_items(&mut self, window: usize, view: u32, tree: &Tree, idx: u32, id: u64, item: u32, ctx: Ctx, out: &mut Out) {
        let mut visible = std::mem::take(&mut self.visible_scratch);
        let scroll = Point { x: ctx.scroll_x, y: ctx.scroll_y };
        self.windows[window].layout.visible_items(view, tree, idx, scroll, ctx.clip.rect, &mut visible);

        #[cfg(target_os = "macos")]
        let cards = ItemTape::single_column(tree, idx) && !self.anims.has_targets();
        let mut set = self.windows[window].item_trees.remove(&id).unwrap_or_default();
        let rebuilt = set.serial != tree.serial;
        #[cfg(target_os = "macos")]
        if !visible.is_empty() && !set.items.is_empty()
            && (visible[0].0 > set.items.last().unwrap().0 || set.items[0].0 > visible.last().unwrap().0)
        {
            for tape in &mut set.tapes {
                if let ItemInk::Row(row) = &mut tape.ink { row.retire_line(); }
            }
        }
        #[cfg(target_os = "macos")]
        if !set.tapes.is_empty() && (rebuilt || visible.first().map(|p| p.0) != set.items.first().map(|p| p.0)
            || visible.last().map(|p| p.0) != set.items.last().map(|p| p.0))
        {
            ItemTape::fringe(&mut set, tree.serial, &visible, &mut self.tree_pool);
        }
        set.serial = tree.serial;
        let stale = |_i: u32, t: &Tree, rect: &Rect| {
            if t.laid == 0 || t.rects.len() != t.nodes.len() { return true; }
            if t.rects.first() == Some(rect) { return false; }
            #[cfg(target_os = "macos")]
            if let Some(tape) = set.tapes.get(ItemTape::slot(_i, &set.tapes))
                && tape.current(t, *rect)
            { return false; }
            true
        };
        let mut needs_layout = false;
        let mut stale_mask = 0u64;
        let mut batch = ItemBatch::default();
        let same = set.items.len() == visible.len() && set.items.iter().zip(&visible).all(|((i, _), (j, _))| i == j);
        if same {
            for (pos, ((i, t), (_, rect))) in set.items.iter_mut().zip(&visible).enumerate() {
                if rebuilt {
                    self.build_item(window, view, tree, item, *i, t, &mut batch);
                    set.may_embed |= t.embeds;
                }
                if !stale(*i, t, rect) { continue; }
                needs_layout = true;
                if pos < u64::BITS as usize {
                    stale_mask |= 1 << pos;
                }
            }
        } else {
            std::mem::swap(&mut set.items, &mut set.prev);
            let spares = if set.items.capacity() == 0 && set.prev.capacity() == 0 { (visible.len() / 3).clamp(4, 16) } else { 0 };
            set.items.reserve(visible.len() + spares);
            if spares != 0 {
                set.prev.reserve(visible.len() + spares);
                visible.reserve(spares);
            }
            if !set.prev.is_sorted_by_key(|&(j, _)| j) {
                set.prev.sort_unstable_by_key(|&(j, _)| j);
            }
            let mut wanted = visible.iter().peekable();
            self.recycle(set.prev.extract_if(.., |(j, _)| {
                while wanted.next_if(|(i, _)| i < j).is_some() {}
                wanted.next_if(|(i, _)| i == j).is_none()
            }));
            let mut prev = set.prev.drain(..).peekable();
            for (pos, &(i, rect)) in visible.iter().enumerate() {
                let survivor = prev.next_if(|&(j, _)| j == i);
                let build = rebuilt || survivor.is_none();
                let mut t = survivor.map(|(_, t)| t).unwrap_or_else(|| self.tree_pool.pop().unwrap_or_default());
                #[cfg(target_os = "macos")]
                if spares != 0 && cards && visible.len() <= 256 && set.items.first().is_none_or(|(_, t)| t.nodes.len() > 1) {
                    warm_positions(&mut t);
                }
                if build { self.build_item(window, view, tree, item, i, &mut t, &mut batch); }
                if visible.len() <= u64::BITS as usize && stale(i, &t, &rect) {
                    stale_mask |= 1 << pos;
                }
                set.may_embed |= t.embeds;
                set.items.push((i, t));
            }
            debug_assert!(prev.next().is_none());
            if spares != 0 {
                self.tree_pool.reserve(visible.len() + spares);
            }
            if spares > self.tree_pool.len() {
                let nodes = set.items.iter().map(|(_, t)| t.nodes.len()).max().unwrap_or(0).max(8);
                self.tree_pool.resize_with(spares, || spare_item(nodes));
            }
            #[cfg(target_os = "macos")]
            if spares != 0 && cards && visible.len() <= 256 && set.items.iter().any(|(_, t)| t.nodes.len() > 1) {
                warm_cards(&mut set.items, &mut self.tree_pool);
            }
            #[cfg(target_os = "macos")]
            if spares != 0 && let Some((_, first)) = set.items.first()
                && let Some(TileKind::Image(ImageSrc::Path(path))) = tile_source(first)
                && let Kind::Items { count: total, .. } = tree.nodes[idx as usize].kind(tree)
            {
                let count = (visible.len() + 16).next_power_of_two();
                let slots = (count * 8).min(512).min(total as usize + 16);
                let bytes = (path.len as usize).min(256).next_power_of_two();
                self.images.get_mut().reserve_files(slots, bytes);
                self.gpu.get_mut().reserve_images(slots);
                self.windows[window].scroll_pending.reserve(1);
                self.tree_pool.reserve(count.saturating_sub(self.tree_pool.len()));
                for t in self.tree_pool.iter_mut().rev().take(spares) {
                    t.strings.reserve(bytes);
                    let _ = crate::node::build_into(t, || crate::image("").rounded(1).fill());
                    t.recycle();
                }
            }
        }
        if !same || needs_layout {
            if set.items.len() <= u64::BITS as usize {
                let mut bits = stale_mask;
                let positions = std::iter::from_fn(move || {
                    if bits == 0 { return None; }
                    let i = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    Some(i)
                });
                self.layout_selected(window, view, &mut set.items, &visible, positions);
            } else {
                crate::text::prepare_nodes(&mut |add| {
                    for ((i, t), (_, rect)) in set.items.iter().zip(&visible) {
                        if stale(*i, t, rect) {
                            item_texts(t, add);
                        }
                    }
                });
                for ((i, t), &(_, rect)) in set.items.iter_mut().zip(&visible) {
                    if stale(*i, t, &rect) {
                        self.layout_item(window, view, t, rect);
                    }
                }
            }
        }
        #[cfg(target_os = "macos")]
        if let Some(rec) = &mut out.splice {
            rec.valid = rec.valid && !set.tapes.is_empty() && set.serial == tree.serial && !set.may_embed
                && rec.prefix.copy_prefix(out.nodes, rec.start.nodes);
            if rec.valid && set.items.first().is_some_and(|(_, t)| (2..=256).contains(&t.nodes.len()))
                && (cards || matches!(tree.nodes[idx as usize].kind(tree), Kind::Items { layout: crate::node::Collection::List { .. }, .. }))
            {
                rec.rows = true;
                rec.cards = cards;
                rec.last = scroll;
            } else {
                rec.valid &= set.items.iter().zip(&visible).all(|((_, t), (_, cell))| {
                    t.rects.first() == Some(cell) && tile_source(t).is_some()
                });
            }
        }
        let items = std::mem::take(&mut set.items);
        #[cfg(target_os = "macos")]
        if !items.is_empty() && let Some(TileKind::Image(ImageSrc::Path(_))) = tile_source(&items[0].1) {
            let count = (items.len() + 16).next_power_of_two();
            out.nodes.reserve_tiles(count);
            out.scene.images.reserve(count);
        }
        #[cfg(target_os = "macos")]
        let first_viewport = set.tapes.is_empty();
        #[cfg(target_os = "macos")]
        let grow = first_viewport || ctx.scroll_y == 0.0;
        #[cfg(target_os = "macos")]
        let (retain, replay) = {
            let w = &self.windows[window];
            let scale = w.scale as f32;
            let y = ctx.scroll_y * scale;
            let common = out.recording.is_none() && !ctx.upper && ctx.lens == 0 && ctx.opacity == 1.0 && !ctx.passthrough
                && w.hot_morph.is_none() && w.slides.is_empty() && !self.anims.has_morphs_for(view)
                && matches!(scale, 1.0 | 2.0) && (0.0..4194304.0).contains(&y) && y.fract() == 0.0;
            let retain = common && out.retains();
            let replay = common && !out.retains() && !self.a11y_paint && w.input.pressed.is_none()
                && w.input.dragging.is_none() && !w.input.drag_entered && w.input.drag_over.is_empty()
                && !rebuilt && same && (!needs_layout || items.len() <= u64::BITS as usize)
                && !set.tapes.is_empty() && !self.anims.has_targets();
            if retain && set.tapes.is_empty() && !items.is_empty() {
                let limit = if items.len() + 4 >= 128 { 256 } else { 128 };
                set.tapes.resize_with((items.len() + 16).next_power_of_two().min(limit), ItemTape::default);
                if cards {
                    let warm = (items.len() + CARD_SPARES).min(set.tapes.len());
                    ItemTape::warm_rows(&mut set.tapes[..warm], &items);
                }
            }
            if retain && !items.is_empty() { out.scene.primitives.reserve(set.tapes.len() + 32); }
            (retain, replay)
        };
        for (_pos, ((i, t), &(_, _cell))) in items.iter().zip(&visible).enumerate() {
            let index = std::num::NonZeroU32::new(*i + 1).expect("item index below count");
            let c = Ctx { parent_id: child_id(id, *i as u64), ..ctx };
            if t.root != NONE {
                let r = out.nodes.track(TreeRef::Item { view, items: id, index }, t.serial);
                #[cfg(all(feature = "preheat", target_os = "macos"))]
                { out.nodes.has_preloads |= t.has_preloads; }
                #[cfg(target_os = "macos")]
                {
                    self.paint_effects |= t.embeds;
                    if !t.has_transitions && (retain || replay && !t.embeds && t.nodes.len() > 1
                        && ItemTape::replay_position(needs_layout, stale_mask, _pos))
                    {
                        if t.nodes.len() == 1 && t.text_nodes == 0 {
                            let slot = ItemTape::slot(*i, &set.tapes);
                            let scale = self.windows[window].scale as f32;
                            if self.paint_tile(r, t, c, out, &mut set.tapes[slot], scale) { continue; }
                        } else if cards && t.nodes.len() > 1 {
                            let scale = self.windows[window].scale as f32;
                            if self.paint_card(r, t, *i, _cell, c, scale, out, &mut set.tapes, grow, &visible) { continue; }
                        } else if self.paint_item(window, r, t, *i, _cell, c, out, &mut set.tapes, grow, &mut batch) { continue; }
                    }
                }
                self.paint_node(window, r, t, t.root, 0, c, out);
            }
        }
        #[cfg(target_os = "macos")]
        if retain && first_viewport && let Some((slot, _)) = set.tapes.iter().enumerate().find(|(_, t)| {
            matches!(&t.ink, ItemInk::Row(r) if r.passive && (2..=256).contains(&r.nodes.len()) && r.chunk.ink.len() <= 256)
        }) {
            let spares = if cards {
                let have = set.tapes.iter().filter(|t| !matches!(t.ink, ItemInk::Empty)).count();
                (items.len() + CARD_SPARES).saturating_sub(have)
            } else { 8 };
            let mut at = 0;
            for _ in 0..spares {
                let Some(next) = (at..set.tapes.len()).find(|&i| matches!(set.tapes[i].ink, ItemInk::Empty)) else { break };
                at = next + 1;
                let mut spare = Row::default();
                let ItemInk::Row(row) = &set.tapes[slot].ink else { unreachable!() };
                spare.reserve_like(row);
                set.tapes[next].ink = ItemInk::Row(spare);
            }
        }
        #[cfg(target_os = "macos")]
        if let Some(rec) = &mut out.splice && rec.valid && rec.rows {
            rec.cells_mode = true;
            rec.valid = retain && !self.anims.has_targets() && items.len() + 4 < set.tapes.len()
                && out.scene.retained.len() == rec.start.retained + items.len()
                && (rec.cards || out.scene.primitives.len() == rec.start.ink + items.len())
                && items.iter().zip(&visible).all(|((i, t), (_, cell))| {
                    let tape = &set.tapes[ItemTape::slot(*i, &set.tapes)];
                    rec.cells_mode &= tape.cells;
                    tape.laid == t.laid && tape.current(t, *cell)
                        && tape.splice_row(*i, t.serial).is_some_and(|row| row.whole() == rec.cards)
                });
            if rec.valid && rec.cells_mode {
                let ((_, last), prior) = items.split_last().unwrap();
                rec.repeat = prior.iter().rev().position(|(_, t)| ItemTape::identical(last, t)).map_or(0, |i| i + 1);
            }
        }
        set.items = items;
        set.painted = self.paint_pass;
        self.windows[window].item_trees.insert(id, set);
        self.visible_scratch = visible;
    }

    /// Keeps item trees that went away for the next items built, emptied so their handlers and
    /// pixels are released now.
    fn recycle(&mut self, items: impl Iterator<Item = (u32, Box<Tree>)>) {
        self.tree_pool.extend(items.map(|(_, mut t)| {
            t.recycle();
            t
        }));
    }

    /// Runs a list's item builder for item `i` with the view's value.
    #[allow(clippy::too_many_arguments)]
    fn build_item(&mut self, window: usize, view: u32, tree: &Tree, item: u32, i: u32, t: &mut Tree, batch: &mut ItemBatch) {
        let slot = &self.slots[view as usize];
        let value = slot.value.as_deref().expect("the view that owns this list is lent out while painting");
        crate::node::check_view_type(tree.items[item as usize].expects, ((*value).type_id(), slot.type_name), "an item builder");
        if t.strings.capacity() == 0 { t.strings.reserve(32); }
        let host = self.windows[window].native.clone();
        crate::platform::native::building(host, (view, slot.generation), || {
            let build = || tree.build_item(item, value, i as usize);
            batch.diff.rebuild(t, self.windows[window].scale as f32, build);
        });
        for &(_, entity, generation, render) in &t.embedded {
            self.render_embedded(window, entity, generation, render);
        }
    }
}

/// Preparation parallelizes creation of distinct font instances. A row of
/// labels in a single built-in face can go straight to measure/paint instead
/// of probing the same cache once per cell here too. An input or file font
/// still takes the full preparation path (in particular, renew its lease).
fn item_texts(t: &Tree, add: crate::text::AddNodeText) {
    #[cfg(target_os = "macos")]
    if t.text_nodes >= 32 && t.kinds.is_empty() {
        use crate::style::Font;
        let mut labels = t.nodes.iter().filter(|n| matches!(n.kind(t), Kind::Text(_)));
        if let Some(first) = labels.next() && matches!(first.style.font, Font::SYSTEM | Font::MONO)
            && labels.all(|n| first.same_style(n))
        { return; }
    }
    crate::app::leaf_texts(t, add);
}

/// Recycled trees from both the visible set and the spare pool can next
/// build any card variant. Reserve the largest observed small item in both.
#[cfg(target_os = "macos")]
fn warm_cards(items: &mut [(u32, Box<Tree>)], pool: &mut [Box<Tree>]) {
    let nodes = items.iter().map(|(_, t)| t.nodes.len()).max().unwrap_or(0).clamp(24, 256);
    let bytes = items.iter().map(|(_, t)| t.strings.len()).max().unwrap_or(0).clamp(256, 4096).next_power_of_two();
    let cold = items.iter().map(|(_, t)| t.cold_nodes.len()).max().unwrap_or(0).clamp(8, 256);
    let kinds = items.iter().map(|(_, t)| t.kinds.len()).max().unwrap_or(0).min(256);
    let labels = items.iter().map(|(_, t)| t.text_nodes as usize).max().unwrap_or(0).min(256);
    for t in &mut *pool { warm_positions(t); }
    for t in items.iter_mut().map(|(_, t)| t).chain(pool) {
        t.nodes.reserve(nodes.saturating_sub(t.nodes.len()));
        reserve_exact(&mut t.rects, nodes);
        reserve_exact(&mut t.bounds, nodes);
        reserve_exact(&mut t.scroll_size, nodes);
        reserve_exact(&mut t.cold_nodes, cold);
        reserve_exact(&mut t.kinds, kinds);
        reserve_exact(&mut t.text_memo, labels);
        t.strings.reserve_exact(bytes.saturating_sub(t.strings.len()));
    }
}

/// Absolute positioning detaches a private style even when the other
/// builder operations hit shared slots. A short card must be ready to grow
/// from four such positions to a full card (other styles can also detach
/// when the shared builder cache is full) without growing NodeList's index.
#[cfg(target_os = "macos")]
fn warm_positions(t: &mut Tree) {
    debug_assert!(t.nodes.is_empty());
    let _ = crate::node::build_into(t, || crate::stack().children((0..18).map(|_| crate::stack().absolute())));
    t.recycle();
}

/// Warm the private step table, overlay storage and reusable style slots as
/// well as the layout buffers. Never call an app's builder for an unseen item.
#[cold]
fn spare_item(nodes: usize) -> Box<Tree> {
    let mut t = Box::<Tree>::default();
    t.nodes.reserve(nodes);
    t.rects.reserve(nodes);
    t.bounds.reserve(nodes);
    t.scroll_size.reserve(nodes);
    t.text_memo.reserve(nodes);
    t.strings.reserve(32);
    let _ = crate::node::build_into(&mut t, || {
        crate::row().grow().items_center().hover(|n| n.bg(Color::TRANSPARENT))
            .child(crate::text("").w_full())
            .children((0..6).map(|_| crate::stack().size_full()))
    });
    t.recycle();
    t
}

pub(crate) fn n_id(key: u64, parent_id: u64, index: u64) -> u64 {
    if key != 0 { key } else { child_id(parent_id, index) }
}

/// Prints a developer warning once per node id per run.
pub(crate) fn warn_once(id: u64, msg: &str) {
    thread_local! {
        static SEEN: std::cell::RefCell<std::collections::HashSet<u64>> = Default::default();
    }
    if SEEN.with(|s| s.borrow_mut().insert(id)) {
        #[cfg(not(target_arch = "wasm32"))]
        eprintln!("coffee: {msg}");
        #[cfg(target_arch = "wasm32")]
        crate::sys::web::report(&format!("coffee: {msg}"));
    }
}

/// Where an image of `w × h` pixels lands in `rect`, and which part of it shows (UV 0..1).
fn fit_image(rect: Rect, w: f32, h: f32, fit: Fit) -> (Rect, Rect) {
    let full = Rect::new(0.0, 0.0, 1.0, 1.0);
    if w <= 0.0 || h <= 0.0 || rect.is_empty() {
        return (rect, full);
    }
    let (box_aspect, img_aspect) = (rect.w / rect.h, w / h);
    match fit {
        Fit::Stretch => (rect, full),
        Fit::Fill if img_aspect > box_aspect => {
            let u = box_aspect / img_aspect;
            (rect, Rect::new((1.0 - u) / 2.0, 0.0, u, 1.0))
        }
        Fit::Fill => {
            let v = img_aspect / box_aspect;
            (rect, Rect::new(0.0, (1.0 - v) / 2.0, 1.0, v))
        }
        Fit::Contain if img_aspect > box_aspect => {
            let h2 = rect.w / img_aspect;
            (Rect::new(rect.x, rect.y + (rect.h - h2) / 2.0, rect.w, h2), full)
        }
        Fit::Contain => {
            let w2 = rect.h * img_aspect;
            (Rect::new(rect.x + (rect.w - w2) / 2.0, rect.y, w2, rect.h), full)
        }
    }
}

fn has_border(s: &Style) -> bool {
    s.border.iter().any(|&b| b > 0.0) && s.border_color.paints()
}

/// The box inside the border and padding, where content goes.
fn content_box(r: Rect, s: &Style) -> Rect {
    let (b, p) = (s.border, s.pad);
    Rect::new(r.x + b[3] + p[3], r.y + b[0] + p[0], (r.w - b[1] - b[3] - p[1] - p[3]).max(0.0), (r.h - b[0] - b[2] - p[0] - p[2]).max(0.0))
}

/// Shapes `text` into `content` and emits its glyphs, snapped the way CoreGraphics snaps them.
/// `node` (a text node's tree serial, index and `text_memo` entry) lets a node whose text is
/// unchanged, even across a rebuild, skip the cache's hashing.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_text(node: Option<crate::text::TextNode>, text: &str, style: &Style, content: Rect, color: Color, scale: f32, clip: ClipId, scene: &mut Scene) {
    if text.is_empty() || !color.paints() {
        return;
    }
    if !style.font.is_permanent() && !crate::text::font_ready(style.font) {
        return;
    }
    crate::text::with_layout_node(node, text, style, Some(content.w), scale, |laid| {
        paint_text_laid(laid, style, content, color, scale, clip, scene);
    });
}

/// Paint an existing layout. In particular the editor already computed this for
/// the caret; don't hash the document or look the layout up a second time.
pub(crate) fn paint_text_laid(laid: &crate::text::TextLayout, style: &Style, content: Rect, color: Color, scale: f32, clip: ClipId, scene: &mut Scene) {
    paint_text_lines(laid, style, content, color, scale, clip, scene, false);
}

#[allow(clippy::too_many_arguments)]
fn paint_text_lines(laid: &crate::text::TextLayout, style: &Style, content: Rect, color: Color, scale: f32, clip: ClipId, scene: &mut Scene, _whole: bool) {
    let (x, y) = (crate::gpu::round_px(content.x * scale) / scale, crate::gpu::round_px(content.y * scale) / scale);
    let flush = match style.text_align {
        TextAlign::Center => 0.5,
        TextAlign::End => 1.0,
        _ => 0.0,
    };
    let x = x + flush * (crate::gpu::round_px((content.x + content.w) * scale) / scale - x - content.w);
    let snap = crate::text::pen_snapper(style.font_size, scale);
    let ink = scene.ink_color(color);
    let smoothing = style.font_smoothing;
    #[cfg(target_arch = "wasm32")]
    scene.glyph_packed(ink, clip, laid.glyphs.iter().map(|g| {
        let origin = snap(Point { x: x + g.x, y: y + g.y });
        (scene::GlyphKey { font: g.font, glyph: g.glyph, subpx: 0, level: 0, smoothing }, origin)
    }));
    #[cfg(not(target_arch = "wasm32"))]
    {
        if laid.lines.len() == 1 || _whole {
            scene.glyph_packed(ink, clip, laid.glyphs.iter().map(|g| {
                let origin = snap(Point { x: x + g.x, y: y + g.y });
                (scene::GlyphKey { font: g.font, glyph: g.glyph, subpx: 0, level: 0, smoothing }, origin)
            }));
            return;
        }
        let clip_rect = scene.clips[clip.0 as usize].rect;
        let clip_y = [crate::gpu::round_px(clip_rect.y * scale), crate::gpu::round_px((clip_rect.y + clip_rect.h) * scale)];
        for line in &laid.lines[line_window(laid, y, scale, clip_y)] {
            let cull = true;
            if cull && !line_intersects_clip(line.raster_y, y, scale, clip_y) {
                continue;
            }
            scene.glyph_packed(ink, clip, laid.glyphs[line.glyphs.start as usize..line.glyphs.end as usize].iter().map(|g| {
                let origin = snap(Point { x: x + g.x, y: y + g.y });
                (scene::GlyphKey { font: g.font, glyph: g.glyph, subpx: 0, level: 0, smoothing }, origin)
            }));
        }
    }
}

/// Emit only visible rows, using the same slab and snap rules as paint_text_laid.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn paint_mono_rows(rows: &crate::text::MonoRows<'_>, style: &Style, content: Rect, color: Color, scale: f32, clip: ClipId, scene: &mut Scene) {
    let (x, y) = (crate::gpu::round_px(content.x * scale) / scale, crate::gpu::round_px(content.y * scale) / scale);
    let snap = crate::text::pen_snapper(style.font_size, scale);
    let ink = scene.ink_color(color);
    let smoothing = style.font_smoothing;
    for i in visible_mono_rows(rows, y, scale, scene.clips[clip.0 as usize].rect) {
        scene.glyph_packed(ink, clip, rows.glyphs(i).map(|g| {
            let origin = snap(Point { x: x + g.x, y: y + g.y });
            (scene::GlyphKey { font: g.font, glyph: g.glyph, subpx: 0, level: 0, smoothing }, origin)
        }));
    }
}

/// The exact rows emitted by `paint_mono_rows`, including any raster overhang.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn visible_mono_rows(rows: &crate::text::MonoRows<'_>, y: f32, scale: f32, r: Rect) -> std::ops::Range<usize> {
    let bottom = crate::gpu::round_px((r.y + r.h) * scale);
    let top = crate::gpu::round_px(r.y * scale);
    let (mut lo, mut hi) = (0, rows.len());
    let cull = true;
    while cull && lo < hi {
        let mid = (lo + hi) / 2;
        if line_intersects_clip(rows.envelope(mid), y, scale, [top, f32::INFINITY]) { hi = mid; } else { lo = mid + 1; }
    }
    let mut end = lo;
    while end < rows.len() && (!cull || line_intersects_clip(rows.envelope(end), y, scale, [top, bottom])) {
        end += 1;
    }
    lo..end
}

/// Return a glyph *prefix* only if exactly those glyphs would be emitted by
/// `paint_text_laid`. Scrolled, sparse or non-contiguous line sets fall back.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn visible_prefix(laid: &crate::text::TextLayout, content: Rect, scale: f32, clip: Rect) -> Option<usize> {
    if laid.lines.len() < 2 || laid.glyphs.len() < 256 {
        return None;
    }
    let y = crate::gpu::round_px(content.y * scale) / scale;
    let clip_y = [crate::gpu::round_px(clip.y * scale), crate::gpu::round_px((clip.y + clip.h) * scale)];
    let mut end = 0;
    for line in &laid.lines[line_window(laid, y, scale, clip_y)] {
        if !line.glyphs.is_empty() && line_intersects_clip(line.raster_y, y, scale, clip_y) {
            if end != line.glyphs.start {
                return None;
            }
            end = line.glyphs.end;
        }
    }
    (end >= 256).then_some(end as usize)
}

/// Find candidate lines by baseline, not glyph y: CoreText can move individual
/// glyphs off the baseline. Each line already owns its exact glyph range.
#[cfg(not(target_arch = "wasm32"))]
fn line_window(laid: &crate::text::TextLayout, y: f32, scale: f32, clip: [f32; 2]) -> std::ops::Range<usize> {
    let lines = &laid.lines;
    let n = lines.len();
    if n < 64 || !y.is_finite() || !scale.is_finite() || scale <= 0.0 {
        return 0..n;
    }

    let height = lines[0].height;
    let pad = 3.0 * height;
    let first = lines.partition_point(|l| (y + l.baseline + pad) * scale < clip[0]);
    let last = first + lines[first..].partition_point(|l| (y + l.baseline - pad) * scale <= clip[1]);

    let outside = |a: usize, b: usize| {
        if a == b { return true; }
        let lo = lines[a].baseline - 2.0 * height;
        let hi = lines[b - 1].baseline + 2.0 * height;
        !line_intersects_clip([lo, hi], y, scale, clip) && lines[a..b].iter().all(|l| {
            (l.raster_y[0] >= lo) & (l.raster_y[1] <= hi)
        })
    };
    let start = if outside(0, first) { first } else { 0 };
    let end = if outside(last, n) { last } else { n };
    start..end
}

/// A vertical slab: x is deliberately unbounded, including RTL and mixed-font lines.
/// It contains every raster rect, so disjoint slabs imply every per-glyph GPU test rejects.
#[cfg(not(target_arch = "wasm32"))]
fn line_intersects_clip(envelope: [f32; 2], origin: f32, scale: f32, clip: [f32; 2]) -> bool {
    if !envelope.iter().all(|y| y.is_finite()) || !origin.is_finite() || !scale.is_finite() || scale <= 0.0 {
        return true;
    }
    let error = (origin.abs() as f64 + envelope[0].abs().max(envelope[1].abs()) as f64)
        * scale as f64 * f32::EPSILON as f64 * 4.0 + 1.0;
    let lo = (origin as f64 + envelope[0] as f64) * scale as f64 - error;
    let hi = (origin as f64 + envelope[1] as f64) * scale as f64 + error;
    !(hi <= clip[0] as f64 || lo >= clip[1] as f64)
}

/// The image cache's view of an image node's source. Not for symbols.
pub(crate) fn image_source(tree: &Tree, src: ImageSrc) -> Source<'_> {
    match src {
        ImageSrc::Path(p) | ImageSrc::Symbol(p) => Source::Path(tree.str(p)),
        ImageSrc::Bytes(b) => Source::Bytes(b),
        ImageSrc::Pixels(i) => Source::Pixels(&tree.pixels[i as usize]),
    }
}

/// Starts the picture of a node whose box is `rect` and whose effect is in play: its place in the
/// scene, for `Scene::end`, and the clip inside the picture, for `ctx` to borrow. `ctx` becomes the
/// walk's inside it, which clips nothing of it but what can't show; the ancestors' clip goes on the
/// picture once it's done.
fn begin_effect(style: &Style, rect: Rect, ctx: &mut Ctx, out: &mut Out) -> (u32, Clip) {
    let opacity = ctx.opacity * style.opacity;
    let effect = scene::Effect {
        bounds: rect,
        blur: style.content_blur.max(0.0),
        scale: style.scale,
        anchor: style.scale_anchor,
        tilt: style.tilt_x,
        rotate: style.rotate,
        motion: style.motion,
        opacity,
        clip: ctx.clip_id,
        clips: (0, 0),
        fills: (0, 0),
    };
    let lens = match ctx.lens {
        0 => Lens { zoom: effect.zoom(), clip: ctx.clip.rect, opacity },
        l => {
            let l = out.lenses[l as usize - 1];
            Lens { zoom: l.zoom.after(effect.zoom()), clip: l.zoom.rect(ctx.clip.rect).intersect(&l.clip), opacity: l.opacity * opacity }
        }
    };
    out.lenses.push(lens);
    ctx.lens = out.lenses.len() as u32;
    let clip = Clip { rect: effect.reach(ctx.clip.rect), ..Clip::NONE };
    ctx.clip_slot = out.nodes.push_clip(lens.zoom.rect(clip.rect).intersect(&lens.clip));
    let scene = out.scene(ctx.upper);
    let i = scene.begin(effect);
    ctx.clip_id = scene.clip(clip);
    (i, clip)
}

/// How the pointer treats a painted node. Inside a `.passthrough()` node only what's interactive is
/// a target. A `view(&entity)` placeholder is only where another view's tree is stitched in, so
/// unless it has handlers of its own the embedded view's root decides: a view whose root is
/// `.passthrough()` lets the pointer through to what's beneath it, as the same nodes written
/// inline would.
fn node_hit(hit: Hit, view: bool, interactive: bool, in_passthrough: bool) -> Hit {
    match hit {
        Hit::Target if !interactive && (in_passthrough || view) => Hit::Pass,
        _ => hit,
    }
}

/// What paint runs even where the clip hides it: a hosted view, placed hidden to keep its identity,
/// and a canvas, whose closure may measure what holds it.
fn runs_hidden(kind: &Kind) -> bool {
    matches!(kind, Kind::Native(_) | Kind::Canvas(_))
}
