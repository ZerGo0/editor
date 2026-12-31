//! Finds a scrolled viewport between two window snapshots, and the pixels its shifted copy lacks.

use super::*;
use std::sync::mpsc::{Receiver, channel};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) struct Scroll {
    pub(super) viewport: [usize; 4],
    pub(super) dy: i32,
}

impl SlabRun {
    fn same_range(&self, old: &Self) -> bool {
        self.base == old.base && self.len == old.len && self.generation == old.generation
    }
}

#[derive(Default)]
pub(super) struct ScrollScratch {
    previous: Vec<(u32, usize)>,
    votes: Vec<(Scroll, u32)>,
    pipeline: CopyPipeline,
}

impl ScrollScratch {
    pub(super) fn large_enough(w: usize, h: usize) -> bool {
        w >= 256 && h >= 256 && w * h >= 262_144
    }

    pub(super) fn prepare(&mut self, runs: usize) {
        self.previous.clear();
        self.votes.clear();
        self.previous.reserve(runs.max(64));
        self.votes.reserve(runs.max(64));
    }

    /// The even shift that at least two retained rows of one large viewport made since `prev`.
    pub(super) fn detect(&mut self, frame: &Snapshot, prev: &Snapshot, w: usize, h: usize) -> Option<Scroll> {
        if !Self::large_enough(w, h) { return None; }
        if frame.slabs().eq(prev.slabs()) { return None; }
        self.prepare(prev.runs.len().max(frame.runs.len()));
        for (i, run) in prev.runs.iter().enumerate() {
            if let Run::Slab(s) = run { self.previous.push((s.base, i)); }
        }
        if self.previous.len() < 2 { return None; }
        self.previous.sort_unstable();
        let view = [0.0, 0.0, w as f32, h as f32];
        let mut last = None;
        for s in frame.slabs() {
            let index = self.previous.partition_point(|&(base, _)| base < s.base);
            for &(base, i) in &self.previous[index..] {
                if base != s.base { break; }
                let Run::Slab(old) = &prev.runs[i] else { unreachable!() };
                if !s.same_range(old) { continue; }
                let delta = s.dy - old.dy;
                let dy = delta.round() as i32;
                if dy == 0 || dy % 2 != 0 || (delta - dy as f32).abs() >= 1e-3 { continue; }
                let clips = (s.clip, old.clip);
                let viewport = match last {
                    Some((at, viewport)) if at == clips => viewport,
                    _ => {
                        let clip = &frame.clips[s.clip as usize];
                        let viewport = (!clip.has_soft_edge() && *clip == prev.clips[old.clip as usize]).then(|| visible(view, clip, view)).flatten()
                            .filter(|bounds| bounds.iter().all(|v| (v - v.round()).abs() < 1e-3))
                            .map(|bounds| bounds.map(|v| v.round() as usize))
                            .filter(|[l, t, r, b]| Self::large_enough(r - l, b - t));
                        last = Some((clips, viewport));
                        viewport
                    }
                };
                let Some(viewport @ [_, t, _, b]) = viewport else { continue };
                if (dy.unsigned_abs() as usize) < (b - t) / 2 {
                    self.votes.push((Scroll { viewport, dy }, s.len));
                    break;
                }
            }
        }
        self.votes.sort_unstable_by_key(|&(scroll, _)| scroll);
        let winner = self.votes.chunk_by(|a, b| a.0 == b.0).max_by_key(|v| v.len())?;
        (winner.len() >= 2 && winner.iter().map(|v| v.1 as usize).sum::<usize>() >= 8).then_some(winner[0].0)
    }
}

fn shifted([l, t, r, b]: [f32; 4], dy: i32) -> [f32; 4] {
    [l, t + dy as f32, r, b + dy as f32]
}

fn contains(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] <= b[0] && a[1] <= b[1] && a[2] >= b[2] && a[3] >= b[3]
}

fn intersection(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])]
}

