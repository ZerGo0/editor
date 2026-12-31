//! Input: hit testing against what was painted, hover, press/click, drag capture, focus, and key routing.
//!
//! Paint records every visible node into `Frame::nodes` in paint order with its on-screen rect and
//! clip. Everything here works off that list, so input always matches the pixels.

use crate::app::Cx;
use crate::event::{Event, Mods, Phase};
use crate::geom::{Point, Rect, Zoom};
use crate::node::{self, HandlerKind, Hit, Kind, Tree, NONE};
#[cfg(not(target_arch = "wasm32"))]
use crate::platform;
use crate::platform::MouseButton;
use crate::style::Cursor;
use std::cell::{Cell, OnceCell};
use std::path::PathBuf;

/// How far a press travels before it's a drag and not a shaky click: 2 points.
const DRAG_SLOP: f32 = 2.0;

/// Consecutive nodes in paint order covered by one vertical hit range.
const HIT_BLOCK: usize = 16;

/// Where a painted node's data lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TreeRef {
    /// A view's own tree.
    View(u32),
    /// Item of list or masonry `items` rendered by `view`. Store the index plus one so zero can tag `View`.
    Item { view: u32, items: u64, index: std::num::NonZeroU32 },
}

impl TreeRef {
    pub fn view(self) -> u32 {
        match self {
            Self::View(v) | Self::Item { view: v, .. } => v,
        }
    }
}

/// Passed down a whole tree by paint. Normal views name their slot directly;
/// the top bit instead selects a frame-local entry for a list item or a large
/// view id. View tapes keep the inline form across frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CompactTreeRef(u16);

impl CompactTreeRef {
    const INDIRECT: u16 = 1 << 15;
    const SLOT: u16 = Self::INDIRECT - 1;

    #[inline(always)]
    pub fn inline_view(self) -> Option<u32> {
        (self.0 & Self::INDIRECT == 0).then_some(self.0 as u32)
    }
}

/// One painted node. Tree and clip slots are valid only in its own FrameList.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FrameNode {
    /// On-screen border box, scroll applied but *not* clipped (AX and scrolling need all of it).
    pub rect: Rect,
    /// Stable identity: the node's key, or a hash of its view and child path.
    pub id: u64,
    /// Low to high: tree node index (24), tree (16), inherited clip (22), hit (2).
    meta: u64,
}

impl FrameNode {
    const TREE: u32 = 24;
    const CLIP: u32 = Self::TREE + u16::BITS;
    const HIT: u32 = 62;
    const CLIPS: u32 = 1 << (Self::HIT - Self::CLIP);

    #[inline(always)]
    pub fn new(id: u64, tree: CompactTreeRef, idx: u32, rect: Rect, clip: u32, hit: Hit) -> Self {
        assert!(idx < 1 << Self::TREE, "too many nodes in one tree");
        debug_assert!(clip < Self::CLIPS);
        let meta = idx as u64 | ((tree.0 as u64) << Self::TREE) | ((clip as u64) << Self::CLIP) | ((hit as u64) << Self::HIT);
        Self { rect, id, meta }
    }

    #[inline(always)]
    pub fn idx(&self) -> u32 { self.meta as u32 & ((1 << Self::TREE) - 1) }

    #[inline(always)]
    pub fn tree(&self) -> CompactTreeRef { CompactTreeRef((self.meta >> Self::TREE) as u16) }

    #[inline(always)]
    fn clip_slot(&self) -> usize { ((self.meta >> Self::CLIP) as u32 & (Self::CLIPS - 1)) as usize }

    /// How the pointer treats it, inherited passthrough resolved.
    #[inline(always)]
    pub(crate) fn hit(&self) -> Hit {
        match self.meta >> Self::HIT {
            0 => Hit::Target,
            1 => Hit::Pass,
            _ => Hit::Opaque,
        }
    }
}

/// A press can outlive the frame: focus or press handlers may repaint and reuse
/// both tree slots and flat indices. Keep the original build identity by value.
#[derive(Clone, Copy)]
struct ResolvedNode {
    id: u64,
    idx: u32,
    tree: TreeRef,
    serial: u32,
}

impl ResolvedNode {
    fn tree<'a>(&self, cx: &'a Cx, window: usize) -> Option<&'a Tree> {
        cx.tree_at(window, self.tree, self.serial)
    }
}

/// A retained subtree's immutable hit data, with parent indices relative to the
/// row. Tree identity and the inherited clip are shared by the whole span.
#[derive(Clone, Copy)]
pub(crate) struct LocalNode {
    id: u64,
    idx: u32,
    rect: Rect,
    /// Low 30 bits: relative parent or NO_PARENT. Top two bits: Hit.
    parent_hit: u32,
}

#[cfg(not(target_arch = "wasm32"))]
impl LocalNode {
    pub(crate) fn id(&self) -> u64 { self.id }

    pub(crate) fn idx(&self) -> usize { self.idx as usize }

    pub(crate) fn rect(&self) -> Rect { self.rect }

    /// The row-relative index of the parent, None for a root of the row.
    pub(crate) fn parent(&self) -> Option<u32> {
        let parent = self.parent_hit & NO_PARENT;
        (parent != NO_PARENT).then_some(parent)
    }
}

impl LocalNode {
    /// Identical placement for spans and cut rows. Only their parent mapping differs.
    #[inline]
    pub(crate) fn place(&self, tree: CompactTreeRef, clip: u32, dy: f32) -> FrameNode {
        let hit = match self.parent_hit >> 30 { 0 => Hit::Target, 1 => Hit::Pass, _ => Hit::Opaque };
        FrameNode::new(self.id, tree, self.idx, self.rect.offset(0.0, dy), clip, hit)
    }
}

const NO_PARENT: u32 = (1 << 30) - 1;

const _: () = {
    assert!(size_of::<FrameNode>() == 32);
    assert!(size_of::<LocalNode>() == 32);
    assert!(Hit::Target as u32 == 0 && Hit::Pass as u32 == 1 && Hit::Opaque as u32 == 2);
};

#[derive(Clone)]
struct Span {
    /// Insertion point in `direct`, and the same point including all prior spans.
    at: u32,
    start: u32,
    parent: u32,
    tree: CompactTreeRef,
    /// Number of immediately preceding spans with this insertion point and clip.
    preceding: u16,
    clip: u32,
    dy: f32,
    row: std::rc::Rc<Vec<LocalNode>>,
}

impl Span {
    #[inline]
    fn node(&self, n: &LocalNode) -> FrameNode {
        n.place(self.tree, self.clip, self.dy)
    }

    #[inline]
    fn parent_of(&self, n: &LocalNode) -> u32 {
        let parent = n.parent_hit & NO_PARENT;
        if parent == NO_PARENT { self.parent } else { self.start + parent }
    }

    /// How much further along the flat list the following direct nodes are.
    fn shift(&self) -> u32 {
        self.start - self.at + self.row.len() as u32
    }
}

/// The ordinary nodes and (only on retained frames) spans interleaved with
/// them. All indices, including the parents of direct nodes, refer to the flat order.
/// Consumers that read the array directly get the same slice as hit testing.
#[repr(C)]
#[derive(Default)]
pub(crate) struct FrameList {
    extra: u32,
    /// A hit and its ancestors often read the same span (or the direct nodes
    /// following it) several times. A hint only; always check both edges.
    span_hint: Cell<u32>,
    direct: Vec<FrameNode>,
    /// Shared by every descendant of a clipping container, across both scenes.
    clips: Vec<Rect>,
    /// Flat parent or NONE, parallel to direct. Spans carry their own relative parents.
    parents: Vec<u32>,
    /// Build serials indexed by inline view id, local to this window's last paint.
    view_serials: Vec<u32>,
    /// One per painted item tree or large view id, not per node.
    indirect: Vec<(u32, TreeRef)>,
    spans: Vec<Span>,
    expanded: OnceCell<Vec<FrameNode>>,
    scratch: Cell<Vec<FrameNode>>,
    #[cfg(all(feature = "preheat", target_os = "macos"))]
    pub(crate) has_preloads: bool,
}

impl FrameList {
    #[inline]
    pub fn len(&self) -> usize {
        self.direct.len() + self.extra as usize
    }

    pub fn is_empty(&self) -> bool {
        self.direct.is_empty() && self.extra == 0
    }

    /// Assign once at the tree root, including before replaying a retained view.
    #[inline]
    pub fn track(&mut self, tree: TreeRef, serial: u32) -> CompactTreeRef {
        if let TreeRef::View(v) = tree && v <= CompactTreeRef::SLOT as u32 {
            let i = v as usize;
            if i >= self.view_serials.len() { self.view_serials.resize(i + 1, 0); }
            self.view_serials[i] = serial;
            return CompactTreeRef(v as u16);
        }
        let slot = self.indirect.len();
        assert!(slot <= CompactTreeRef::SLOT as usize, "too many indirect trees in one frame");
        self.indirect.push((serial, tree));
        CompactTreeRef(CompactTreeRef::INDIRECT | slot as u16)
    }

    #[inline]
    pub fn painted_tree(&self, tree: CompactTreeRef) -> (TreeRef, u32) {
        if let Some(view) = tree.inline_view() {
            return (TreeRef::View(view), self.view_serials[view as usize]);
        }
        let (serial, tree) = self.indirect[(tree.0 & CompactTreeRef::SLOT) as usize];
        (tree, serial)
    }

    fn resolve_at(&self, i: u32) -> ResolvedNode {
        let n = self.node_at(i);
        let (tree, serial) = self.painted_tree(n.tree());
        ResolvedNode { id: n.id, idx: n.idx(), tree, serial }
    }

    #[inline]
    pub fn push_clip(&mut self, rect: Rect) -> u32 {
        let slot = self.clips.len();
        assert!(slot < FrameNode::CLIPS as usize, "too many clips in one frame");
        self.clips.push(rect);
        slot as u32
    }

    #[inline]
    pub fn clip(&self, n: &FrameNode) -> &Rect { &self.clips[n.clip_slot()] }

    #[inline]
    pub fn push(&mut self, n: FrameNode, parent: u32) {
        self.direct.push(n);
        self.parents.push(parent);
    }

