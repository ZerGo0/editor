//! Lists and masonry: their scrollable content height, the cached masonry packing, and which
//! items can be seen at a scroll offset.

use super::{shrink_rect, Ctx, LayoutEngine, Pass, Sized};
use crate::geom::{Point, Rect};
use crate::node::{Collection, Kind, Tree};
use std::mem::MaybeUninit;

/// Packings kept at once. A window rarely has more than a few masonries.
const MAX_PACKS: usize = 16;

/// Replay at most this many items per overlapping block. A block of heights fits in 1 KiB.
const CHECKPOINT_ITEMS: usize = 256;

/// A masonry's columns at a given width: as many `column_width`-wide columns as fit, stretched.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Grid {
    pub cols: u32,
    pub col_w: f32,
    pub gap: f32,
}

impl Grid {
    pub(super) fn new(width: f32, column_width: f32, gap: f32) -> Grid {
        let w = width.max(0.0);
        let fit = (w + gap) / (column_width + gap);
        let cols = if fit.is_finite() && fit >= 1.0 { fit.min(4096.0) as u32 } else { 1 };
        let col_w = ((w - gap * (cols - 1) as f32) / cols as f32).max(0.0);
        Grid { cols, col_w, gap }
    }
}

/// A masonry's shortest-column-first packing, kept across frames. The aspect ratios are read
/// once per render of the owning view; the packing is redone only when the count, width, column
/// width, gaps, or ratios change.
#[derive(Default)]
pub(super) struct Pack {
    owner: u32,
    id: u64,
    /// Pass that last used it, for evicting the least recently used.
    used: u32,
    read: bool,
    serial: u32,
    count: u32,
    aspect: u32,
    packed: bool,
    width: f32,
    column_width: f32,
    gap: [f32; 2],
    ratios: Vec<f32>,
    grid: Grid,
    /// Sorted grids of up to 16 columns: the column heights entering each block.
    checkpoint_cols: Vec<f32>,
    /// Wider or unsorted grids only: top relative to the content box, height, column.
    top: Vec<f32>,
    height: Vec<f32>,
    col: Vec<u16>,
    col_h: Vec<f32>,
    /// Tops never decrease with a nonnegative gap: each item goes on the shortest column,
    /// and columns only grow.
    sorted: bool,
    /// Complete max-tree of block bottoms, root at 1, leaves in the second half.
    /// A single tall tile mustn't force a walk of every block between it and the viewport.
    ends: Vec<f32>,
    total: f32,
}

/// An initial packing knows the full count. Leave room for amortized growth
/// only when an existing collection gets longer.
fn reserve<T>(v: &mut Vec<T>, n: usize) {
    if v.capacity() < n {
        if v.capacity() == 0 {
            v.reserve_exact(n);
        } else {
            v.reserve(n - v.len());
        }
    }
}

impl Pack {
    const BLOCK: usize = 32;