/// Each side is clipped to the same destination region before comparison.
/// This proves hard clipping (uber_vs only clamps the vertex rectangle);
/// rounded and faded clip coordinates also feed the fragment shader.
fn same_clip(c: &GpuClip, old: &GpuClip, dy: i32) -> bool {
    if !c.has_soft_edge() && !old.has_soft_edge() { return true; }
    c.radii == old.radii && c.curve == old.curve
        && (c.radii == [0.0; 4] || (dy % 2 == 0 && c.rrect == shifted(old.rrect, dy)))
        && c.fade == old.fade && c.strength == old.strength
        && (c.fade == [0.0; 4] || c.frect == shifted(old.frect, dy))
        && c.fade2 == old.fade2 && c.strength2 == old.strength2
        && (c.fade2 == [0.0; 4] || c.frect2 == shifted(old.frect2, dy))
}

fn unpack(bytes: &[u8; STRIDE]) -> Instance {
    // SAFETY: STRIDE is exactly one padding-free Instance; all bit patterns
    // are valid and the packed snapshot need not be Instance-aligned.
    unsafe { bytes.as_ptr().cast::<Instance>().read_unaligned() }
}

fn flat_fill(frame: &Snapshot, key: Key<'_>) -> Option<[f32; 4]> {
    let Key::Dynamic(bytes) = key else { return None };
    let i = unpack(bytes);
    (i.kind == QUAD && i.tex == 0 && i.param == 0.0 && !frame.clips[i.clip as usize].has_soft_edge()).then_some(i.color)
}

/// The items of a snapshot whose rects `keep` accepts, in painter order.
#[derive(Clone, Copy)]
struct Walk<'a, F> {
    items: Items<'a>,
    keep: F,
}

impl<'a, F: Fn(&[f32; 4]) -> bool> Walk<'a, F> {
    fn new(s: &'a Snapshot, keep: F) -> Self {
        Walk { items: Items::new(s), keep }
    }
}

impl<'a, F: Fn(&[f32; 4]) -> bool> Iterator for Walk<'a, F> {
    type Item = (Key<'a>, &'a [f32; 4]);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let item = self.items.next()?;
            if (self.keep)(item.1) { return Some(item); }
        }
    }
}

pub(super) struct Comparison<'a> {
    pub(super) frame: &'a Snapshot,
    pub(super) prev: &'a Snapshot,
    pub(super) retained: &'a RetainedArena,
}