    pub fn clear(&mut self) {
        self.direct.clear();
        self.parents.clear();
        self.clips.clear();
        self.indirect.clear();
        #[cfg(all(feature = "preheat", target_os = "macos"))]
        { self.has_preloads = false; }
        self.spans.clear();
        self.extra = 0;
        if let Some(v) = self.expanded.take() {
            self.scratch.set(v);
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn reserve_tiles(&mut self, count: usize) {
        self.direct.reserve(count);
        self.parents.reserve(count);
        self.indirect.reserve(count);
    }

    /// Only direct item nodes can change, all using the same clip. Keep every
    /// clip and view serial (including the suffix's); item tree slots start afresh.
    #[cfg(target_os = "macos")]
    pub(crate) fn copy_prefix(&mut self, from: &Self, len: usize) -> bool {
        if from.spans.last().is_some_and(|s| s.start as usize + s.row.len() > len) { return false; }
        let n = len - from.extra as usize;
        self.clear();
        self.direct.extend_from_slice(&from.direct[..n]);
        self.parents.extend_from_slice(&from.parents[..n]);
        self.clips.extend_from_slice(&from.clips);
        self.view_serials.clone_from(&from.view_serials);
        #[cfg(feature = "preheat")]
        { self.has_preloads = from.has_preloads; }
        self.spans.extend_from_slice(&from.spans);
        self.extra = from.extra;
        true
    }

    /// Recordings never nest or append retained spans. Both parallel tails
    /// start after the same number of direct nodes, even after earlier spans.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn recording(&self, start: usize) -> impl Iterator<Item = (&FrameNode, &u32)> {
        let from = start - self.extra as usize;
        self.direct[from..].iter().zip(&self.parents[from..])
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn discard_recording(&mut self, start: usize) {
        let from = start - self.extra as usize;
        self.direct.truncate(from);
        self.parents.truncate(from);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn capture(&mut self, start: usize, row: &mut Vec<LocalNode>) {
        row.clear();
        let from = start - self.extra as usize;
        row.extend(self.direct.drain(from..).zip(self.parents.drain(from..)).map(|(n, parent)| {
            let parent = if parent == NONE || parent < start as u32 { NO_PARENT } else { parent - start as u32 };
            LocalNode { id: n.id, idx: n.idx(), rect: n.rect, parent_hit: parent | ((n.hit() as u32) << 30) }
        }));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline(always)]
    pub fn append_row(&mut self, parent: u32, tree: CompactTreeRef, clip: u32, dy: f32, row: &std::rc::Rc<Vec<LocalNode>>) {
        let at = self.direct.len() as u32;
        let preceding = match self.spans.last() {
            Some(s) if s.at == at && s.clip == clip => s.preceding.saturating_add(1),
            _ => 0,
        };
        self.spans.push(Span { at, start: self.len() as u32, parent, tree, preceding, clip, dy, row: row.clone() });
        self.extra += row.len() as u32;
    }

    /// Flat order, even for direct nodes interleaved with retained rows.
    #[inline]
    pub fn parent_at(&self, i: u32) -> u32 {
        if self.extra == 0 || i < self.spans[0].start {
            return self.parents[i as usize];
        }
        let s = self.preceding(i);
        match s.row.get((i - s.start) as usize) {
            Some(n) => s.parent_of(n),
            None => self.parents[(i - s.shift()) as usize],
        }
    }

    /// Read one node in paint order without materializing any of its siblings.
    #[inline]
    pub(crate) fn node_at(&self, i: u32) -> FrameNode {
        if self.extra == 0 || i < self.spans[0].start {
            return self.direct[i as usize];
        }
        self.after_first_span(i).0
    }

    /// The hit walk needs the node and its parent. Locate a retained row only once.
    #[inline]
    fn node_and_parent(&self, i: u32) -> (FrameNode, u32) {
        if self.extra == 0 || i < self.spans[0].start {
            return (self.direct[i as usize], self.parents[i as usize]);
        }
        self.after_first_span(i)
    }

    fn after_first_span(&self, i: u32) -> (FrameNode, u32) {
        let s = self.preceding(i);
        match s.row.get((i - s.start) as usize) {
            Some(n) => (s.node(n), s.parent_of(n)),
            None => {
                let j = (i - s.shift()) as usize;
                (self.direct[j], self.parents[j])
            }
        }
    }

    fn preceding(&self, i: u32) -> &Span {
        let hint = self.span_hint.get() as usize;
        if let Some(s) = self.spans.get(hint) && i >= s.start
            && self.spans.get(hint + 1).is_none_or(|next| i < next.start) {
            return s;
        }
        let slot = self.spans[1..].partition_point(|s| s.start <= i);
        self.span_hint.set(slot as u32);
        &self.spans[slot]
    }

    /// Retention requires plain boxes and text with visible overflow. A scroll
    /// container, like a text input, is always in the direct subsequence.
    pub(crate) fn direct(&self) -> &[FrameNode] {
        &self.direct
    }

    #[inline(always)]
    pub fn as_slice(&self) -> &[FrameNode] {
        if self.extra == 0 { &self.direct } else { self.expanded_slice() }
    }

    #[cold]
    fn expanded_slice(&self) -> &[FrameNode] {
        self.expanded.get_or_init(|| self.expand())
    }

    fn expand(&self) -> Vec<FrameNode> {
        let mut flat = self.scratch.take();
        flat.clear();
        flat.reserve(self.len());
        let mut from = 0;
        for s in &self.spans {
            flat.extend_from_slice(&self.direct[from..s.at as usize]);
            from = s.at as usize;
            flat.extend(s.row.iter().map(|n| s.node(n)));
        }
        flat.extend_from_slice(&self.direct[from..]);
        flat
    }
}

/// Paint borrows the focus and hover paths by index. Return direct references
/// even on retained frames. Only borrowing a translated node needs storage;
/// event dispatch uses `node_at` instead and never needs a backing slice.
impl std::ops::Index<usize> for FrameList {
    type Output = FrameNode;

    fn index(&self, i: usize) -> &FrameNode {
        if self.extra == 0 || i < self.spans[0].start as usize {
            return &self.direct[i];
        }
        let s = self.preceding(i as u32);
        if i - s.start as usize >= s.row.len() {
            return &self.direct[i - s.shift() as usize];
        }
        &self.expanded_slice()[i]
    }
}

impl std::ops::Deref for FrameList {
    type Target = [FrameNode];

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl<'a> IntoIterator for &'a FrameList {
    type Item = &'a FrameNode;
    type IntoIter = std::slice::Iter<'a, FrameNode>;
    fn into_iter(self) -> Self::IntoIter { self.iter() }
}

#[derive(Default)]
struct HitBlocks {
    /// A layer appended inside the last partial block also invalidates the index.
    count: usize,
    /// Conservative [top, bottom, left, right] of clipped targets per block.
    hit_y: Vec<[f32; 4]>,
    /// Kept separate from the tight array scanned to reject entire blocks.
    groups: Vec<HitGroup>,
}

struct HitGroup {
    ids: u64,
    non_pass: u16,
    targets: u16,
    /// Four sub-blocks of four nodes, transposed to one vector per edge.
    /// Bottom and right are negated, as in build_index's reduction.
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    quarters: [[f32; 4]; 4],
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
impl HitGroup {
    #[inline(always)]
    fn quarter_mask(&self, p: Point) -> u16 {
        use std::arch::aarch64::{vaddvq_u32, vandq_u32, vcgeq_f32, vcgtq_f32, vdupq_n_f32, vld1q_f32, vld1q_u32};
        let [top, neg_bottom, left, neg_right] = &self.quarters;
        // SAFETY: NEON is enabled, and each load reads a four-element array.
        unsafe {
            let above = vcgeq_f32(vdupq_n_f32(p.y), vld1q_f32(top.as_ptr()));
            let below = vcgtq_f32(vdupq_n_f32(-p.y), vld1q_f32(neg_bottom.as_ptr()));
            let after = vcgeq_f32(vdupq_n_f32(p.x), vld1q_f32(left.as_ptr()));
            let before = vcgtq_f32(vdupq_n_f32(-p.x), vld1q_f32(neg_right.as_ptr()));
            let inside = vandq_u32(vandq_u32(above, below), vandq_u32(after, before));
            let mask = vld1q_u32([0x000f, 0x00f0, 0x0f00, 0xf000].as_ptr());
            vaddvq_u32(vandq_u32(inside, mask)) as u16
        }
    }
}

/// Borrowed from the published row allocation, never the scratch buffer. One
/// header load supplies both the base address and the upper bound for `hit`.
#[derive(Clone, Copy)]
#[repr(C, align(16))]
struct RowHeader {
    ptr: *const u64,
    ymax_bits: u64,
}

impl Default for RowHeader {
    fn default() -> Self {
        static EMPTY_ROW: u64 = 0;
        Self { ptr: &raw const EMPTY_ROW, ymax_bits: 0 }
    }
}

/// A freshly painted list is immutable during queries. Keep its fast-path
/// certificates here, not in `FrameList`: building a frame need not invalidate
/// them on every push, and even an append after publication revokes them.
#[repr(C)]
#[derive(Default)]
pub(crate) struct PublishedNodes {
    motion: Motion,
    /// Positive for a single interval (excluding the sentinel), negative for four columns.
    band_rows: Cell<f32>,
    bands: OnceCell<Bands>,
    fast: Cell<RowHeader>,
    frame: FrameList,
    /// A promoted, direct single-view frame where only styles react to motion.
    style_only: OnceCell<bool>,
}

impl PublishedNodes {
    fn install_bands(&self, rows: Vec<Band>, multiple: bool) {
        if self.bands.set(Bands { rows }).is_err() { return; }
        let rows = &self.bands.get().unwrap().rows;
        if multiple {
            self.band_rows.set(-((rows.len() / 4) as f32));
        } else {
            assert!((1..=Bands::MAX_ROWS + 1).contains(&rows.len()));
            let height = (rows.len() - 1) as f32;
            self.band_rows.set(height);
            self.fast.set(RowHeader { ptr: rows.as_ptr().cast(), ymax_bits: u64::from(height.to_bits()) << 32 });
        }
    }

    fn invalidate_queries(&mut self) {
        self.fast.set(RowHeader::default());
        self.band_rows.set(0.0);
        self.style_only.take();
    }
}

impl std::ops::Deref for PublishedNodes {
    type Target = FrameList;
    fn deref(&self) -> &FrameList { &self.frame }
}

impl std::ops::DerefMut for PublishedNodes {
    fn deref_mut(&mut self) -> &mut FrameList {
        self.motion = Motion::Active;
        self.invalidate_queries();
        if let Some(flat) = self.frame.expanded.take() {
            self.frame.scratch.set(flat);
        }
        &mut self.frame
    }
}

impl<'a> IntoIterator for &'a PublishedNodes {
    type Item = &'a FrameNode;
    type IntoIter = std::slice::Iter<'a, FrameNode>;
    fn into_iter(self) -> Self::IntoIter { self.frame.iter() }
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Motion {
    /// Passive, arrow already set, and no scrollbar has ever been painted.
    Deferred,
    /// No move/hover handlers or styles, but cursor or scrollbar work remains.
    Passive,
    #[default]
    Active,
}

/// Most passive motion changes the pointer and hover together. Save their common
/// position just once, until a press or drag starts moving the pointer separately.
/// A word tag beside `pointer` lets arm64 store both tags in one instruction.
#[derive(Default)]
#[repr(u32)]
enum PendingHover {
    #[default]
    None,
    Pointer,
    Snapshot,
}

/// What an effect in play does to the nodes drawn in its picture, besides the drawing.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Lens {
    /// Where its rotation and scale, and those of the effects around it, put them in the window.
    pub zoom: Zoom,
    /// The part of the window the picture shows in.
    pub clip: Rect,
    /// The opacity of all of it, for hosted views, which aren't in the picture.
    pub opacity: f32,
}

/// A node inside an effect in play: its box and clip as if nothing were rotated or scaled, which
/// `lens` puts in the window. Its `FrameNode` has the boxes around where they land.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Inside {
    /// Indices into `InputState::nodes` and `InputState::lenses`.
    pub node: u32,
    pub lens: u32,
    pub rect: Rect,
    pub clip: Rect,
}

/// Per-window input state that survives frames.
///
/// Every field `on_mouse_move`'s passive path and `hit`'s band lookup read stays in the
/// first 128 bytes, in the order they are read; the scratch buffers and press state that
/// only dispatch touches come after.
#[repr(C)]
#[derive(Default)]
pub(crate) struct InputState {
    /// Last passive hover to resolve against this frame.
    pending_hover: PendingHover,
    /// Where the pointer is, if it is over the window. Change it with `move_pointer`
    /// unless also replacing the pending hover.
    pub pointer: Option<Point>,
    /// Painted nodes from the last frame, in paint order.
    pub nodes: PublishedNodes,
    /// A drag can move `pointer` without updating hover.
    hover_snapshot: Point,
    /// The cursor last set for this window. `update_cursor` also refreshes `motion`.
    pub cursor: Cursor,
    ever_indicators: bool,
    /// Where the left button went down, until it comes up.
    pub pressed_at: Option<Point>,
    /// Ids of nodes under the pointer, innermost first.
    pub hovered: Vec<u64>,
    /// Scratch for `update_hover`, kept so a hover change doesn't allocate: the new path's
    /// indices into `nodes`, and the ids hovered before.
    hover_path: Vec<u32>,
    hover_old: Vec<u64>,
    /// The node a mouse-down landed on, until mouse-up.
    pub pressed: Option<u64>,
    pub press_clicks: u32,
    /// The modifiers held when the left button went down.
    press_mods: Mods,
    /// The node receiving `on_drag`, captured at mouse-down.
    pub dragging: Option<u64>,
    /// The node receiving `on_middle_drag`, captured at the middle press.
    pub middle: Option<u64>,
    /// That press has travelled `DRAG_SLOP` from where it went down, so it's a drag.
    pub drag_moved: bool,
    /// A drag from outside the window is over it.
    pub drag_entered: bool,
    /// What that drag carries, for its targets.
    pub drag_paths: Vec<PathBuf>,
    /// Ids of the nodes with `on_drag_over` a drag is over, innermost first.
    pub drag_over: Vec<u64>,
    pub focus: Option<u64>,
    /// The node `on_focus` was last run for and `on_blur` hasn't: what the nodes have been told.
    pub told_focus: Option<u64>,
    /// Where focus goes whenever it would otherwise clear (`cx.default_focus`).
    pub default_focus: Option<u64>,
    /// Block index for frames too big or too sparse for `bands`: only `search` reads it.
    blocks: OnceCell<HitBlocks>,
    block_scratch: Cell<HitBlocks>,
    /// Only ordinary searches on this publication count, not scrolls or same-point cache hits.
    hit_queries: Cell<u16>,
    /// The row table's previous storage, kept so a repaint reuses it.
    band_scratch: Cell<Vec<Band>>,
    /// Hover, cursor and move dispatch share the top index (or miss) for the same point.
    /// Include the node count so appending a layer forces a fresh search.
    last_hit: Cell<Option<(Point, usize, Option<u32>)>>,
    /// Scrolls look through opaque nodes, so their top target can differ from `last_hit`.
    last_scroll_hit: Cell<Option<(Point, usize, Option<u32>)>>,
    /// The last frame's effects in play, and the nodes inside them in paint order.
    pub lenses: Vec<Lens>,
    pub inside: Vec<Inside>,
}

/// Inside [left, right) the same node wins everywhere in this one-point-high band.
/// Sixteen bytes so a row indexes by a shift, an empty band's equal edges still miss,
/// and eight bands share one cache line.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Band {
    left: f32,
    right: f32,
    node: u32,
    /// Last non-pass node touching this row, even if only for part of its height.
    last: u32,
}

/// A single-interval row: left, span, last + 1 and winner, low to high.
/// The empty word therefore has both zero width and no edge candidate.
#[derive(Clone, Copy)]
struct FastBand(u64);

impl FastBand {
    fn new(b: Band) -> Self {
        const { assert!(Bands::MAX_NODES <= u16::MAX as usize); }
        let bits = |x: f32| if x > 0.0 { x.to_bits() } else { 0 };
        let left = bits(b.left).div_ceil(1 << 16) as u16;
        let span = ((bits(b.right) >> 16) as u16).saturating_sub(left);
        let info = u64::from(left) | (u64::from(span) << 16)
            | (u64::from(b.last.wrapping_add(1) as u16) << 32) | (u64::from(b.node) << 48);
        Self(info)
    }

    #[inline(always)]
    fn covers(self, x: f32) -> bool {
        (x.to_bits() >> 16).wrapping_sub(self.0 as u16 as u32) < self.0 as u32 >> 16
    }

    fn node(self) -> u32 { (self.0 >> 48) as u32 }
    fn last(self) -> u32 { u32::from((self.0 >> 32) as u16).wrapping_sub(1) }

    /// Compact in place, then use the remaining half for hover's stable ids.
    fn pack(rows: &mut [Band], id: impl Fn(u32) -> u64) {
        const { assert!(size_of::<Band>() == 2 * size_of::<u64>()); }
        let height = rows.len();
        // SAFETY: each aligned Band is two initialized words, all bit patterns
        // valid. Write word i only after reading words 2*i and 2*i+1. Read
        // through the same pointer throughout so no mutable borrows overlap.
        let words = unsafe {
            let ptr = rows.as_mut_ptr().cast::<u64>();
            for i in 0..height {
                let b = ptr.cast::<Band>().add(i).read();
                ptr.add(i).write(Self::new(b).0);
            }
            std::slice::from_raw_parts_mut(ptr, height * 2)
        };
        let (info, ids) = words.split_at_mut(height);
        for (word, slot) in info.iter().zip(ids) { *slot = id(Self(*word).node()); }
    }
}

impl Default for Band {
    fn default() -> Self {
        Self { left: 0.0, right: 0.0, node: 0, last: NONE }
    }
}

impl Band {
    fn width(self) -> f32 { self.right - self.left }

    /// In paint order, even a partial-height overlay invalidates the x range it
    /// touches. Keep the wider old remainder or a full-height new winner.
    fn cover(&mut self, next: Self, full: bool) {
        let end = self.right.min(next.left);
        let start = self.left.max(next.right);
        let left = end - self.left;
        let right = self.right - start;
        if full && next.width() >= left.max(right) {
            *self = next;
        } else if left > right {
            self.right = end;
        } else {
            self.left = start;
        }
        self.last = next.node;
    }
}

/// Only for heavily queried, mostly row-shaped frames. Every miss uses the block search.
/// Built over the flat paint order, so retained spans and later overlays rank exactly as painted.
struct Bands {
    rows: Vec<Band>,
}

impl Bands {
    const DEMAND: u16 = 32;
    /// Below this, like the block index, a scan is cheap and a row table is not worth its memory.
    const MIN_NODES: usize = 64;
    const MAX_NODES: usize = 8192;
    /// The larger direct limit never applies to frames with retained rows.
    const MAX_EXPAND: usize = 2048;
    const MAX_ROWS: usize = 4096;

    /// Trim all previous winners before admitting the next. Even an overlay
    /// too small to keep occludes what's behind it. Discarding the narrower
    /// remainder costs a lookup, never a wrong answer.
    fn overlay(row: &mut [Band], next: Band, full: bool) {
        let mut smallest = 0;
        for i in 0..row.len() {
            let old = &mut row[i];
            if next.left < old.right && old.left < next.right {
                if next.left - old.left > old.right - next.right {
                    old.right = next.left.max(old.left);
                } else {
                    old.left = next.right.min(old.right);
                }
            }
            if row[i].width() < row[smallest].width() { smallest = i; }
        }
        if full && next.width() >= row[smallest].width() { row[smallest] = next; }
    }

    #[inline(always)]
    fn column(&self, p: Point) -> Option<u32> {
        let at = p.y as usize * 4;
        let row = &self.rows[at..at + 4];
        #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
        let index = {
            use std::arch::aarch64::{vandq_u32, vcgeq_f32, vcltq_f32, vdupq_n_f32, vld4q_u32, vminvq_u32, vornq_u32, vreinterpretq_f32_u32};
            // SAFETY: Band is repr(C), four consecutive initialized 32-bit
            // words. The checked slice contains exactly four such bands.
            unsafe {
                let lanes = vld4q_u32(row.as_ptr().cast());
                let x = vdupq_n_f32(p.x);
                let ge = vcgeq_f32(x, vreinterpretq_f32_u32(lanes.0));
                let lt = vcltq_f32(x, vreinterpretq_f32_u32(lanes.1));
                vminvq_u32(vornq_u32(lanes.2, vandq_u32(ge, lt)))
            }
        };
        #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
        let index = row.iter().find(|b| p.x >= b.left && p.x < b.right).map_or(NONE, |b| b.node);
        (index != NONE).then_some(index)
    }

    #[cold]
    fn promote(input: &InputState, nodes: &[FrameNode]) {
        if nodes.is_empty() { return; }
        let targets = nodes.iter().enumerate().filter_map(|(i, n)| {
            if n.hit() == Hit::Pass { return None; }
            let (a, c) = (n.rect, *input.nodes.clip(n));
            if !(a.x < a.x + a.w && a.y < a.y + a.h && c.x < c.x + c.w && c.y < c.y + c.h) { return None; }
            let (left, top) = (a.x.max(c.x), a.y.max(c.y));
            let (right, bottom) = ((a.x + a.w).min(c.x + c.w), (a.y + a.h).min(c.y + c.h));
            let range = top as usize..(bottom.ceil() as usize).min(Self::MAX_ROWS);
            (left < right && top < bottom && !range.is_empty()).then_some((range, top, bottom, Band { left, right, node: i as u32, ..Band::default() }))
        });

        let mut samples = [1, 3, 5, 7].map(|i| {
            let r = nodes[i * nodes.len() / 8].rect;
            ((r.y + r.h * 0.5) as usize, Band::default(), [Band::default(); 4])
        });
        let (mut left, mut right) = (f32::INFINITY, f32::NEG_INFINITY);
        let (mut height, mut work) = (0, 0);
        for (range, top, bottom, next) in targets.clone() {
            work += range.len();
            if work > Self::MAX_ROWS * 16 { return; }
            height = height.max(range.end);
            left = left.min(next.left);
            right = right.max(next.right);
            for (y, band, columns) in &mut samples {
                if range.contains(y) {
                    let full = top <= *y as f32 && (*y + 1) as f32 <= bottom;
                    band.cover(next, full);
                    Self::overlay(columns, next, full);
                }
            }
        }
        let width = right - left;
        let multiple = samples.iter().filter(|(_, _, row)| {
            row.iter().filter(|b| b.width() >= width * 0.125).count() >= 2 &&
                row.iter().map(|b| b.width()).sum::<f32>() >= width * 0.5
        }).count() >= 2;
        if height == 0 || (!multiple && samples.iter().filter(|(_, b, _)| b.width() >= width * 0.5).count() < 2) { return; }
        let mut rows = input.band_scratch.take();
        rows.clear();
        rows.resize(if multiple { height * 4 } else { height + 1 }, Band::default());
        for (range, top, bottom, next) in targets {
            for y in range {
                let full = top <= y as f32 && (y + 1) as f32 <= bottom;
                if multiple {
                    Self::overlay(&mut rows[y * 4..][..4], next, full);
                } else {
                    rows[y].cover(next, full);
                }
            }
        }
        if !multiple { FastBand::pack(&mut rows, |i| nodes[i as usize].id); }
        input.nodes.install_bands(rows, multiple);
    }
}

/// The nodes under a point, innermost first. A sentinel index rather than an `Option`
/// keeps this two words, so `hit(p).next()` returns the top node without unpacking a tag.
#[must_use]
pub(crate) struct HitIter<'a> {
    nodes: &'a FrameList,
    /// The next node to walk from, or `NONE` when the walk is over.
    current: u32,
    /// The search found a top node, which the next call yields without reading it.
    first: bool,
}

impl<'a> HitIter<'a> {
    #[inline(always)]
    fn new(nodes: &'a FrameList, top: Option<u32>) -> Self {
        match top {
            Some(current) => Self { nodes, current, first: true },
            None => Self { nodes, current: NONE, first: false },
        }
    }
}

impl Iterator for HitIter<'_> {
    type Item = u32;

    #[inline(always)]
    fn next(&mut self) -> Option<u32> {
        if self.first {
            self.first = false;
            return Some(self.current);
        }
        let i = self.current;
        if i == NONE {
            return None;
        }
        let (n, parent) = self.nodes.node_and_parent(i);
        let next = if n.hit() == Hit::Opaque { NONE } else { parent };
        self.current = next;
        (next != NONE).then_some(next)
    }
}

impl InputState {
    /// The nodes a key press goes through, innermost first: the focused node and its ancestors,
    /// else the default focus's (`cx.default_focus`) while the focused node is out of the tree or
    /// nothing is focused, else the root alone. Empty before the first paint.
    pub(crate) fn key_path(&self) -> Vec<u32> {
        let focused = self.focus.into_iter().chain(self.default_focus).find_map(|id| self.find(id));
        match focused {
            Some(fi) => self.ancestors(fi).collect(),
            None if !self.nodes.is_empty() => vec![0],
            None => Vec::new(),
        }
    }