    fn repack(&mut self, width: f32, column_width: f32, gap: [f32; 2]) {
        let g = Grid::new(width, column_width, gap[0]);
        let cols = g.cols as usize;
        let n = self.ratios.len();
        self.sorted = gap[1] >= 0.0 && gap[1].is_finite();
        let compact = self.sorted && cols <= 16;
        if compact && self.top.capacity() != 0 {
            self.top = Vec::new();
            self.height = Vec::new();
            self.col = Vec::new();
            self.col_h = Vec::new();
            self.ends = Vec::new();
        }
        let size = if compact { CHECKPOINT_ITEMS } else { Self::BLOCK };
        let blocks = if self.sorted { n.div_ceil(size) } else { 0 };
        let base = if blocks == 0 { 0 } else { blocks.next_power_of_two() };
        reserve(&mut self.ends, 2 * base);
        self.ends.truncate(base + blocks);
        self.ends.resize(2 * base, f32::NEG_INFINITY);
        let ends = &mut self.ends[base..base + blocks];
        let mut small = [0.0; 16];
        self.checkpoint_cols.clear();
        let col_h = if compact {
            small[cols..].fill(f32::INFINITY);
            reserve(&mut self.checkpoint_cols, blocks * cols);
            for (rs, end) in self.ratios.chunks(CHECKPOINT_ITEMS).zip(ends) {
                if cols == 1 {
                    self.checkpoint_cols.push(small[0]);
                } else {
                    self.checkpoint_cols.extend_from_slice(&small[..cols]);
                }
                *end = scan_block(rs, g.col_w, gap[1], cols, &mut small, |_, _, _, _| false).unwrap();
            }
            &mut small[..cols]
        } else {
            let col_h = if cols <= small.len() {
                &mut small[..cols]
            } else {
                self.col_h.clear();
                self.col_h.resize(cols, 0.0);
                &mut self.col_h[..]
            };
            let tiles = Tiles { top: &mut self.top, height: &mut self.height, col: &mut self.col, ends };
            tiles.place(&self.ratios, g.col_w, gap[1], col_h);
            col_h
        };
        self.total = if n == 0 { 0.0 } else { col_h.iter().fold(0.0f32, |a, &b| a.max(b)) - gap[1] };
        for i in (1..base).rev() {
            self.ends[i] = self.ends[2 * i].max(self.ends[2 * i + 1]);
        }
        self.grid = g;
        (self.width, self.column_width, self.gap) = (width, column_width, gap);
        self.packed = true;
    }

    /// Leftmost block at or after `node` with a bottom past `top`, or the end sentinel.
    /// When a subtree misses, drop trailing right edges and cross to the next sibling.
    fn reaching(&self, mut node: usize, top: f32) -> usize {
        let limit = if top >= 0.0 { top.abs().to_bits() as i32 } else { -1 };
        while self.ends[node].to_bits() as i32 <= limit {
            node >>= node.trailing_ones();
            if node == 0 {
                return self.ends.len();
            }
            node += 1;
        }
        while node < self.ends.len() / 2 {
            node *= 2;
            node += usize::from(self.ends[node].to_bits() as i32 <= limit);
        }
        node
    }

    fn checkpoint(&self, block: usize) -> &[f32] {
        let cols = self.grid.cols as usize;
        &self.checkpoint_cols[block * cols..(block + 1) * cols]
    }

    /// Restore a block independently: sibling blocks can be skipped even when a much
    /// earlier tile reaches across the viewport. Return true if the visitor stopped.
    fn replay(&self, block: usize, visit: impl FnMut(usize, f32, f32, u16) -> bool) -> bool {
        let start = self.checkpoint(block);
        let cols = start.len();
        let mut col_h = [f32::INFINITY; 16];
        if cols == 1 {
            col_h[0] = start[0];
        } else {
            col_h[..cols].copy_from_slice(start);
        }
        let first = block * CHECKPOINT_ITEMS;
        let rs = &self.ratios[first..self.ratios.len().min(first + CHECKPOINT_ITEMS)];
        scan_block(rs, self.grid.col_w, self.gap[1], cols, &mut col_h, visit).is_none()
    }