impl Comparison<'_> {
    fn same_fill(&self, a: Key<'_>, b: Key<'_>) -> bool {
        flat_fill(self.frame, a).is_some_and(|color| flat_fill(self.prev, b) == Some(color))
    }

    fn same_ink(&self, a: Key<'_>, b: Key<'_>, dy: i32) -> bool {
        let clip = |a: u32, b: u32| same_clip(&self.frame.clips[a as usize], &self.prev.clips[b as usize], dy);
        match (a, b) {
            (Key::Slab(a), Key::Slab(b)) => {
                if !a.same_range(b) || a.dy - b.dy != dy as f32 || !clip(a.clip, b.clip) { return false; }
                dy % 2 == 0 || instances(&self.retained.buf, a.base as usize, a.len as usize).iter().all(|i| {
                    matches!(i.kind & 0xff, MONO_GLYPH | COLOR_GLYPH) || (i.kind == QUAD && i.tex == 0 && i.param == 0.0)
                })
            }
            (Key::Dynamic(a), Key::Dynamic(b)) => self.same_instance(unpack(a), unpack(b), dy),
            _ => false,
        }
    }

    fn same_instance(&self, a: Instance, b: Instance, dy: i32) -> bool {
        a.kind == b.kind && a.rect == shifted(b.rect, dy) && a.color == b.color
            && a.param.to_bits() == b.param.to_bits()
            && same_clip(&self.frame.clips[a.clip as usize], &self.prev.clips[b.clip as usize], dy)
            && self.same_paint(a, b, dy)
    }

    fn project<'a>(
        &'a self, (key, &rect): (Key<'a>, &[f32; 4]), kept: [f32; 4], dy: i32,
    ) -> impl Iterator<Item = Option<(Instance, [f32; 4])>> + 'a {
        let mut ink = &[][..];
        if let Key::Slab(s) = key {
            let idx = self.retained.slabs.partition_point(|p| p.base <= s.base) - 1;
            if self.retained.slabs[idx].generation == s.generation {
                ink = instances(&self.retained.buf, s.base as usize, s.len as usize);
            }
        }
        (0..ink.len().max(1)).filter_map(move |i| {
            let (instance, bounds) = match key {
                Key::Dynamic(bytes) => (unpack(bytes), rect),
                Key::Slab(s) => {
                    let Some(mut inst) = ink.get(i).copied() else { return Some(None) };
                    inst.clip = s.clip;
                    inst.rect[1] += s.dy;
                    inst.rect[3] += s.dy;
                    (inst, intersection(inst.rect, rect))
                }
            };
            let bounds = shifted(bounds, dy);
            overlaps(bounds, kept).then(|| Some((instance, intersection(bounds, kept))))
        })
    }

    fn same_paint(&self, a: Instance, b: Instance, dy: i32) -> bool {
        let (i, j) = (a.tex as usize, b.tex as usize);
        let (new, old) = (&self.frame.extras, &self.prev.extras);
        let even = dy % 2 == 0;
        match a.kind & 0xff {
            QUAD if i == 0 || j == 0 => i == j && (even || a.param == 0.0),
            QUAD => {
                let brush = new[i - 1];
                even && brush == old[j - 1] && brush.b[0].to_bits() == 0
                    && (brush.b[1] == 0.0 || new[i] == old[j])
            }
            SHADOW => even && new[i] == old[j] && new[i - 1].b == old[j - 1].b
                && new[i - 1].a == shifted(old[j - 1].a, dy),
            IMAGE => (even || (a.param == 0.0 && a.kind & IMAGE_RADII_EXTRA == 0))
                && new[i - 1] == old[j - 1] && (a.kind & IMAGE_RADII_EXTRA == 0 || new[i] == old[j]),
            MONO_GLYPH | COLOR_GLYPH => i == j,
            PATH => i == j && a.param.to_bits() == 0,
            _ => false,
        }
    }
}

impl Scroll {
    /// The part of the viewport whose pixels only move, where they are now.
    fn kept(self) -> [f32; 4] {
        let [l, t, r, b] = self.viewport.map(|v| v as f32);
        let dy = self.dy as f32;
        [l, t + dy.max(0.0), r, b + dy.min(0.0)]
    }

    /// The strip of the viewport that scrolled into view.
    fn exposed(self) -> [f32; 4] {
        let [l, t, r, b] = self.viewport.map(|v| v as f32);
        let dy = self.dy as f32;
        if self.dy < 0 { [l, b + dy, r, b] } else { [l, t, r, t + dy] }
    }

    /// Whether copying the kept pixels and drawing `rects` costs less than drawing the whole viewport.
    ///
    /// A copied pixel counts as 5/6 of a drawn one, so the copy at worst breaks even, on the cheapest
    /// content.
    fn copy_pays(self, rects: &[ScissorRect]) -> bool {
        let area = |[l, t, r, b]: [f32; 4]| ((r - l).max(0.0) * (b - t).max(0.0)) as usize;
        let view = self.viewport.map(|v| v as f32);
        let drawn: usize = rects.iter().map(|&r| area(intersection(scissor_bounds(r), view))).sum();
        area(self.kept()) * 5 + drawn * 6 < area(view) * 6
    }