    /// Releases a left press without dispatching a click or drop. Returns whether it held a drag.
    fn cancel_press(&mut self) -> bool {
        self.pressed = None;
        self.pressed_at = None;
        self.drag_moved = false;
        self.dragging.take().is_some()
    }

    /// `hit` at the pointer, carrying the node we read to find each parent.
    /// Hover, cursor and move all need its fields in addition to its index.
    fn under_pointer(&self) -> impl Iterator<Item = (u32, FrameNode)> + '_ {
        self.path_from(self.pointer.and_then(|p| self.hit(p).next()))
    }

    #[inline]
    fn path_from(&self, mut at: Option<u32>) -> impl Iterator<Item = (u32, FrameNode)> + '_ {
        std::iter::from_fn(move || {
            let i = at?;
            let (n, parent) = self.nodes.node_and_parent(i);
            at = (n.hit() != Hit::Opaque && parent != NONE).then_some(parent);
            Some((i, n))
        })
    }

    /// A promoted list may be queried hundreds of times between paints. For
    /// a single live view with no move/hover callbacks or cursor changes, an
    /// entering style settles repaint: no leave lookup can add more work.
    fn style_hover(&mut self, slots: &[crate::app::Slot], top: u32) -> Option<bool> {
        let nodes = &self.nodes;
        if nodes.band_rows.get() == 0.0 || nodes.extra != 0 || self.dragging.is_some() || self.drag_entered {
            return None;
        }
        let key = nodes.direct[top as usize].tree();
        let view = key.inline_view()? as usize;
        let tree = slots.get(view)?.tree.as_deref()?;
        if tree.serial != nodes.view_serials[view] { return None; }
        if !*nodes.style_only.get_or_init(|| nodes.direct.iter().all(|n| {
            n.tree() == key && tree.nodes[n.idx() as usize].style.cursor == Cursor::Arrow
                && !handlers(tree, n.idx()).any(|h| matches!(tree.handlers[h as usize].kind, HandlerKind::Move | HandlerKind::Hover))
        })) { return None; }

        let mut now = std::mem::take(&mut self.hover_old);
        now.clear();
        let mut repaint = false;
        let styled = |n: &FrameNode| tree.nodes[n.idx() as usize].extra(tree).hover != NONE;
        for (_, n) in self.path_from(Some(top)) {
            now.push(n.id);
            if !repaint && styled(&n) && !self.hovered.contains(&n.id) { repaint = true; }
        }
        if !repaint {
            let common = self.hovered.iter().rev().zip(now.iter().rev()).take_while(|(a, b)| a == b).count();
            repaint = self.hovered[..self.hovered.len() - common].iter().any(|id| {
                !now.contains(id) && self.find(*id).is_some_and(|i| styled(&nodes.direct[i as usize]))
            });
        }
        self.hover_old = std::mem::replace(&mut self.hovered, now);
        Some(repaint)
    }

    fn passive(&self) -> bool {
        self.nodes.motion != Motion::Active
    }

    pub(crate) fn set_passive(&mut self, passive: bool) {
        self.nodes.motion = if !passive || !self.inside.is_empty() {
            Motion::Active
        } else if self.ever_indicators || self.cursor != Cursor::Arrow {
            Motion::Passive
        } else {
            Motion::Deferred
        };
    }

    pub(crate) fn note_indicators(&mut self) {
        self.ever_indicators = true;
        self.set_passive(self.passive());
    }

    #[inline(always)]
    pub(crate) fn defer_hover(&mut self, pos: Point) {
        self.pending_hover = PendingHover::Pointer;
        self.pointer = Some(pos);
    }

    /// A button press or drag need not change the hover path. Freeze any
    /// pending hover at the previous point before changing the pointer alone.
    fn move_pointer(&mut self, pos: Option<Point>) {
        if let PendingHover::Pointer = self.pending_hover && let Some(p) = self.pointer {
            self.pending_hover = PendingHover::Snapshot;
            self.hover_snapshot = p;
        }
        self.pointer = pos;
    }

    /// Resolve the last passive move before reading `hovered` or replacing the nodes.
    pub(crate) fn materialize_hover(&mut self) {
        let snapshot = match std::mem::take(&mut self.pending_hover) {
            PendingHover::None => return,
            PendingHover::Pointer => self.pointer.expect("pending pointer"),
            PendingHover::Snapshot => self.hover_snapshot,
        };
        let mut hovered = std::mem::take(&mut self.hovered);
        hovered.clear();
        hovered.extend(self.hit(snapshot).map(|i| self.nodes.node_at(i).id));
        self.hovered = hovered;
    }

    /// Check the materialized path against the previous frame, before paint
    /// takes its nodes. A kept offscreen container can change the next walk
    /// even if its style never changes. Inspect spans without expanding them.
    #[cfg(target_os = "macos")]
    pub(crate) fn unstyled_onscreen_hover<'a>(&self, tree_of: impl Fn(&FrameNode) -> Option<&'a Tree>) -> bool {
        if self.pressed.is_some() { return false; }
        if self.hovered.is_empty() { return true; }
        self.pointer.is_some() && self.hovered.iter().all(|&id| {
            let Some(i) = self.find(id) else { return false };
            let n = self.nodes.node_at(i);
            if n.rect.intersect(self.nodes.clip(&n)).is_empty() { return false; }
            let Some(tree) = tree_of(&n) else { return false };
            let Some(node) = tree.nodes.get(n.idx() as usize) else { return false };
            let extra = node.extra(tree);
            extra.hover == NONE && extra.active == NONE && node.style.cursor == Cursor::Arrow
                && (extra.first_handler == NONE || (!tree.has_handler(n.idx(), HandlerKind::Hover)
                    && !tree.has_handler(n.idx(), HandlerKind::Move)))
        })
    }

    fn reset_hits(&mut self) {
        self.materialize_hover();
        self.nodes.motion = Motion::Active;
        self.last_hit.set(None);
        self.last_scroll_hit.set(None);
        self.hit_queries.set(0);
        self.nodes.invalidate_queries();
        if let Some(bands) = self.nodes.bands.take() {
            self.band_scratch.set(bands.rows);
        }
        if let Some(blocks) = self.blocks.take() {
            self.block_scratch.set(blocks);
        }
    }

    /// A validated direct range after all retained spans. Invalidate expanded
    /// nodes, hover acceleration and hit indices just like a full publication.
    #[cfg(target_os = "macos")]
    pub(crate) fn tile_nodes(&mut self, start: usize, len: usize) -> &mut [FrameNode] {
        self.reset_hits();
        let list = &mut *self.nodes;
        let at = start - list.extra as usize;
        &mut list.direct[at..at + len]
    }

    pub(crate) fn take_nodes(&mut self) -> FrameList {
        self.reset_hits();
        self.nodes.clear();
        std::mem::take(&mut self.nodes.frame)
    }

    fn id_bit(id: u64) -> u64 {
        1 << (id >> 58)
    }

    pub(crate) fn publish_nodes(&mut self, nodes: FrameList) {
        self.reset_hits();
        self.nodes.frame = nodes;
    }

    fn build_index(&self, nodes: &[FrameNode]) -> HitBlocks {
        let mut index = self.block_scratch.take();
        index.count = nodes.len();
        index.hit_y.clear();
        index.groups.clear();
        if nodes.len() < 64 {
            return index;
        }
        let blocks = nodes.chunks(HIT_BLOCK);
        index.hit_y.reserve(blocks.len());
        index.groups.reserve(blocks.len());
        #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
        for block in blocks {
            use std::arch::aarch64::{float32x4x4_t, vld1q_f32, vmaxnmq_f32, vminnmq_f32, vst1q_f32, vst4q_f32};

            let edges = |r: Rect| [r.y, -(r.y + r.h), r.x, -(r.x + r.w)];
            let mut bounds = [f32::INFINITY; 4];
            let (mut ids, mut non_pass, mut targets) = (0, 0, 0);
            let mut quarters = [[0.0; 4]; 4];
            // SAFETY: NEON is enabled. Each load reads four initialized f32s,
            // and bounds and quarters hold four and sixteen writable f32s respectively.
            unsafe {
                let mut acc = [vld1q_f32(bounds.as_ptr()); 4];
                for (i, n) in block.iter().enumerate() {
                    ids |= Self::id_bit(n.id);
                    if n.hit() != Hit::Pass {
                        let bit = 1u16 << i;
                        non_pass |= bit;
                        if n.hit() == Hit::Target {
                            targets |= bit;
                        }
                        let rect = vld1q_f32(edges(n.rect).as_ptr());
                        let clip = vld1q_f32(edges(*self.nodes.clip(n)).as_ptr());
                        let q = &mut acc[i / 4];
                        *q = vminnmq_f32(*q, vmaxnmq_f32(rect, clip));
                    }
                }
                let [a, b, c, d] = acc;
                vst4q_f32(quarters.as_mut_ptr().cast(), float32x4x4_t(a, b, c, d));
                vst1q_f32(bounds.as_mut_ptr(), vminnmq_f32(vminnmq_f32(a, b), vminnmq_f32(c, d)));
            }
            bounds[1] = -bounds[1];
            bounds[3] = -bounds[3];
            index.hit_y.push(bounds);
            index.groups.push(HitGroup { ids, non_pass, targets, quarters });
        }
        #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
        for block in blocks {
            let (mut top, mut bottom) = (f32::INFINITY, f32::NEG_INFINITY);
            let (mut left, mut right) = (f32::INFINITY, f32::NEG_INFINITY);
            let (mut ids, mut non_pass, mut targets) = (0, 0, 0);
            for (i, n) in block.iter().enumerate() {
                ids |= Self::id_bit(n.id);
                if n.hit() != Hit::Pass {
                    let bit = 1u16 << i;
                    non_pass |= bit;
                    if n.hit() == Hit::Target {
                        targets |= bit;
                    }
                    let clip = self.nodes.clip(n);
                    top = top.min(n.rect.y.max(clip.y));
                    bottom = bottom.max((n.rect.y + n.rect.h).min(clip.y + clip.h));
                    left = left.min(n.rect.x.max(clip.x));
                    right = right.max((n.rect.x + n.rect.w).min(clip.x + clip.w));
                }
            }
            index.hit_y.push([top, bottom, left, right]);
            index.groups.push(HitGroup { ids, non_pass, targets });
        }
        index
    }

    #[inline(always)]
    fn contains(&self, n: &FrameNode, p: Point) -> bool {
        #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
        use std::arch::aarch64::{
            vaddq_f32, vandq_u32, vcgeq_f32, vcltq_f32, vld1q_f32, vminvq_u32,
            vreinterpretq_f32_u64, vreinterpretq_u64_f32, vuzp1q_u64, vuzp2q_u64,
        };

        #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
        let point = {
            let xy = [p.x, p.y, p.x, p.y];
            // SAFETY: NEON is enabled and xy holds four initialized f32s.
            unsafe { vld1q_f32(xy.as_ptr()) }
        };
        #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
        {
            const {
                use std::mem::offset_of;
                assert!(offset_of!(Rect, x) == 0 && offset_of!(Rect, y) == 4);
                assert!(offset_of!(Rect, w) == 8 && offset_of!(Rect, h) == 12);
            }
            // SAFETY: NEON is enabled; each Rect contains four initialized,
            // contiguous f32s as checked above. Unzip *pairs* to keep x,y together.
            unsafe {
                let r = vreinterpretq_u64_f32(vld1q_f32(std::ptr::from_ref(&n.rect).cast()));
                let c = vreinterpretq_u64_f32(vld1q_f32(std::ptr::from_ref(self.nodes.clip(n)).cast()));
                let lower = vreinterpretq_f32_u64(vuzp1q_u64(r, c));
                let upper = vaddq_f32(lower, vreinterpretq_f32_u64(vuzp2q_u64(r, c)));
                vminvq_u32(vandq_u32(vcgeq_f32(point, lower), vcltq_f32(point, upper))) != 0
            }
        }
        #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
        {
            self.nodes.clip(n).contains(p) && n.rect.contains(p)
        }
    }

    #[inline(always)]
    fn top(&self, nodes: &[FrameNode], p: Point, scroll: bool) -> Option<u32> {
        let contains = |n: &FrameNode| self.contains(n, p);
        let index = if !scroll && nodes.len() >= 64 && self.hit_queries.get() == 1 {
            self.blocks.get()
        } else {
            Some(self.blocks.get_or_init(|| self.build_index(nodes)))
        };
        let Some(index) = index.filter(|b| !b.groups.is_empty() && b.count == nodes.len()) else {
            let hits = |n: &FrameNode| {
                let target = if scroll { n.hit() == Hit::Target } else { n.hit() != Hit::Pass };
                target && contains(n)
            };
            return nodes.iter().rposition(hits).map(|i| i as u32);
        };
        for (block, &[top, bottom, left, right]) in index.hit_y.iter().enumerate().rev() {
            if p.y < top || p.y >= bottom || p.x < left || p.x >= right {
                continue;
            }
            let start = block * HIT_BLOCK;
            let group = &index.groups[block];
            let mut candidates = if scroll { group.targets } else { group.non_pass };
            #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
            {
                candidates &= group.quarter_mask(p);
            }
            #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
            if candidates == u16::MAX {
                if let Some(i) = nodes[start..start + HIT_BLOCK].iter().rposition(contains) {
                    return Some((start + i) as u32);
                }
                continue;
            }
            while candidates != 0 {
                let bit = (u16::BITS - 1 - candidates.leading_zeros()) as usize;
                candidates ^= 1u16 << bit;
                if contains(&nodes[start + bit]) {
                    return Some((start + bit) as u32);
                }
            }
        }
        None
    }

    /// Hit blocks cover just `direct`. Check only spans painted on top of its
    /// winner, last first. Each span has a single clip; add dy to the rect,
    /// not -dy to the pointer (rounding at a half-open edge can differ).
    #[inline]
    fn target(&self, p: Point, scroll: bool) -> Option<u32> {
        if !self.inside.is_empty() { return self.target_in_effects(p, scroll); }
        let direct = self.top(&self.nodes.direct, p, scroll);
        if self.nodes.extra == 0 {
            return direct;
        }
        let mut spans = self.nodes.spans.as_slice();
        while let Some(s) = spans.last() {
            if let Some(i) = direct && i >= s.at {
                return Some(i + s.shift());
            }
            let (before, run) = spans.split_at(spans.len() - 1 - s.preceding as usize);
            spans = before;
            if !self.nodes.clips[s.clip as usize].contains(p) { continue; }
            for s in run.iter().rev() {
                if let Some(i) = s.row.iter().rposition(|n| {
                    let hit = n.parent_hit >> 30;
                    let eligible = if scroll { hit == Hit::Target as u32 } else { hit != Hit::Pass as u32 };
                    eligible && n.rect.offset(0.0, s.dy).contains(p)
                }) {
                    return Some(s.start + i as u32);
                }
            }
        }
        direct
    }

    /// The blocks and rows go by boxes in the window; a node an effect rotates or scales has to be
    /// asked itself.
    #[cold]
    fn target_in_effects(&self, p: Point, scroll: bool) -> Option<u32> {
        let target = |n: FrameNode| if scroll { n.hit() == Hit::Target } else { n.hit() != Hit::Pass };
        (0..self.nodes.len() as u32).rev().find(|&i| target(self.nodes.node_at(i)) && self.over(i, p))
    }

    /// Indices into `nodes` of everything under `p`, innermost (last painted) first, down to an
    /// opaque node if there is one.
    #[inline(always)]
    pub(crate) fn hit(&self, p: Point) -> HitIter<'_> {
        match self.band(p) {
            Some(top) => HitIter { nodes: &self.nodes, current: top, first: true },
            None => HitIter::new(&self.nodes, self.search(Self::point_bits(p))),
        }
    }

    #[inline(always)]
    fn point_bits(p: Point) -> u64 {
        (u64::from(p.y.to_bits()) << 32) | u64::from(p.x.to_bits())
    }

    fn unpack(xy: u64) -> Point {
        Point { x: f32::from_bits(xy as u32), y: f32::from_bits((xy >> 32) as u32) }
    }

    #[inline(always)]
    fn single_row(&self, xy: u64) -> FastBand {
        let header = self.nodes.fast.get();
        let y = Self::unpack(xy.min(header.ymax_bits)).y;
        // SAFETY: install_bands publishes height <= 4096 plus an empty row,
        // so truncating this finite y indexes the first plane. Mutation
        // invalidates the header before taking the allocation; a zero height
        // indexes only the static empty row.
        FastBand(unsafe { *header.ptr.add(y as usize) })
    }

    /// Answer from the promoted table, or None to try the ordinary search.
    #[inline(always)]
    fn band(&self, p: Point) -> Option<u32> {
        let xy = Self::point_bits(p);
        let b = self.single_row(xy);
        if b.covers(p.x) { return Some(b.node()); }
        if b.last() == NONE { return None; }
        self.band_edge(xy, b.last())
    }

    /// Reject a changed leaf before walking the unchanged-path comparison.
    fn hover_top(&self, p: Point) -> Option<(u32, u64)> {
        let xy = Self::point_bits(p);
        let b = self.single_row(xy);
        if b.covers(p.x) {
            // SAFETY: a covered point cannot select the sentinel. The
            // parallel stable-id plane includes the same number of entries.
            let at = self.nodes.band_rows.get() as usize + 1 + p.y as usize;
            let id = unsafe { *self.nodes.fast.get().ptr.add(at) };
            return Some((b.node(), id));
        }
        let edge = if b.last() == NONE { None } else { self.band_edge(xy, b.last()) };
        let i = edge.or_else(|| self.search(xy))?;
        Some((i, self.nodes.node_at(i).id))
    }

    /// Beside a wide label, a sibling or the row itself often wins. No later
    /// non-pass node can cover this y. Try 128 bytes of nodes in reverse paint
    /// order, but only where flat indices still address `direct`.
    #[cold]
    #[inline(never)]
    fn band_edge(&self, xy: u64, last: u32) -> Option<u32> {
        let p = Self::unpack(xy);
        let nodes = &self.nodes;
        if nodes.extra != 0 && last >= nodes.spans[0].start { return None; }
        let first = last.saturating_sub(3);
        let tail = &nodes.direct[first as usize..=last as usize];
        tail.iter().rposition(|n| {
            n.hit() != Hit::Pass && self.contains(n, p)
        }).map(|i| first + i as u32)
    }

    #[cold]
    #[inline(never)]
    fn search(&self, xy: u64) -> Option<u32> {
        let p = Self::unpack(xy);
        if (p.y >= 0.0) & (p.y < -self.nodes.band_rows.get())
            && let Some(top) = self.nodes.bands.get().unwrap().column(p) {
            return Some(top);
        }
        self.uncached_band(p)
    }

    #[inline(never)]
    fn uncached_band(&self, p: Point) -> Option<u32> {
        let len = self.nodes.len();
        match self.last_hit.get() {
            Some((at, count, top)) if at == p && count == len => top,
            _ => {
                let queries = self.hit_queries.get();
                let max = if self.nodes.extra == 0 { Bands::MAX_NODES } else { Bands::MAX_EXPAND };
                if queries < Bands::DEMAND && (Bands::MIN_NODES..=max).contains(&len) && self.inside.is_empty() {
                    self.hit_queries.set(queries + 1);
                    if queries + 1 == Bands::DEMAND { Bands::promote(self, self.nodes.as_slice()); }
                }
                let top = self.target(p, false);
                self.last_hit.set(Some((p, len, top)));
                top
            }
        }
    }

    /// What a scroll at `p` looks through: `hit`, but opaque nodes aren't there.
    pub fn hit_scroll(&self, p: Point) -> impl Iterator<Item = u32> + '_ {
        let len = self.nodes.len();
        let top = match self.last_scroll_hit.get() {
            Some((at, count, top)) if at == p && count == len => top,
            _ => {
                let top = match self.last_hit.get() {
                    Some((at, count, top)) if at == p && count == len && top.is_none_or(|i| self.nodes.node_at(i).hit() != Hit::Opaque) => top,
                    _ => self.target(p, true),
                };
                self.last_scroll_hit.set(Some((p, len, top)));
                top
            }
        };
        self.ancestors(top.unwrap_or(NONE))
    }

    pub fn find(&self, id: u64) -> Option<u32> {
        let direct = self.find_in(&self.nodes.direct, id);
        #[cfg(not(target_arch = "wasm32"))]
        if self.nodes.extra != 0 && direct.is_none_or(|i| i >= self.nodes.spans[0].at) {
            let mut shift = 0;
            for s in &self.nodes.spans {
                if direct.is_some_and(|i| i < s.at) {
                    break;
                }
                if let Some(i) = s.row.iter().position(|n| n.id() == id) {
                    return Some(s.start + i as u32);
                }
                shift = s.shift();
            }
            return direct.map(|i| i + shift);
        }
        direct
    }

    fn find_in(&self, nodes: &[FrameNode], id: u64) -> Option<u32> {
        let index = self.blocks.get_or_init(|| self.build_index(nodes));
        if index.groups.is_empty() || index.count != nodes.len() {
            return nodes.iter().position(|n| n.id == id).map(|i| i as u32);
        }
        let bit = Self::id_bit(id);
        for (block, group) in index.groups.iter().enumerate() {
            if group.ids & bit == 0 {
                continue;
            }
            let start = block * HIT_BLOCK;
            let end = (start + HIT_BLOCK).min(nodes.len());
            if let Some(i) = nodes[start..end].iter().position(|n| n.id == id) {
                return Some((start + i) as u32);
            }
        }
        None
    }

    /// Where node `i` is in the window, as what puts it there and the box that puts there. Everything a
    /// node knows of itself, from its size to its text, goes by that box.
    pub(crate) fn placed(&self, i: u32) -> (Zoom, Rect) {
        match self.inside.binary_search_by_key(&i, |s| s.node) {
            Ok(s) => (self.lenses[self.inside[s].lens as usize].zoom, self.inside[s].rect),
            Err(_) => (Zoom::ONE, self.nodes.node_at(i).rect),
        }
    }

    /// Whether `p` is on node `i` where it shows.
    pub(crate) fn over(&self, i: u32, p: Point) -> bool {
        let n = self.nodes.node_at(i);
        self.nodes.clip(&n).contains(p) && n.rect.contains(p)
            && self.inside.binary_search_by_key(&i, |s| s.node).map_or(true, |s| {
                let s = &self.inside[s];
                let p = self.lenses[s.lens as usize].zoom.undo(p);
                s.clip.contains(p) && s.rect.contains(p)
            })
    }

    /// `i` and its parents, innermost first; nothing for `NONE`.
    pub(crate) fn ancestors(&self, i: u32) -> impl Iterator<Item = u32> + '_ {
        std::iter::successors((i != NONE).then_some(i), |&i| Some(self.nodes.parent_at(i)).filter(|&p| p != NONE))
    }
}