    /// Items intersecting `view`, in index order. Before the viewport, only the last tile
    /// of each column can still reach it. Skip whole subtrees between these tiles.
    pub(super) fn visible(&self, content: Rect, view: Rect, out: &mut Vec<(u32, Rect)>) {
        let (top, bottom) = (view.y - content.y, view.y + view.h - content.y);
        let g = self.grid;
        let stride = g.col_w + g.gap;
        let right = view.x + view.w;
        let n = self.ratios.len();
        if n == 0 {
            return;
        }
        let full_width = stride >= 0.0 && content.x + g.col_w > view.x && content.x + (g.cols - 1) as f32 * stride < right;
        let mut node = 1;
        if self.top.is_empty() && self.sorted {
            let base = self.ends.len() / 2;
            while node < self.ends.len() {
                node = self.reaching(node, top);
                if node == self.ends.len() {
                    return;
                }
                let block = node - base;
                if self.checkpoint(block).iter().copied().fold(f32::INFINITY, f32::min) >= bottom {
                    return;
                }
                let stopped = self.replay(block, |i, y, h, k| {
                    if y >= bottom {
                        return true;
                    }
                    if h > 0.0 && y + h > top && y < bottom {
                        let x = content.x + k as f32 * stride;
                        if full_width || (x < right && x + g.col_w > view.x) {
                            let idx = block * CHECKPOINT_ITEMS + i;
                            out.push((idx as u32, Rect::new(x, content.y + y, g.col_w, h)));
                        }
                    }
                    false
                });
                if stopped {
                    return;
                }
                node += 1;
            }
            return;
        }
        loop {
            let (first, end) = if self.sorted {
                node = self.reaching(node, top);
                let first = (node - self.ends.len() / 2) * Self::BLOCK;
                if first >= n {
                    return;
                }
                let next = first + Self::BLOCK;
                let end = if next < n && self.top[next] < top { next } else { n };
                (first, end)
            } else {
                (0, n)
            };
            if self.sorted && full_width && g.col_w >= 1.0 && top < bottom {
                if self.visible_span(first..end, content, top, bottom, out) {
                    return;
                }
            } else {
                let items = self.top[first..end].iter().zip(&self.height[first..end]).zip(&self.col[first..end]);
                for (i, ((&y, &h), &k)) in items.enumerate() {
                    if self.sorted && y >= bottom {
                        return;
                    }
                    if !(h > 0.0 && y + h > top && y < bottom) {
                        continue;
                    }
                    let x = content.x + k as f32 * stride;
                    if full_width || (x < right && x + g.col_w > view.x) {
                        out.push(((first + i) as u32, Rect::new(x, content.y + y, g.col_w, h)));
                    }
                }
            }
            if end == n {
                return;
            }
            node += 1;
        }
    }

    /// Emit the sorted, full-width span. Return true once the bottom of the view is reached.
    fn visible_span(&self, range: std::ops::Range<usize>, content: Rect, top: f32, bottom: f32, out: &mut Vec<(u32, Rect)>) -> bool {
        let w = self.grid.col_w;
        let stride = w + self.grid.gap;
        let item = |i: usize| {
            let x = content.x + self.col[i] as f32 * stride;
            (i as u32, Rect::new(x, content.y + self.top[i], w, self.height[i]))
        };
        let mut first = range.start;
        while first + 8 <= range.end && self.top[first + 7] <= top {
            let ys = &self.top[first..first + 8];
            let hs = &self.height[first..first + 8];
            let mut mask = overlap_mask(ys, hs, top);
            while mask != 0 {
                out.push(item(first + mask.trailing_zeros() as usize));
                mask &= mask - 1;
            }
            first += 8;
        }
        while first < range.end && self.top[first] <= top {
            if self.top[first] + self.height[first] > top {
                out.push(item(first));
            }
            first += 1;
        }
        let mut last = first;
        while last + 8 <= range.end && self.top[last + 7] < bottom {
            last += 8;
        }
        let tail = &self.top[last..range.end.min(last + 8)];
        last += before_bottom(tail, bottom);
        out.extend((first..last).map(item));
        last < range.end
    }
}