    /// Build the two ordered streams independently inside/outside the
    /// viewport. A primitive crossing its boundary participates in both.
    ///
    /// `kept` compares with the frame whose viewport is shifted, `still` with the frame that already holds every
    /// pixel outside it. They differ for a copy: its rows come from the surface on screen, but only the viewport
    /// is copied, and the rest of the spare is as old as the spare. Comparing everything with the spare would
    /// prove nothing about the copied rows, and comparing everything with the screen would leave the changes
    /// that the spare missed around the viewport.
    pub(super) fn damage<'a>(self, still: &Comparison<'_>, kept: &Comparison<'_>, w: usize, h: usize, out: &'a mut [ScissorRect; MAX_SCISSORS]) -> Option<&'a [ScissorRect]> {
        let mut grid = Grid::new(w, h);
        let view = self.viewport.map(|v| v as f32);
        let (cmp, kept, exposed) = (kept, self.kept(), self.exposed());
        grid.mark(exposed);

        let outside = |rect: &[f32; 4]| !contains(view, *rect);
        let mut current = Walk::new(still.frame, outside);
        let mut previous = Walk::new(still.prev, outside);
        let extras = still.frame.extras == still.prev.extras;
        let tables = still.frame.clips == still.prev.clips && still.frame.gradients == still.prev.gradients;
        loop {
            if tables { current.items.skip_equal(&mut previous.items, extras); }
            match (current.next(), previous.next()) {
                (Some((a, &ra)), Some((b, &rb))) => {
                    if ra == rb && still.same_ink(a, b, 0) { continue; }
                    if contains(ra, view) && contains(rb, view) && still.same_fill(a, b) {
                        grid.mark_minus(ra, rb);
                        grid.mark_minus(rb, ra);
                    } else {
                        grid.mark_minus(ra, view);
                        grid.mark_minus(rb, view);
                    }
                }
                (Some((_, &r)), None) | (None, Some((_, &r))) => grid.mark_minus(r, view),
                (None, None) => break,
            }
        }

        let source = shifted(kept, -self.dy);
        let mut current = Walk::new(cmp.frame, |r: &[f32; 4]| overlaps(*r, kept));
        let mut previous = Walk::new(cmp.prev, |r: &[f32; 4]| overlaps(*r, source));
        let same = |(a, ra): (Key<'_>, &[f32; 4]), (b, rb): (Key<'_>, &[f32; 4])| {
            intersection(*ra, kept) == intersection(shifted(*rb, self.dy), kept) && cmp.same_ink(a, b, self.dy)
        };
        let mut prefix = true;
        let (mut new, mut old) = (current.next(), previous.next());
        'compare: while new.is_some() || old.is_some() {
            if let (Some(a), Some(b)) = (new, old) {
                if prefix && contains(*a.1, view) && contains(*b.1, view) && cmp.same_fill(a.0, b.0) {
                    new = current.next();
                    old = previous.next();
                    continue;
                }
                prefix = false;
                if same(a, b) {
                    new = current.next();
                    old = previous.next();
                    continue;
                }
            }
            if grid.bounds == exposed {
                let (mut left, mut right) = (current, previous);
                let mut a = new.map(|i| cmp.project(i, kept, 0));
                let mut b = old.map(|i| cmp.project(i, kept, self.dy));
                let mut x = a.as_mut().and_then(Iterator::next);
                let mut y = b.as_mut().and_then(Iterator::next);
                loop {
                    match (x, y) {
                        (Some(Some((i, ra))), Some(Some((j, rb)))) if ra == rb && cmp.same_instance(i, j, self.dy) => {
                            x = a.as_mut().and_then(Iterator::next);
                            y = b.as_mut().and_then(Iterator::next);
                        }
                        (None, Some(Some(_))) => {
                            let Some(i) = left.next() else { break };
                            a = Some(cmp.project(i, kept, 0));
                            x = a.as_mut().and_then(Iterator::next);
                        }
                        (Some(Some(_)), None) => {
                            let Some(i) = right.next() else { break };
                            b = Some(cmp.project(i, kept, self.dy));
                            y = b.as_mut().and_then(Iterator::next);
                        }
                        (None, None) => {
                            (current, previous) = (left, right);
                            (new, old) = (current.next(), previous.next());
                            continue 'compare;
                        }
                        _ => break,
                    }
                }
            }
            if let (Some(a), Some(b)) = (new, old) {
                let skip_old = previous.take(32).position(|x| same(a, x));
                let skip_new = current.take(32).position(|x| same(x, b));
                if let Some(n) = skip_old && skip_new.is_none_or(|m| n <= m) {
                    for _ in 0..=n {
                        grid.mark(intersection(shifted(*old.unwrap().1, self.dy), kept));
                        old = previous.next();
                    }
                    continue;
                }
                if let Some(n) = skip_new {
                    for _ in 0..=n {
                        grid.mark(intersection(*new.unwrap().1, view));
                        new = current.next();
                    }
                    continue;
                }
            }
            if let Some((_, &r)) = old { grid.mark(intersection(shifted(r, self.dy), kept)); }
            if let Some((_, &r)) = new { grid.mark(intersection(r, view)); }
            new = current.next();
            old = previous.next();
        }
        if grid.bounds == exposed {
            let [x, y, r, b] = exposed.map(|v| v as usize);
            out[0] = ScissorRect { x, y, width: r - x, height: b - y };
            return Some(&out[..1]);
        }
        let cells = w.div_ceil(grid.cell_w) * h.div_ceil(grid.cell_h);
        if grid.dirty_count() * 5 > cells * 3 { return None; }
        grid.scissors(out).filter(|s| !s.is_empty())
    }
}