impl Cx {
    /// The tree a node `window` painted came from. None if it's gone since that paint: its view
    /// was released, or re-rendered for another window that shows it too.
    pub(crate) fn tree_of(&self, window: usize, n: &FrameNode) -> Option<&Tree> {
        let (r, serial) = self.windows.get(window)?.input.nodes.painted_tree(n.tree());
        self.tree_at(window, r, serial)
    }

    fn tree_at(&self, window: usize, r: TreeRef, serial: u32) -> Option<&Tree> {
        let tree = match r {
            TreeRef::View(v) => self.slots.get(v as usize)?.tree.as_deref()?,
            TreeRef::Item { items, index, .. } => {
                let set = self.windows.get(window)?.item_trees.get(&items)?;
                let index = index.get() - 1;
                set.items.iter().find(|(i, _)| *i == index).map(|(_, t)| t.as_ref())?
            }
        };
        (tree.serial == serial).then_some(tree)
    }

    fn has_handler(&self, window: usize, n: &FrameNode, kind: HandlerKind) -> bool {
        self.tree_of(window, n).is_some_and(|t| t.has_handler(n.idx(), kind))
    }

    /// Runs every handler of `kind` (and matching `chord`, for keys) on node `fi`. Returns how many ran.
    pub(crate) fn fire(&mut self, window: usize, fi: u32, kind: HandlerKind, chord: &str, event: &Event) -> usize {
        let nodes = &self.windows[window].input.nodes;
        if fi as usize >= nodes.len() { return 0; }
        let n = nodes.node_at(fi);
        let (r, serial) = nodes.painted_tree(n.tree());
        let view = r.view();
        let Some(tree) = self.tree_at(window, r, serial) else { return 0 };
        let mut inline = [0u32; 4];
        let mut len = 0;
        let mut overflow = Vec::new();
        for h in handlers(tree, n.idx()).filter(|&h| {
            let h = &tree.handlers[h as usize];
            h.kind == kind && match kind {
                HandlerKind::Key | HandlerKind::KeyUp => chord_matches(tree.str(h.chord), chord),
                HandlerKind::AxAction => tree.str(h.chord) == chord,
                _ => true,
            }
        }) {
            if len < inline.len() {
                inline[len] = h;
                len += 1;
            } else {
                overflow.push(h);
            }
        }
        let generation = self.slots[view as usize].generation;
        let (zoom, own) = self.windows[window].input.placed(fi);
        let at = zoom.undo(event.window_pos);
        let mut ran = 0;
        for h in overflow.into_iter().rev().chain(inline[..len].iter().rev().copied()) {
            if self.slots[view as usize].generation != generation {
                return ran;
            }
            let Some(tree) = self.take_tree(window, r) else { return ran };
            let slot = &mut self.slots[view as usize];
            let mut value = slot.value.take().expect("view value lent out during dispatch");
            node::check_handler_type(tree.handlers[h as usize].expects, ((*value).type_id(), slot.type_name));
            let e = Event { pos: Point { x: at.x - own.x, y: at.y - own.y }, ..*event };
            let prev = self.dispatching.replace((window, view));
            let prev_running = self.running.replace((view, generation));
            let prev_window = self.current_window.replace(window);
            tree.run_handler(h, value.as_mut(), &e, self);
            self.dispatching = prev;
            self.running = prev_running;
            self.current_window = prev_window;
            if self.slots[view as usize].generation == generation {
                self.slots[view as usize].value = Some(value);
                self.put_tree(window, r, tree);
                self.mark_dirty(view);
            }
            ran += 1;
        }
        ran
    }