/// One bit per tile, with the first tile in the low bit.
#[inline]
fn overlap_mask(ys: &[f32], hs: &[f32], top: f32) -> u32 {
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    {
        use core::arch::aarch64::*;
        let (ys, hs) = (&ys[..8], &hs[..8]);
        // SAFETY: NEON is enabled; each input contains two groups of four.
        unsafe {
            let reaches = |i| {
                let y = vld1q_f32(ys.as_ptr().add(i));
                let h = vld1q_f32(hs.as_ptr().add(i));
                vcgtq_f32(vaddq_f32(y, h), vdupq_n_f32(top))
            };
            let lo = vandq_u32(reaches(0), vld1q_u32([1, 2, 4, 8].as_ptr()));
            let hi = vandq_u32(reaches(4), vld1q_u32([16, 32, 64, 128].as_ptr()));
            vaddvq_u32(vorrq_u32(lo, hi))
        }
    }
    #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
    {
        let mut mask = 0;
        for j in 0..8 {
            mask |= u32::from(ys[j] + hs[j] > top) << j;
        }
        mask
    }
}

#[inline]
fn before_bottom(ys: &[f32], bottom: f32) -> usize {
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    if ys.len() == 8 {
        use core::arch::aarch64::*;
        // SAFETY: NEON is enabled and both four-lane loads fit. True lanes
        // are -1, so negating their sum gives the length of the sorted prefix.
        unsafe {
            let edge = vdupq_n_f32(bottom);
            let lo = vcltq_f32(vld1q_f32(ys.as_ptr()), edge);
            let hi = vcltq_f32(vld1q_f32(ys.as_ptr().add(4)), edge);
            return vaddvq_u32(vaddq_u32(lo, hi)).wrapping_neg() as usize;
        }
    }
    ys.partition_point(|&y| y < bottom)
}

impl LayoutEngine {
    fn pack_index(&mut self, owner: u32, id: u64) -> usize {
        if let Some(i) = self.packs.iter().position(|p| p.owner == owner && p.id == id) {
            return i;
        }
        if self.packs.len() < MAX_PACKS {
            self.packs.push(Pack { owner, id, ..Pack::default() });
            return self.packs.len() - 1;
        }
        let i = (0..self.packs.len()).min_by_key(|&i| self.packs[i].used).unwrap_or(0);
        let p = &mut self.packs[i];
        (p.owner, p.id, p.read, p.packed) = (owner, id, false, false);
        i
    }

    /// The items of list or masonry `idx` that can be seen, in index order, each with its border
    /// box in the same unscrolled window coordinates as `tree.rects` (inside the padding).
    /// `scroll` is the total scroll offset applied to the collection's content (its own plus any
    /// enclosing scroll containers'), and `viewport` is where in the window items can be seen.
    /// `owner` is the view slot that rendered `tree`. Call after layout. O(visible) for lists and
    /// uniform grids. Sorted masonry searches the block max-tree, replaying only candidate
    /// blocks on grids up to 16 columns wide. Unsorted masonry checks every item.
    pub(crate) fn visible_items(
        &self,
        owner: u32,
        tree: &Tree,
        idx: u32,
        scroll: Point,
        viewport: Rect,
        out: &mut Vec<(u32, Rect)>,
    ) {
        out.clear();
        let Some(n) = tree.nodes.get(idx as usize) else { return };
        let Kind::Items { count, layout, .. } = n.kind(tree) else { return };
        let Some(&rect) = tree.rects.get(idx as usize) else { return };
        let s = &n.style;
        let content = shrink_rect(shrink_rect(rect, s.border), s.pad);
        let view = Rect::new(viewport.x + scroll.x, viewport.y + scroll.y, viewport.w, viewport.h);
        if view.is_empty() || count == 0 {
            return;
        }
        match layout {
            Collection::List { item_height } => {
                rows(out, count, Grid { cols: 1, col_w: content.w, gap: s.gap_x }, item_height, s.gap_y, content, view)
            }
            Collection::Masonry { aspect, .. } if tree.has_aspect(aspect) => {
                let id = pack_id(n.extra(tree).key, idx);
                match self.packs.iter().find(|p| p.owner == owner && p.id == id && p.packed) {
                    Some(p) => {
                        debug_assert!(
                            p.count == count && p.width == content.w,
                            "visible_items called with a masonry laid out at a different count or width; \
                             lay the window out first"
                        );
                        p.visible(content, view, out);
                    }
                    None => debug_assert!(false, "visible_items called on a masonry that hasn't been laid out"),
                }
            }
            Collection::Masonry { column_width, item_height, .. } => {
                rows(out, count, Grid::new(content.w, column_width, s.gap_x), item_height, s.gap_y, content, view)
            }
        }
    }
}