impl Grid {
    pub(super) fn dirty_count(&self) -> usize {
        self.rows.iter().map(|r| r.count_ones() as usize).sum()
    }

    /// Mark a rectangle except for the area handled by the other stream.
    fn mark_minus(&mut self, rect @ [l, t, r, b]: [f32; 4], other: [f32; 4]) {
        if !overlaps(rect, other) {
            self.mark(rect);
            return;
        }
        let [x0, y0, x1, y1] = intersection(rect, other);
        self.mark([l, t, r, y0]);
        self.mark([l, y1, r, b]);
        self.mark([l, y0, x0, y1]);
        self.mark([x1, y0, r, y1]);
    }
}

impl Snapshot {
    fn slabs(&self) -> impl Iterator<Item = &SlabRun> {
        self.runs.iter().filter_map(|run| match run {
            Run::Slab(slab) => Some(slab),
            Run::Dynamic { .. } => None,
        })
    }
}

/// Draws a `ScrollCopy`. An app that never scrolls a large list never asks for it.
///
/// A blit would need no pipeline, but a process's first blit or compute encoder, however small, adds
/// driver memory and keeps it.
#[derive(Default)]
enum CopyPipeline {
    #[default]
    Unasked,
    Building(Receiver<Built>),
    Ready(RenderPipeline),
}

/// A pipeline on its way from the queue that built it to the main thread.
struct Built(RenderPipeline);

// SAFETY: a Metal pipeline state may be made on one thread and used on another. It moves once, and
// nothing on the building thread keeps a reference to it.
unsafe impl Send for Built {}

fn build_copy_pipeline(device: &Device) -> RenderPipeline {
    let lib = device.new_library(include_str!("../scroll.metal")).unwrap_or_else(|e| panic!("compiling gpu/scroll.metal failed:\n{e}"));
    let desc = PipelineDesc {
        vertex: &shader_function(&lib, "moved_vs"), fragment: &shader_function(&lib, "moved_fs"),
        format: metal::BGRA8_UNORM, blend: false, samples: 1, archive: None,
    };
    device.new_render_pipeline(&desc).unwrap_or_else(|e| panic!("render pipeline moved_vs/moved_fs failed: {e}"))
}