    fn take_tree(&mut self, window: usize, r: TreeRef) -> Option<Box<Tree>> {
        match r {
            TreeRef::View(v) => self.slots[v as usize].tree.take(),
            TreeRef::Item { items, index, .. } => {
                let list = &mut self.windows[window].item_trees.get_mut(&items)?.items;
                let index = index.get() - 1;
                let pos = list.iter().position(|(i, _)| *i == index)?;
                Some(list.swap_remove(pos).1)
            }
        }
    }

    fn put_tree(&mut self, window: usize, r: TreeRef, tree: Box<Tree>) {
        match r {
            TreeRef::View(v) => self.slots[v as usize].tree = Some(tree),
            TreeRef::Item { items, index, .. } => self.windows[window].item_trees.entry(items).or_default().items.push((index.get() - 1, tree)),
        }
    }

    #[inline(always)]
    pub(crate) fn on_mouse_move(&mut self, window: usize, pos: Point, mods: Mods, dragging: bool) {
        #[cfg(all(feature = "preheat", target_os = "macos"))]
        if !dragging && self.windows[window].preload.is_some() {
            self.preload_event(window, crate::preload::Input::Move(pos));
        }
        if self.mods != mods {
            self.changed_move_mods(mods);
        }
        let w = &mut self.windows[window];
        if !dragging && w.input.nodes.motion == Motion::Deferred {
            w.input.defer_hover(pos);
            return;
        }
        self.active_move(window, pos, mods, dragging);
    }

    #[cold]
    #[inline(never)]
    fn changed_move_mods(&mut self, mods: Mods) {
        self.set_mods(mods);
    }

    #[inline(never)]
    fn active_move(&mut self, window: usize, pos: Point, mods: Mods, dragging: bool) {
        if dragging && self.middle_moved(window, pos, mods) {
            return;
        }
        if dragging && self.indicator_drag(window, pos) {
            self.windows[window].input.move_pointer(Some(pos));
            return;
        }
        let input = &mut self.windows[window].input;
        input.move_pointer(Some(pos));
        if dragging && input.pressed.is_some() && input.pressed == input.focus && self.windows[window].active_field.is_some() {
            self.field_mouse(window, pos, 1, true, true);
            return;
        }
        let input = &mut self.windows[window].input;
        if dragging && let Some(id) = input.dragging {
            input.drag_moved |= input.pressed_at.is_some_and(|at| (pos.x - at.x).hypot(pos.y - at.y) >= DRAG_SLOP);
            if let Some(fi) = input.find(id) {
                let e = Event { window_pos: pos, phase: Phase::Changed, mods, ..Event::default() };
                self.fire(window, fi, HandlerKind::Drag, "", &e);
            }
            let input = &self.windows[window].input;
            if input.dragging.is_some() && input.drag_moved {
                self.drag_targets(window, Some(pos));
            }
            return;
        }
        let moves = self.refresh_hover(window);
        self.indicator_hover(window, pos);
        if moves { self.fire_moved(window, pos, mods); }
    }

    /// Runs the `on_move` of every node under the pointer, innermost first.
    fn fire_moved(&mut self, window: usize, pos: Point, mods: Mods) {
        let input = &self.windows[window].input;
        if input.passive() {
            return;
        }
        let Some(first) = input.under_pointer().position(|(_, n)| self.has_handler(window, &n, HandlerKind::Move)) else {
            return;
        };
        let input = &mut self.windows[window].input;
        let mut path = std::mem::take(&mut input.hover_path);
        path.clear();
        path.extend(input.under_pointer().skip(first).map(|(i, _)| i));
        let e = Event { window_pos: pos, mods, ..Event::default() };
        self.fire(window, path[0], HandlerKind::Move, "", &e);
        for &fi in &path[1..] {
            if self.has_handler(window, &self.windows[window].input.nodes.node_at(fi), HandlerKind::Move) {
                self.fire(window, fi, HandlerKind::Move, "", &e);
            }
        }
        self.windows[window].input.hover_path = path;
    }