impl Pass<'_> {
    /// A list or masonry's content: zero wide, as tall as all its items, all of it scrollable.
    pub(super) fn collection(&mut self, c: Ctx, idx: u32, inner_w: Option<f32>) -> Sized {
        let n = &c.tree.nodes[idx as usize];
        let Kind::Items { count, layout, .. } = n.kind(c.tree) else { return Sized::default() };
        let (gx, gy) = (n.style.gap_x, n.style.gap_y);
        let h = match layout {
            Collection::List { item_height } => stacked(count, item_height, gy),
            Collection::Masonry { .. } if inner_w.is_none() => 0.0,
            Collection::Masonry { aspect, .. } if c.tree.has_aspect(aspect) => self.pack(c, idx, inner_w.unwrap_or(0.0)),
            Collection::Masonry { column_width, item_height, .. } => {
                let g = Grid::new(inner_w.unwrap_or(0.0), column_width, gx);
                stacked(count.div_ceil(g.cols), item_height, gy)
            }
        };
        Sized { size: [0.0, h], slack: [0.0, h] }
    }

    /// Brings masonry `idx`'s packing up to date for `width` and returns its height.
    fn pack(&mut self, c: Ctx, idx: u32, width: f32) -> f32 {
        let n = &c.tree.nodes[idx as usize];
        let Kind::Items { count, layout: Collection::Masonry { column_width, aspect, .. }, .. } = n.kind(c.tree) else {
            return 0.0;
        };
        let gap = [n.style.gap_x, n.style.gap_y];
        let i = self.eng.pack_index(c.owner, pack_id(n.extra(c.tree).key, idx));
        let pass = self.eng.pass;
        let p = &mut self.eng.packs[i];
        p.used = pass;
        if !p.read || p.serial != c.tree.serial || p.count != count || p.aspect != aspect {
            let value = self.slots.get(c.owner as usize).and_then(|s| s.value.as_deref());
            reserve(&mut p.ratios, count as usize);
            let same = match value {
                Some(v) => c.tree.read_aspects(aspect, v, &mut p.ratios, count as usize),
                None if p.ratios.len() != count as usize => {
                    p.ratios.clear();
                    p.ratios.resize(count as usize, 1.0);
                    false
                }
                None => p.ratios.iter_mut().fold(true, |same, r| same & (std::mem::replace(r, 1.0).to_bits() == 1f32.to_bits())),
            };
            (p.read, p.serial, p.count, p.aspect, p.packed) = (true, c.tree.serial, count, aspect, p.packed && same);
        }
        if !p.packed || p.width != width || p.column_width != column_width || p.gap != gap {
            p.repack(width, column_width, gap);
        }
        p.total
    }
}