impl CopyPipeline {
    /// The pipeline, or `None` while a background queue builds it: the first call starts that, and the
    /// frames until it's done draw their damage as if nothing had scrolled.
    fn get(&mut self, device: &Device) -> Option<RenderPipeline> {
        match self {
            Self::Unasked => {
                let (tx, rx) = channel();
                let device = device.clone();
                crate::sys::dispatch(crate::sys::background_queue(), move || {
                    autoreleasepool(|| tx.send(Built(build_copy_pipeline(&device))).ok());
                });
                *self = Self::Building(rx);
                None
            }
            Self::Building(rx) => {
                let Built(pipeline) = rx.try_recv().ok()?;
                *self = Self::Ready(pipeline.clone());
                Some(pipeline)
            }
            Self::Ready(pipeline) => Some(pipeline.clone()),
        }
    }
}

/// The viewport's surviving pixels, on their way from the surface on screen to a spare.
pub(in crate::gpu) struct ScrollCopy {
    shown: Texture,
    pipeline: RenderPipeline,
    /// Where they go, and how many rows further down `shown` has them.
    to: ScissorRect,
    up: i32,
}

impl ScrollCopy {
    /// Draws them in a pass over all of `spare`, which reads `shown` texel by texel.
    pub(in crate::gpu) fn encode(&self, enc: &metal::RenderEncoder, spare: &Texture) {
        let (shown, to) = (&self.shown, self.to);
        assert!(shown.id() != spare.id() && shown.format() == spare.format(), "a scroll copy needs two surfaces of one format");
        let fits = |t: &Texture, y: usize| to.x + to.width <= t.width() && y + to.height <= t.height();
        assert!(fits(spare, to.y) && to.y.checked_add_signed(self.up as isize).is_some_and(|y| fits(shown, y)));
        enc.set_pipeline(&self.pipeline);
        enc.set_vertex_bytes(0, &self.up);
        enc.set_fragment_texture(0, shown);
        enc.set_scissor(to);
        enc.draw_triangles(0..3);
    }
}

impl ScrollScratch {
    /// Finds the pixels of `frame` that the surface on screen already holds, a few rows away,
    /// and what is left to draw in `targets[spare]` after copying them.
    ///
    /// Crops may cover `shown`. They have surfaces of their own and leave `shown` and its snapshot as they were,
    /// so the snapshot still describes the pixels a copy reads, and whatever the crops showed since is damage.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn copy<'b>(
        &mut self, device: &Device, frame: &Snapshot, targets: &[Option<Surface>], spare: usize, shown: Option<&Texture>,
        retained: &RetainedArena, out: &'b mut [ScissorRect; MAX_SCISSORS],
    ) -> Option<(ScrollCopy, &'b [ScissorRect])> {
        let spare = targets[spare].as_ref()?;
        let shown = targets.iter().flatten().find(|s| Some(s.target.id()) == shown.map(Texture::id))?;
        let (w, h) = (spare.target.width(), spare.target.height());
        if shown.target.id() == spare.target.id() || shown.stamp != spare.stamp
            || (w, h) != (shown.target.width(), shown.target.height()) || frame.slabs().eq(spare.snapshot.slabs())
        {
            return None;
        }
        let scroll = self.detect(frame, &shown.snapshot, w, h)?;
        let still = Comparison { frame, prev: &spare.snapshot, retained };
        let kept = Comparison { frame, prev: &shown.snapshot, retained };
        let rects = scroll.damage(&still, &kept, w, h, out)?;
        let pays = scroll.copy_pays(rects);
        if !pays { return None; }
        let pipeline = self.pipeline.get(device)?;
        let [x, y, right, bottom] = scroll.kept().map(|v| v as usize);
        let to = ScissorRect { x, y, width: right - x, height: bottom - y };
        Some((ScrollCopy { shown: shown.target.clone(), pipeline, to, up: -scroll.dy }, rects))
    }
}