    pub(crate) fn on_mouse_exit(&mut self, window: usize) {
        #[cfg(all(feature = "preheat", target_os = "macos"))]
        if self.windows[window].preload.is_some() {
            self.preload_event(window, crate::preload::Input::Leave);
        }
        self.windows[window].input.move_pointer(None);
        self.indicator_leave(window);
        self.update_hover(window);
    }

    /// Recomputes what's under the pointer, fires hover handlers, sets the cursor, and repaints
    /// if hover styles changed. Also runs after every paint, since content can move under a still pointer.
    pub(crate) fn update_hover(&mut self, window: usize) {
        self.refresh_hover(window);
    }

    /// True if the caller still needs to check for move handlers. When no
    /// handler can run, one traversal also suffices to resolve the cursor.
    fn refresh_hover(&mut self, window: usize) -> bool {
        let input = &mut self.windows[window].input;
        if input.passive() {
            input.pending_hover = if input.pointer.is_some() {
                PendingHover::Pointer
            } else {
                input.hovered.clear();
                PendingHover::None
            };
            self.update_cursor(window);
            return false;
        }
        input.materialize_hover();
        let leaf = input.pointer.and_then(|p| input.hover_top(p));
        let top = leaf.map(|(i, _)| i);
        if leaf.map(|(_, id)| id) == input.hovered.first().copied()
            && input.path_from(top).map(|(_, n)| n.id).eq(input.hovered.iter().copied()) {
            self.update_cursor(window);
            return true;
        }
        if let Some(i) = top && let Some(repaint) = input.style_hover(&self.slots, i) {
            self.apply_cursor(window, Cursor::Arrow);
            if repaint { self.request_repaint(window); }
            return false;
        }
        let mut path = std::mem::take(&mut input.hover_path);
        path.clear();
        let mut now = std::mem::take(&mut input.hover_old);
        now.clear();
        let input = &self.windows[window].input;
        let mut cursor = Cursor::Arrow;
        let mut recheck = input.dragging.is_some() || input.drag_entered;
        let mut repaint = false;
        let mut source = None;
        for (i, n) in input.path_from(top) {
            path.push(i);
            now.push(n.id);
            if recheck { continue; }
            let key = n.tree();
            if source.is_none_or(|(k, _)| k != key) { source = Some((key, self.tree_of(window, &n))); }
            if let Some((_, Some(tree))) = source {
                let node = &tree.nodes[n.idx() as usize];
                let extra = node.extra(tree);
                recheck = extra.first_handler != NONE && handlers(tree, n.idx()).any(|h| {
                    matches!(tree.handlers[h as usize].kind, HandlerKind::Move | HandlerKind::Hover)
                });
                if cursor == Cursor::Arrow { cursor = node.style.cursor; }
                repaint |= extra.hover != NONE && !input.hovered.contains(&n.id);
            }
        }
        let old = std::mem::replace(&mut self.windows[window].input.hovered, now);
        let pos = self.windows[window].input.pointer.unwrap_or_default();
        let mods = self.mods;
        let hover_flags = |cx: &Cx, fi: u32| {
            let n = cx.windows[window].input.nodes.node_at(fi);
            cx.tree_of(window, &n).map_or((false, false), |t| {
                let node = &t.nodes[n.idx() as usize];
                (node.extra(t).hover != NONE, t.has_handler(n.idx(), HandlerKind::Hover))
            })
        };
        if recheck {
            for &fi in &path {
                let id = self.windows[window].input.nodes.node_at(fi).id;
                if !old.contains(&id) {
                    let (styled, has_handlers) = hover_flags(self, fi);
                    repaint |= styled;
                    if has_handlers {
                        let e = Event { window_pos: pos, value: 1.0, mods, ..Event::default() };
                        self.fire(window, fi, HandlerKind::Hover, "", &e);
                    }
                }
            }
        }
        for (i, &id) in old.iter().enumerate() {
            let input = &self.windows[window].input;
            let same_depth = input.hovered.get(input.hovered.len().wrapping_sub(old.len() - i)) == Some(&id);
            if same_depth || input.hovered.contains(&id) {
                continue;
            }
            if let Some(fi) = input.find(id) {
                let (styled, has_handlers) = hover_flags(self, fi);
                repaint |= styled;
                if has_handlers {
                    recheck = true;
                    let e = Event { window_pos: pos, value: 0.0, mods, ..Event::default() };
                    self.fire(window, fi, HandlerKind::Hover, "", &e);
                }
            }
        }
        let input = &mut self.windows[window].input;
        input.hover_path = path;
        input.hover_old = old;
        if recheck { self.update_cursor(window); } else { self.apply_cursor(window, cursor); }
        if repaint {
            self.request_repaint(window);
        }
        recheck
    }

    /// Sets the cursor of the node being dragged if it asks for one, so a divider's stays on when
    /// the pointer outruns it, else of the innermost node under the pointer that does, if that's
    /// changed: a re-render can change it with the pointer still. While a drag from outside is over
    /// the window, AppKit's session owns the cursor.
    fn update_cursor(&mut self, window: usize) {
        let input = &self.windows[window].input;
        if input.drag_entered {
            return;
        }
        let cursor = if input.passive() || (input.pointer.is_none() && input.dragging.is_none()) {
            Cursor::Arrow
        } else {
            let dragged = input.dragging.and_then(|id| input.find(id)).map(|i| input.nodes.node_at(i));
            let cursor_of = |n: FrameNode| -> Option<Cursor> {
                let c = self.tree_of(window, &n)?.nodes[n.idx() as usize].style.cursor;
                (c != Cursor::Arrow).then_some(c)
            };
            dragged
                .and_then(cursor_of)
                .or_else(|| input.under_pointer().find_map(|(_, n)| cursor_of(n)))
                .unwrap_or(Cursor::Arrow)
        };
        self.apply_cursor(window, cursor);
    }

    fn apply_cursor(&mut self, window: usize, cursor: Cursor) {
        let w = &mut self.windows[window];
        if w.input.cursor != cursor {
            w.input.cursor = cursor;
            w.input.set_passive(w.input.passive());
            w.platform.set_cursor(cursor);
        } else if w.input.pointer.is_some() {
            w.platform.restore_cursor(cursor);
        }
    }

    /// The tooltip of the innermost node at `p` with one, for AppKit to show. UIKit has no tooltips.
    #[cfg(target_os = "macos")]
    pub(crate) fn tooltip_at(&self, window: usize, p: Point) -> Option<String> {
        let input = &self.windows.get(window)?.input;
        input.hit(p).find_map(|i| {
            let n = input.nodes.node_at(i);
            let tree = self.tree_of(window, &n)?;
            let tip = tree.ax(&tree.nodes[n.idx() as usize]).tooltip;
            (tip.len > 0).then(|| tree.str(tip).to_string())
        })
    }