/// An item's height in a column `col_w` wide: by its aspect ratio, or square without one.
fn item_h(r: f32, col_w: f32) -> f32 {
    if r > 0.0 && r.is_finite() { col_w / r } else { col_w }
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[inline]
fn height_vector(r: &[f32; 4], col_w: f32) -> core::arch::aarch64::float32x4_t {
    use core::arch::aarch64::*;
    // SAFETY: NEON is enabled and r covers four f32s.
    unsafe {
        let values = vld1q_f32(r.as_ptr());
        let bits = vsubq_u32(vreinterpretq_u32_f32(values), vdupq_n_u32(1));
        let valid = vcltq_u32(bits, vdupq_n_u32(f32::MAX.to_bits()));
        let ratio = vbslq_f32(valid, values, vdupq_n_f32(1.0));
        vdivq_f32(vdupq_n_f32(col_w), ratio)
    }
}

/// Divide independent groups of four before the serial shortest-column scan.
#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
fn item_heights<'a>(ratios: &[f32], col_w: f32, height: &'a mut [MaybeUninit<f32>]) -> &'a [f32] {
    use core::arch::aarch64::*;

    let height = &mut height[..ratios.len()];
    let (groups, tail) = ratios.as_chunks::<4>();
    let (out, rest) = height.as_chunks_mut::<4>();
    for (r, h) in groups.iter().zip(out) {
        // SAFETY: NEON is enabled and h has space for four f32s.
        unsafe { vst1q_f32(h.as_mut_ptr().cast(), height_vector(r, col_w)) };
    }
    for (&r, h) in tail.iter().zip(rest) {
        h.write(item_h(r, col_w));
    }
    // SAFETY: the vector loop and scalar tail initialized exactly ratios.len() heights.
    unsafe { height.assume_init_ref() }
}

#[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
fn item_heights<'a>(ratios: &[f32], col_w: f32, height: &'a mut [MaybeUninit<f32>]) -> &'a [f32] {
    let height = &mut height[..ratios.len()];
    for (h, &r) in height.iter_mut().zip(ratios) {
        h.write(item_h(r, col_w));
    }
    // SAFETY: every entry of the subslice was initialized above.
    unsafe { height.assume_init_ref() }
}

/// A single column needs no shortest-column search or block of temporary heights.
/// Divide four at a time, but round each addition in item order just like `scan_block`.
#[inline]
fn scan_column<const GAPPED: bool>(
    ratios: &[f32],
    col_w: f32,
    gap: f32,
    next: &mut f32,
    mut visit: impl FnMut(usize, f32, f32, u16) -> bool,
) -> Option<f32> {
    let mut y = *next;
    let mut bottom = y;
    let mut step = |i, h| {
        if visit(i, y, h, 0) {
            return true;
        }
        bottom = y + h;
        y = if GAPPED { bottom + gap } else { bottom };
        false
    };
    let (groups, tail) = ratios.as_chunks::<4>();
    for (i, r) in groups.iter().enumerate() {
        #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
        let [a, b, c, d] = {
            use core::arch::aarch64::vgetq_lane_f32;
            let h = height_vector(r, col_w);
            // SAFETY: NEON is enabled and h has four lanes.
            unsafe { [vgetq_lane_f32::<0>(h), vgetq_lane_f32::<1>(h), vgetq_lane_f32::<2>(h), vgetq_lane_f32::<3>(h)] }
        };
        #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
        let [a, b, c, d] = r.map(|v| item_h(v, col_w));
        let i = 4 * i;
        if step(i, a) || step(i + 1, b) || step(i + 2, c) || step(i + 3, d) {
            return None;
        }
    }
    for (i, &r) in tail.iter().enumerate() {
        if step(4 * groups.len() + i, item_h(r, col_w)) {
            return None;
        }
    }
    *next = y;
    Some(bottom)
}