    pub(crate) fn on_mouse_down(&mut self, window: usize, pos: Point, button: MouseButton, clicks: u32, mods: Mods) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            platform::native::take_first_responder(self.windows[window].platform.view.id());
        }
        self.set_mods(mods);
        self.windows[window].input.move_pointer(Some(pos));
        let control_click = cfg!(not(target_arch = "wasm32")) && mods.ctrl;
        if button == MouseButton::Left && !control_click && self.indicator_press(window, pos) {
            return;
        }
        if button == MouseButton::Right || (button == MouseButton::Left && control_click) {
            let path: Vec<u32> = self.windows[window].input.hit(pos).collect();
            let e = Event { window_pos: pos, mods, clicks, ..Event::default() };
            for fi in path {
                if self.fire(window, fi, HandlerKind::RightClick, "", &e) > 0 {
                    break;
                }
            }
            return;
        }
        #[cfg(all(feature = "preheat", target_os = "macos"))]
        if button == MouseButton::Left && self.windows[window].preload.is_some() {
            self.preload_event(window, crate::preload::Input::Press(pos));
        }
        let input = &mut self.windows[window].input;
        input.pressed_at = Some(pos);
        input.press_mods = mods;
        let input = &self.windows[window].input;
        let path: Vec<u32> = input.hit(pos).collect();
        let nodes: Vec<ResolvedNode> = path.iter().map(|&i| input.nodes.resolve_at(i)).collect();
        let press = Event { window_pos: pos, mods, clicks, ..Event::default() };

        let focus = nodes
            .iter()
            .find(|n| n.tree(self, window).is_some_and(|t| matches!(t.nodes[n.idx as usize].kind(t), Kind::Input { .. })))
            .map(|n| n.id);
        let already = focus.is_some_and(|id| self.windows[window].input.focus == Some(id));
        if focus.is_none() || focuses_on_press(cfg!(target_os = "ios"), already) {
            self.set_focus(window, focus);
        } else {
            let input = &mut self.windows[window].input;
            input.pressed = focus;
            input.press_clicks = clicks;
            self.fire_all(window, &path, HandlerKind::Press, &press);
            return;
        }
        if focus.is_some() {
            self.windows[window].input.pressed = focus;
            self.field_mouse(window, pos, clicks, mods.shift, false);
            self.fire_all(window, &path, HandlerKind::Press, &press);
            return;
        }
        self.fire_all(window, &path, HandlerKind::Press, &press);

        let interactive = |cx: &Cx, n: &ResolvedNode| {
            n.tree(cx, window).is_some_and(|t| t.has_handler(n.idx, HandlerKind::Click)
                || t.has_handler(n.idx, HandlerKind::Drag) || t.nodes[n.idx as usize].extra(t).active != NONE)
        };
        let pressed = nodes.iter().find(|n| interactive(self, n)).map(|n| n.id);
        let drag_target = nodes.iter().position(|n| n.tree(self, window).is_some_and(|t| t.has_handler(n.idx, HandlerKind::Drag)));

        let input = &mut self.windows[window].input;
        input.pressed = pressed;
        input.press_clicks = clicks;
        if let Some(d) = drag_target {
            input.dragging = Some(nodes[d].id);
            let e = Event { window_pos: pos, phase: Phase::Began, mods, clicks, ..Event::default() };
            self.fire(window, path[d], HandlerKind::Drag, "", &e);
            self.focus_changed(window);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if drag_target.is_none()
            && let Some(t) = nodes.iter().position(|n| n.tree(self, window).is_some_and(|t| t.nodes[n.idx as usize].titlebar_drag()))
            && nodes[..t].iter().all(|n| !interactive(self, n) && !n.tree(self, window).is_some_and(|t| t.has_handler(n.idx, HandlerKind::Press)))
        {
            self.windows[window].input.pressed_at = None;
            platform::begin_window_drag(self.windows[window].platform.window.id());
        }
        self.request_repaint(window);
    }

    pub(crate) fn on_middle_down(&mut self, window: usize, pos: Point, mods: Mods) {
        let input = &self.windows[window].input;
        let path: Vec<u32> = input.hit(pos).collect();
        let Some(&fi) = path.iter().find(|&&fi| self.has_handler(window, &input.nodes.node_at(fi), HandlerKind::MiddleDrag)) else { return };
        let id = input.nodes.node_at(fi).id;
        self.set_mods(mods);
        let input = &mut self.windows[window].input;
        input.move_pointer(Some(pos));
        input.middle = Some(id);
        let e = Event { window_pos: pos, phase: Phase::Began, mods, ..Event::default() };
        self.fire(window, fi, HandlerKind::MiddleDrag, "", &e);
        self.request_repaint(window);
    }

    fn middle_moved(&mut self, window: usize, pos: Point, mods: Mods) -> bool {
        let input = &mut self.windows[window].input;
        let Some(id) = input.middle else { return false };
        input.move_pointer(Some(pos));
        if let Some(fi) = input.find(id) {
            let e = Event { window_pos: pos, phase: Phase::Changed, mods, ..Event::default() };
            self.fire(window, fi, HandlerKind::MiddleDrag, "", &e);
        }
        true
    }

    pub(crate) fn on_middle_up(&mut self, window: usize, pos: Point, mods: Mods) {
        let Some(id) = self.windows[window].input.middle.take() else { return };
        self.set_mods(mods);
        if let Some(fi) = self.windows[window].input.find(id) {
            let e = Event { window_pos: pos, phase: Phase::Ended, mods, ..Event::default() };
            self.fire(window, fi, HandlerKind::MiddleDrag, "", &e);
        }
        self.request_repaint(window);
    }

    pub(crate) fn on_mouse_up(&mut self, window: usize, pos: Point, button: MouseButton, mods: Mods) {
        self.set_mods(mods);
        if button != MouseButton::Left {
            return;
        }
        if self.indicator_release(window, pos) {
            return;
        }
        let input = &mut self.windows[window].input;
        let pressed = input.pressed.take();
        let dragging = input.dragging.take();
        let dragged = std::mem::take(&mut input.drag_moved);
        let clicks = input.press_clicks;
        let press = input.press_mods;
        let click_mods = Mods {
            cmd: mods.cmd || press.cmd,
            shift: mods.shift || press.shift,
            alt: mods.alt || press.alt,
            ctrl: mods.ctrl || press.ctrl,
        };
        if dragged {
            let path: Vec<u32> = self.windows[window].input.hit(pos).collect();
            let e = Event { window_pos: pos, mods, ..Event::default() };
            for fi in path {
                if self.fire(window, fi, HandlerKind::Drop, "", &e) > 0 {
                    break;
                }
            }
        }
        if let Some(id) = dragging
            && let Some(fi) = self.windows[window].input.find(id)
        {
            let e = Event { window_pos: pos, phase: Phase::Ended, mods, ..Event::default() };
            self.fire(window, fi, HandlerKind::Drag, "", &e);
        }
        if dragged {
            self.drag_targets(window, None);
        }
        if dragging.is_some() {
            self.focus_changed(window);
        }
        #[cfg(target_os = "ios")]
        {
            let tapped = pressed.filter(|_| !dragged).and_then(|id| {
                let input = &self.windows[window].input;
                input.hit(pos).map(|i| input.nodes.node_at(i)).find(|n| n.id == id)
            });
            if let Some(n) = tapped
                && self.windows[window].input.focus != Some(n.id)
                && self.tree_of(window, &n).is_some_and(|t| matches!(t.nodes[n.idx() as usize].kind(t), Kind::Input { .. }))
            {
                self.set_focus(window, Some(n.id));
                self.field_mouse(window, pos, clicks, click_mods.shift, false);
                self.focus_changed(window);
                self.request_repaint(window);
            }
        }
        if let Some(id) = pressed.filter(|_| !dragged) {
            let input = &self.windows[window].input;
            let target = input.hit(pos).find(|&i| input.nodes.node_at(i).id == id);
            if let Some(fi) = target {
                let e = Event { window_pos: pos, mods: click_mods, clicks, ..Event::default() };
                self.fire(window, fi, HandlerKind::Click, "", &e);
            }
        }
        self.windows[window].input.pressed_at = None;
        self.request_repaint(window);
    }

    /// Runs every handler of `kind` on each of `path`, in order.
    fn fire_all(&mut self, window: usize, path: &[u32], kind: HandlerKind, e: &Event) {
        for &fi in path {
            self.fire(window, fi, kind, "", e);
        }
    }

    /// Where the pointer is in `this_window`, in window points, if it's over the window or a press
    /// that started there is still held.
    pub fn pointer(&self) -> Option<Point> {
        self.windows[self.this_index()?].input.pointer
    }

    /// Where the left button went down in `this_window`, in window points, until it comes up.
    pub fn pressed_at(&self) -> Option<Point> {
        self.windows[self.this_index()?].input.pressed_at
    }

    /// A pinch step (`clicks` 2 for a smart magnify): goes to the innermost node under the
    /// pointer with an `on_pinch`.
    pub(crate) fn on_pinch(&mut self, window: usize, pos: Point, delta: f32, phase: Phase, clicks: u32) {
        let path: Vec<u32> = self.windows[window].input.hit(pos).collect();
        let e = Event { window_pos: pos, value: delta, phase, clicks, ..Event::default() };
        for fi in path {
            if self.fire(window, fi, HandlerKind::Pinch, "", &e) > 0 {
                return;
            }
        }
    }

    /// `native::send` for `view`: runs the `on_change` of the node hosting it, or if that node left
    /// since the send, the ones it had then, unless the view that rendered them has gone too.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn native_sent(&mut self, view: usize, value: f32, text: String, phase: Phase, kept: Vec<platform::native::KeptChange>) {
        let found = self.windows.open().find_map(|w| {
            let id = self.windows[w].native.node_of(view)?;
            let input = &self.windows[w].input;
            self.tree_of(w, &input.nodes.node_at(input.find(id)?))?;
            Some((w, id))
        });
        if let Some((window, id)) = found {
            self.on_window_event(window, platform::PlatformEvent::Native { id, value, text, phase });
            return;
        }
        let e = Event { value, text: &text, phase, ..Event::default() };
        for k in kept {
            self.update_view_raw(k.owner.0, k.owner.1, &mut |v, cx| (k.f)(v, &e, cx));
        }
    }

    /// A native control changed: runs the node's `on_change` with `e.value`, `e.text` and `e.phase`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn on_native(&mut self, window: usize, id: u64, value: f32, text: &str, phase: Phase) {
        if let Some(fi) = self.windows[window].input.find(id) {
            let e = Event { value, text, phase, ..Event::default() };
            self.fire(window, fi, HandlerKind::Change, "", &e);
            self.windows[window].native.user_changed(id, phase == Phase::Ended);
            self.request_frame(window);
        }
    }

    /// Delivers dropped files to the innermost node under `pos` that has an `on_drop`, then tells
    /// the targets the drag is over.
    pub(crate) fn on_drop(&mut self, window: usize, pos: Point, paths: &[PathBuf], mods: Mods) {
        self.set_mods(mods);
        let path: Vec<u32> = self.windows[window].input.hit(pos).collect();
        let e = Event { window_pos: pos, paths: crate::event::Paths(paths), mods, ..Event::default() };
        for fi in path {
            if self.fire(window, fi, HandlerKind::Drop, "", &e) > 0 {
                break;
            }
        }
        self.on_drag_exited(window);
    }

    /// A drag from outside came over the window.
    pub(crate) fn on_drag_entered(&mut self, window: usize, pos: Point, paths: Vec<PathBuf>, mods: Mods) {
        let input = &mut self.windows[window].input;
        input.drag_entered = true;
        input.drag_paths = paths;
        self.focus_changed(window);
        self.on_drag_moved(window, pos, mods);
    }

    /// A drag from outside moved, or sat still and AppKit asked again. It shows hover styles like
    /// the pointer does, so drop targets can light up.
    pub(crate) fn on_drag_moved(&mut self, window: usize, pos: Point, mods: Mods) {
        self.set_mods(mods);
        self.windows[window].input.move_pointer(Some(pos));
        self.update_hover(window);
        self.drag_targets(window, Some(pos));
    }

    /// A drag from outside left the window or ended over it.
    pub(crate) fn on_drag_exited(&mut self, window: usize) {
        let input = &mut self.windows[window].input;
        if !std::mem::take(&mut input.drag_entered) {
            return;
        }
        input.move_pointer(None);
        self.update_hover(window);
        self.drag_targets(window, None);
        self.windows[window].input.drag_paths = Vec::new();
        self.focus_changed(window);
    }

    /// A drag is at `pos`, or gone for None: tells the targets it left, then the ones it's over.
    pub(crate) fn drag_targets(&mut self, window: usize, pos: Option<Point>) {
        let input = &self.windows[window].input;
        let over: Vec<u32> = pos
            .into_iter()
            .flat_map(|p| input.hit(p))
            .filter(|&i| self.has_handler(window, &input.nodes.node_at(i), HandlerKind::DragOver))
            .collect();
        let ids: Vec<u64> = over.iter().map(|&i| input.nodes.node_at(i).id).collect();
        let at = pos.or(input.pointer).unwrap_or_default();
        let input = &mut self.windows[window].input;
        let old = std::mem::replace(&mut input.drag_over, ids.clone());
        let carried = std::mem::take(&mut input.drag_paths);
        let (paths, mods) = (crate::event::Paths(&carried), self.mods);
        for id in old.iter().filter(|id| !ids.contains(id)) {
            if let Some(fi) = self.windows[window].input.find(*id) {
                let e = Event { window_pos: at, phase: Phase::Ended, mods, paths, ..Event::default() };
                self.fire(window, fi, HandlerKind::DragOver, "", &e);
            }
        }
        for (&fi, id) in over.iter().zip(&ids) {
            let phase = if old.contains(id) { Phase::Changed } else { Phase::Began };
            let e = Event { window_pos: at, phase, mods, paths, ..Event::default() };
            self.fire(window, fi, HandlerKind::DragOver, "", &e);
        }
        self.windows[window].input.drag_paths = carried;
    }

    /// Ends the press in progress in `this_window`, because Esc was pressed or it's now an
    /// `NSDraggingSession`, which keeps the mouse-up. Its `on_drag` gets no more events, not even
    /// Ended, no click follows, `pressed_at` goes none, and targets hear Ended when this turn ends.
    /// True if it ended an `on_drag`.
    pub fn cancel_drag(&mut self) -> bool {
        let Some(window) = self.this_index() else { return false };
        let dragging = self.windows[window].input.cancel_press();
        self.drag_left.push(window);
        if dragging {
            self.focus_changed(window);
        }
        self.request_repaint(window);
        dragging
    }

    /// Browser pointer capture was cancelled, e.g. when a touch became a scroll. No mouse-up
    /// follows: drop every grab, including a scroll knob, without clicking or dropping anything.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn web_cancel_pointer(&mut self, window: usize) {
        let Some(w) = self.windows.get_mut(window).filter(|w| !w.closing) else { return };
        let pos = w.input.pointer.unwrap_or_default();
        let dragging = w.input.cancel_press();
        w.input.press_clicks = 0;
        w.input.middle = None;
        self.indicator_release(window, pos);
        self.drag_targets(window, None);
        if dragging {
            self.focus_changed(window);
        }
        self.on_mouse_exit(window);
        self.request_repaint(window);
    }

    /// A touch over an `on_drag` belongs to that handler rather than the browser's scroll gesture.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn web_drag_at(&self, window: usize, pos: Point) -> bool {
        let Some(w) = self.windows.get(window).filter(|w| !w.closing) else { return false };
        w.input.hit(pos).any(|i| self.has_handler(window, &w.input.nodes.node_at(i), HandlerKind::Drag))
    }

    /// The `NSEvent` being handled, for AppKit calls that need one such as
    /// `beginDraggingSessionWithItems:event:source:`. Null if this isn't running inside one.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn current_event(&self) -> *mut std::ffi::c_void {
        platform::current_event()
    }

    /// Routes a key press: innermost focused node outward, stopping at the first node with a
    /// matching `on_key` unless its handler calls `cx.propagate()`. If none took it, the same again
    /// for `on_any_key`, then Tab and Shift-Tab move focus between inputs and Return presses the
    /// window's `native::default_button`. With nothing focused, the root gets it. Returns true if a handler or the focus move took it.
    /// `repeat` is the system's auto-repeat of a key already down.
    pub(crate) fn on_key(&mut self, window: usize, key: &str, text: &str, mods: Mods, repeat: bool) -> bool {
        let chord = chord_string(key, mods);
        let path = self.windows[window].input.key_path();
        if path.is_empty() {
            return false;
        }
        self.set_mods(mods);
        if chord == "enter" && !repeat && self.windows[window].input.focus.is_some_and(|id| self.commit_field(window, id, true)) {
            return true;
        }
        press(&mut self.held_keys, window, key, &chord, repeat);
        let e = Event { text, key: &chord, mods, repeat, ..Event::default() };
        for &fi in &path {
            self.propagate = false;
            if self.fire(window, fi, HandlerKind::Key, &chord, &e) > 0 && !self.propagate {
                return true;
            }
        }
        let e = Event { key, ..e };
        for &fi in &path {
            self.propagate = false;
            if self.fire(window, fi, HandlerKind::AnyKey, "", &e) > 0 && !self.propagate {
                return true;
            }
        }
        match chord.as_str() {
            "tab" => self.traverse(window, 1),
            "shift-tab" => self.traverse(window, -1),
            #[cfg(not(target_arch = "wasm32"))]
            "enter" => !repeat && self.windows[window].native.press_default(),
            _ => false,
        }
    }

    /// Routes a key coming up like `on_key` routes a press, to `on_key_up` handlers matching the
    /// chord the key went down with. A key that didn't go down here (a text field ate it, the menu
    /// bar took it, another app had it) is dropped. Returns true if a handler took it.
    pub(crate) fn on_key_up(&mut self, window: usize, key: &str, text: &str, mods: Mods) -> bool {
        self.set_mods(mods);
        let Some(chord) = release(&mut self.held_keys, window, key) else { return false };
        self.fire_key_up(window, &chord, text, mods)
    }

    /// Whether `key` went down in `window` and hasn't come up.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn is_held(&self, window: usize, key: &str) -> bool {
        self.held_keys.iter().any(|h| h.window == window && h.key == key)
    }

    /// Sends `on_key_up` for every key still down in `window`, as it stops being the key window:
    /// the key comes up elsewhere, where this app never hears it.
    pub(crate) fn release_held_keys(&mut self, window: usize) {
        while let Some(i) = self.held_keys.iter().position(|h| h.window == window) {
            let held = self.held_keys.remove(i);
            let mods = self.mods;
            self.fire_key_up(window, &held.chord, "", mods);
        }
    }

    fn fire_key_up(&mut self, window: usize, chord: &str, text: &str, mods: Mods) -> bool {
        let path = self.windows[window].input.key_path();
        let e = Event { text, key: chord, mods, ..Event::default() };
        for &fi in &path {
            self.propagate = false;
            if self.fire(window, fi, HandlerKind::KeyUp, chord, &e) > 0 && !self.propagate {
                return true;
            }
        }
        false
    }

    /// Whether `chord` pressed now would reach an `on_key` for it in `window`: on the focused node
    /// or one of its ancestors, or on the root with nothing focused. `on_any_key` doesn't count,
    /// since it takes whatever's left. The Edit menu asks, to stand aside for the app's ⌘A.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn binds_key(&self, window: usize, chord: &str) -> bool {
        let Some(w) = self.windows.get(window) else { return false };
        let input = &w.input;
        input.key_path().iter().any(|&fi| {
            let n = input.nodes.node_at(fi);
            self.tree_of(window, &n).is_some_and(|tree| {
                handlers(tree, n.idx()).any(|h| {
                    let h = &tree.handlers[h as usize];
                    h.kind == HandlerKind::Key && chord_matches(tree.str(h.chord), chord)
                })
            })
        })
    }

    pub(crate) fn set_focus(&mut self, window: usize, focus: Option<u64>) {
        let w = &mut self.windows[window];
        let focus = focus.or(w.input.default_focus);
        if w.input.focus == focus {
            return;
        }
        if w.select_on_focus.map(|(id, _)| id) != focus {
            w.select_on_focus = None;
        }
        if w.active_field.is_some_and(|id| Some(id) != focus) {
            self.deactivate_field(window);
        }
        self.windows[window].input.focus = focus;
        if let Some(id) = focus
            && self.windows[window].fields.contains_key(&id)
            && self.windows[window].input.find(id).is_some()
        {
            self.activate_field(window, id);
        }
        self.focus_changed(window);
        self.request_repaint(window);
    }

    /// Tells the nodes whose focus changed since they were last told: `on_blur` on the one that had
    /// it (after committing it, if it's an edited input), `on_focus` on the one that has it. A node
    /// that isn't in the tree yet is told after the frame that paints it, and one whose view is
    /// running a handler is told at the end of that turn. Runs where nothing is lent out: at the
    /// end of a turn and after a frame's paint.
    pub(crate) fn announce_focus(&mut self, window: usize) {
        for _ in 0..4 {
            let input = &self.windows[window].input;
            if input.focus == input.told_focus {
                return;
            }
            if let Some(old) = input.told_focus {
                match input.find(old) {
                    Some(fi) if self.view_is_lent(window, fi) => return,
                    Some(fi) => {
                        self.commit_field(window, old, false);
                        self.fire(window, fi, HandlerKind::Blur, "", &Event::default());
                    }
                    None => {}
                }
                self.windows[window].input.told_focus = None;
                continue;
            }
            let Some(id) = input.focus else { return };
            let Some(fi) = input.find(id) else { return };
            if self.view_is_lent(window, fi) {
                return;
            }
            self.windows[window].input.told_focus = Some(id);
            #[cfg(target_os = "macos")]
            crate::a11y::focus_moved(window, id);
            self.fire(window, fi, HandlerKind::Focus, "", &Event::default());
        }
    }

    /// Whether the view that built frame node `fi` is running a handler or render right now, so
    /// firing one of its nodes' handlers would have to wait.
    fn view_is_lent(&self, window: usize, fi: u32) -> bool {
        let nodes = &self.windows[window].input.nodes;
        let n = nodes.node_at(fi);
        let view = nodes.painted_tree(n.tree()).0.view();
        self.slots[view as usize].value.is_none()
    }

    /// Moves keyboard focus in `this_window` to the node with `.key(key)`, e.g. `cx.focus("search")`.
    /// A text field's text gets selected; any other node just takes the keys. The node can appear
    /// later, in the same handler or in the next frame.
    pub fn focus(&mut self, key: &str) {
        let Some(window) = self.this_index() else { return };
        self.focus_id(window, node::key_hash(key), None);
    }

    /// Moves keyboard focus like `cx.focus`, with the byte range `range` of a Coffee text field's
    /// text selected instead of all of it. The range is clamped into the text and onto a character
    /// boundary. A native AppKit or UIKit field still selects all of its text; any other node just
    /// takes the keys.
    pub fn focus_range(&mut self, key: &str, range: std::ops::Range<usize>) {
        let Some(window) = self.this_index() else { return };
        self.focus_id(window, node::key_hash(key), Some((range.start, range.end)));
    }

    pub(crate) fn focus_id(&mut self, window: usize, id: u64, range: Option<(usize, usize)>) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.windows[window].native.focus_field(id) {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        platform::native::take_first_responder(self.windows[window].platform.view.id());
        if self.windows[window].active_field == Some(id) {
            self.deactivate_field(window);
        }
        let w = &mut self.windows[window];
        if w.input.focus == Some(id) {
            w.input.focus = None;
        }
        w.select_on_focus = Some((id, range));
        self.set_focus(window, Some(id));
    }

    /// Moves keyboard focus in `this_window` to the next input in paint order, as Tab does: the
    /// one it leaves commits if it was edited, the one it reaches has its text selected. An input
    /// that ignores the pointer (`passthrough`) or is clipped away is skipped, and after the last
    /// focus wraps to the first. With nothing focused it takes the first.
    pub fn focus_next(&mut self) {
        if let Some(window) = self.this_index() {
            self.traverse(window, 1);
        }
    }

    /// Like `focus_next`, backwards, as Shift-Tab does; with nothing focused it takes the last.
    pub fn focus_previous(&mut self) {
        if let Some(window) = self.this_index() {
            self.traverse(window, -1);
        }
    }

    /// Focuses the input `step` places on from the focused one among those a click could reach and
    /// that show somewhere, wrapping. False if the window has none.
    fn traverse(&mut self, window: usize, step: isize) -> bool {
        let input = &self.windows[window].input;
        let reachable = |n: &&FrameNode| {
            n.hit() != Hit::Pass && !n.rect.intersect(input.nodes.clip(n)).is_empty() && self.tree_of(window, n).is_some_and(|t| matches!(t.nodes[n.idx() as usize].kind(t), Kind::Input { .. }))
        };
        let order: Vec<u64> = input.nodes.direct().iter().filter(reachable).map(|n| n.id).collect();
        let Some(last) = order.len().checked_sub(1) else { return false };
        let at = input.focus.and_then(|f| order.iter().position(|&id| id == f));
        let next = match at {
            Some(i) => (i as isize + step).rem_euclid(order.len() as isize) as usize,
            None if step > 0 => 0,
            None => last,
        };
        self.focus_id(window, order[next], None);
        true
    }

    /// Makes the node with `.key(key)` where keyboard focus goes in `this_window` whenever it would
    /// otherwise clear: at a click on anything that isn't an input, after `cx.blur()`, and while
    /// the focused node is out of the tree. Takes focus now if nothing has it. For a main view that
    /// should have the keys whenever no field does, like a photo grid or a document.
    pub fn default_focus(&mut self, key: &str) {
        let Some(window) = self.this_index() else { return };
        let id = node::key_hash(key);
        self.windows[window].input.default_focus = Some(id);
        if self.windows[window].input.focus.is_none() {
            self.set_focus(window, Some(id));
        }
    }

    /// Clears keyboard focus in `this_window`, so keys go to its root again, or to the node
    /// `cx.default_focus` names.
    pub fn blur(&mut self) {
        if let Some(window) = self.this_index() {
            self.set_focus(window, None);
        }
    }

    /// From inside an `on_key` handler: let outer nodes' handlers see this key too.
    pub fn propagate(&mut self) {
        self.propagate = true;
    }
}

/// A key that went down in a window and hasn't come up: `on_key_up` matches the chord it went down
/// with, whatever modifiers are held when it comes up.
pub(crate) struct HeldKey {
    pub window: usize,
    /// The bare key, as the platform names it.
    key: String,
    chord: String,
}

/// Notes that `key` went down in `window` with `chord`. An auto-repeat of a key already noted keeps
/// the chord it went down with; the table's capacity is kept, so a press allocates only for the
/// strings.
fn press(held: &mut Vec<HeldKey>, window: usize, key: &str, chord: &str, repeat: bool) {
    match held.iter_mut().find(|h| h.window == window && h.key == key) {
        Some(_) if repeat => {}
        Some(h) => chord.clone_into(&mut h.chord),
        None => held.push(HeldKey { window, key: key.to_string(), chord: chord.to_string() }),
    }
}

/// Notes that `key` came up in `window`: the chord it went down with, or none if it didn't go down
/// there.
fn release(held: &mut Vec<HeldKey>, window: usize, key: &str) -> Option<String> {
    let i = held.iter().position(|h| h.window == window && h.key == key)?;
    Some(held.swap_remove(i).chord)
}

/// A node's handler indices, newest first.
pub(crate) fn handlers(tree: &Tree, idx: u32) -> impl Iterator<Item = u32> + '_ {
    let first = tree.nodes[idx as usize].extra(tree).first_handler;
    std::iter::successors((first != NONE).then_some(first), |&h| Some(tree.handlers[h as usize].next).filter(|&h| h != NONE))
}

/// What a key's `characters` type: nothing for arrows and function keys (private-use code points)
/// and for enter, escape, backspace and control-letters (control characters).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn typed_text(chars: String) -> String {
    if chars.chars().any(|c| c.is_control() || ('\u{f700}'..='\u{f8ff}').contains(&c)) { String::new() } else { chars }
}

/// The canonical chord for a key press: modifiers in the order ctrl, alt, shift, cmd, then the key.
pub(crate) fn chord_string(key: &str, mods: Mods) -> String {
    let mut s = String::new();
    for (on, name) in [(mods.ctrl, "ctrl-"), (mods.alt, "alt-"), (mods.shift, "shift-"), (mods.cmd, "cmd-")] {
        if on {
            s.push_str(name);
        }
    }
    s.push_str(key);
    s
}

/// True if a user-written chord ("shift-cmd-o", "cmd--", "escape") names the canonical `pressed` chord.
pub(crate) fn chord_matches(written: &str, pressed: &str) -> bool {
    let parse = |c: &str| -> (Mods, String) {
        let (mods, key) = split_chord(c);
        let mut m = Mods::default();
        for part in mods.split('-') {
            match part {
                "cmd" => m.cmd = true,
                "shift" => m.shift = true,
                "alt" | "opt" | "option" => m.alt = true,
                "ctrl" => m.ctrl = true,
                _ => {}
            }
        }
        (m, key.to_lowercase())
    };
    parse(written) == parse(pressed)
}

/// Key names a chord can end with besides a single character, as `platform::key_name` reports them.
const KEY_NAMES: [&str; 28] = [
    "enter", "tab", "space", "backspace", "delete", "escape", "left", "right", "up", "down", "home", "end", "pageup",
    "pagedown", "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12", "-", "+",
];

/// A chord's modifiers and key: "shift-cmd-o" is ("shift-cmd", "o"), and the minus key is
/// written "cmd--" or, alone, "-".
pub(crate) fn split_chord(chord: &str) -> (&str, &str) {
    if chord == "-" {
        return ("", "-");
    }
    match chord.strip_suffix("--") {
        Some(rest) => (rest, "-"),
        None => chord.rsplit_once('-').unwrap_or(("", chord)),
    }
}

/// Why a user-written chord can never match a key press, with the fix; `Ok` if it can.
pub(crate) fn check_chord(chord: &str) -> Result<(), String> {
    let (mods, key) = split_chord(chord);
    let names = format!("modifiers are cmd, shift, alt (or opt), ctrl; keys are a single character or one of {}", KEY_NAMES.join(", "));
    let suggest = |w: &str| match w {
        "esc" => Some("escape"),
        "return" | "ret" => Some("enter"),
        "del" | "bksp" => Some("backspace (delete is forward delete)"),
        "pgup" => Some("pageup"),
        "pgdn" | "pgdown" => Some("pagedown"),
        "spacebar" => Some("space"),
        "leftarrow" | "arrowleft" => Some("left"),
        "rightarrow" | "arrowright" => Some("right"),
        "uparrow" | "arrowup" => Some("up"),
        "downarrow" | "arrowdown" => Some("down"),
        "command" | "meta" | "super" => Some("cmd"),
        "option" => Some("alt"),
        "control" => Some("ctrl"),
        _ => None,
    };
    let fail = |w: &str, what: &str| {
        let hint = suggest(w).map(|s| format!("did you mean {s}? ")).unwrap_or_default();
        Err(format!("\"{chord}\" has an unknown {what} \"{w}\"\n  = help: {hint}{names}"))
    };
    for m in mods.split('-').filter(|m| !m.is_empty()) {
        if !matches!(m, "cmd" | "shift" | "alt" | "opt" | "ctrl") {
            return fail(m, "modifier");
        }
    }
    let key = key.to_lowercase();
    if key.chars().count() != 1 && !KEY_NAMES.contains(&key.as_str()) {
        return fail(&key, "key");
    }
    Ok(())
}

/// Whether a press on an input that doesn't have focus yet takes the keyboard at once. On macOS it
/// does. On iOS it waits for the lift (`on_mouse_up`): a press that travels becomes a scroll, and its
/// `MouseUp` comes at `AWAY`, so a finger scrolling past a field never brings the keyboard up.
fn focuses_on_press(ios: bool, already_focused: bool) -> bool {
    already_focused || !ios
}