/// Pack and replay use the very same scan. `visit` stops replay at the bottom of the view;
/// when building the index it compiles away, including extraction of the winning lane.
/// Returns the maximum bottom before adding the gap, or None if interrupted.
#[inline]
fn scan_block(
    ratios: &[f32],
    col_w: f32,
    gap: f32,
    cols: usize,
    col_h: &mut [f32; 16],
    visit: impl FnMut(usize, f32, f32, u16) -> bool,
) -> Option<f32> {
    if cols == 1 {
        return if gap == 0.0 {
            scan_column::<false>(ratios, col_w, gap, &mut col_h[0], visit)
        } else {
            scan_column::<true>(ratios, col_w, gap, &mut col_h[0], visit)
        };
    }
    let mut buf = [MaybeUninit::uninit(); CHECKPOINT_ITEMS];
    let hs = item_heights(ratios, col_w, &mut buf);
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    {
        let (groups, _) = col_h.as_chunks_mut::<4>();
        match cols.div_ceil(4) {
            1 => scan_neon::<1>(hs, gap, groups, visit),
            2 => scan_neon::<2>(hs, gap, groups, visit),
            3 => scan_neon::<3>(hs, gap, groups, visit),
            _ => scan_neon::<4>(hs, gap, groups, visit),
        }
    }
    #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
    {
        let mut visit = visit;
        let mut max_end = 0.0f32;
        for (i, &h) in hs.iter().enumerate() {
            let (mut k, mut best) = (0, col_h[0]);
            for (j, &v) in col_h[..cols].iter().enumerate().skip(1) {
                if v < best {
                    (k, best) = (j, v);
                }
            }
            if visit(i, best, h, k as u16) {
                return None;
            }
            let bottom = best + h;
            max_end = max_end.max(bottom);
            col_h[k] = bottom + gap;
        }
        Some(max_end)
    }
}

/// Storage for a placement pass and its block index (empty for unsorted grids).
struct Tiles<'a> {
    top: &'a mut Vec<f32>,
    height: &'a mut Vec<f32>,
    col: &'a mut Vec<u16>,
    ends: &'a mut [f32],
}

impl Tiles<'_> {
    fn place(self, ratios: &[f32], col_w: f32, gap: f32, col_h: &mut [f32]) {
        let n = ratios.len();
        self.top.clear();
        self.height.clear();
        self.col.clear();
        reserve(self.top, n);
        reserve(self.height, n);
        reserve(self.col, n);
        for &r in ratios {
            let h = item_h(r, col_w);
            let (mut k, mut best) = (0, col_h[0]);
            for (j, &v) in col_h.iter().enumerate().skip(1) {
                if v < best {
                    (k, best) = (j, v);
                }
            }
            self.top.push(best);
            self.height.push(h);
            self.col.push(k as u16);
            col_h[k] = best + h + gap;
        }
        for ((ys, hs), end) in self.top.chunks(Pack::BLOCK).zip(self.height.chunks(Pack::BLOCK)).zip(self.ends) {
            *end = f32::from_bits(ys.iter().zip(hs).fold(0, |m, (&y, &h)| m.max((y + h).to_bits())));
        }
    }
}

/// Specialize only the serial shortest-column scan. All column counts share
/// the height divisions, block iteration and final partial block handling.
#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
fn scan_neon<const G: usize>(
    hs: &[f32],
    gap: f32,
    groups: &mut [[f32; 4]],
    mut visit: impl FnMut(usize, f32, f32, u16) -> bool,
) -> Option<f32> {
    use core::arch::aarch64::*;

    let groups = &mut groups[..G];
    // SAFETY: NEON is enabled; every load and store covers exactly one four-lane array.
    unsafe {
        let indices = vld1q_u32([0, 1, 2, 3].as_ptr());
        let ids = std::array::from_fn::<_, G, _>(|i| vaddq_u32(indices, vdupq_n_u32(4 * i as u32)));
        let mut c = std::array::from_fn::<_, G, _>(|i| vreinterpretq_u32_f32(vld1q_f32(groups[i].as_ptr())));
        let mut max_end = vdupq_n_f32(0.0);
        for (i, &h) in hs.iter().enumerate() {
            let mut low = c[0];
            for &v in &c[1..] {
                low = vminq_u32(low, v);
            }
            let pair = vpminq_u32(low, low);
            let best = vpminq_u32(pair, pair);
            let inf = vdupq_n_u32(u32::MAX);
            let mut prior = inf;
            let mut lane = vdupq_n_u32(0);
            for j in 0..G {
                let a = c[j];
                let pair = vpminq_u32(a, a);
                let take = if G == 1 {
                    let rev = vrev64q_u32(pair);
                    let adj = vaddq_u32(a, vld1q_u32([0, 1, 0, 1].as_ptr()));
                    let far = vaddq_u32(a, vld1q_u32([0, 0, 1, 1].as_ptr()));
                    vandq_u32(vcleq_u32(adj, vrev64q_u32(a)), vcleq_u32(far, vzip1q_u32(rev, rev)))
                } else {
                    let left = vminq_u32(vextq_u32::<3>(inf, a), vextq_u32::<2>(inf, a));
                    let earlier = vminq_u32(left, vextq_u32::<1>(inf, a));
                    let winner = vandq_u32(vcltq_u32(a, prior), vceqq_u32(a, best));
                    vandq_u32(vcltq_u32(a, earlier), winner)
                };
                prior = vminq_u32(prior, vpminq_u32(pair, pair));
                let base = if G >= 3 { best } else { a };
                let next = vaddq_f32(vaddq_f32(vreinterpretq_f32_u32(base), vdupq_n_f32(h)), vdupq_n_f32(gap));
                c[j] = vbslq_u32(take, vreinterpretq_u32_f32(next), a);
                lane = vorrq_u32(lane, vandq_u32(ids[j], take));
            }
            if visit(i, vgetq_lane_f32::<0>(vreinterpretq_f32_u32(best)), h, vmaxvq_u32(lane) as u16) {
                return None;
            }
            let bottom = vaddq_f32(vreinterpretq_f32_u32(best), vdupq_n_f32(h));
            max_end = vmaxq_f32(max_end, bottom);
        }
        for (g, v) in groups.iter_mut().zip(c) {
            vst1q_f32(g.as_mut_ptr(), vreinterpretq_f32_u32(v));
        }
        Some(vgetq_lane_f32::<0>(max_end))
    }
}

/// Uniform rows of `g.cols` columns: the items intersecting `view`, in O(visible).
fn rows(out: &mut Vec<(u32, Rect)>, count: u32, g: Grid, h: f32, gap_y: f32, content: Rect, view: Rect) {
    let stride = h + gap_y;
    if !(h > 0.0 && stride > 0.0) {
        return;
    }
    let (top, bottom) = (view.y - content.y, view.y + view.h - content.y);
    let total = if g.cols == 1 { count } else { count.div_ceil(g.cols) };
    let first = ((top - h) / stride).floor() + 1.0;
    if first >= total as f32 {
        return;
    }
    let mut r = first as u32;
    if g.cols == 1 {
        let x = content.x + 0.0_f32 * (g.col_w + g.gap);
        if x < view.x + view.w && x + g.col_w > view.x {
            let mut end = ((bottom / stride).ceil() as u32).min(total);
            while end > r && (end - 1) as f32 * stride >= bottom {
                end -= 1;
            }
            while end < total && (end as f32) * stride < bottom {
                end += 1;
            }
            out.extend((r..end).map(|i| (i, Rect::new(x, content.y + i as f32 * stride, g.col_w, h))));
        }
        return;
    }
    while r < total && (r as f32) * stride < bottom {
        let y = content.y + r as f32 * stride;
        for k in 0..g.cols {
            let i = r * g.cols + k;
            if i >= count {
                break;
            }
            let x = content.x + k as f32 * (g.col_w + g.gap);
            if x < view.x + view.w && x + g.col_w > view.x {
                out.push((i, Rect::new(x, y, g.col_w, h)));
            }
        }
        r += 1;
    }
}

/// `n` items of height `h` with `gap` between them.
fn stacked(n: u32, h: f32, gap: f32) -> f32 {
    if n == 0 { 0.0 } else { n as f32 * h.max(0.0) + (n - 1) as f32 * gap }
}

/// A collection's identity for its cached packing: its key, or its index (keys are odd, so they
/// never collide with a shifted index).
fn pack_id(key: u64, idx: u32) -> u64 {
    if key != 0 { key } else { (idx as u64) << 1 }
}
