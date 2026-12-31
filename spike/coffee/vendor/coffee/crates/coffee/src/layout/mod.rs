//! Layout: flexbox plus absolute positioning over the node arena, for exactly Coffee's `Style`.
//!
//! One pass per window. Every node is arranged once; a node is measured only when its size
//! depends on its content, and measurements are remembered per node for the pass, so nested
//! content-sized boxes stay linear. An embedded view asked exactly what it was asked last pass,
//! with nothing it reads changed, answers from its record instead (`Kept`). Text, inputs,
//! symbols, and native controls are measured through a callback, so this module never touches
//! CoreText or AppKit.

mod items;

use crate::app::Slot;
use crate::geom::{Rect, Size};
use crate::node::{Collection, ImageSrc, Kind, Tree, NONE};
use crate::style::{Align, Dir, Insets4, Justify, Len, Overflow, Position, Style};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

const INF: f32 = f32::INFINITY;
/// Float slack when deciding whether one more item still fits on a line.
const EPS: f32 = 1e-3;
/// Measurements remembered per node per pass. Text needs two: max-content and its final width.
/// A box among boxes of the other direction is asked for up to four sizes a pass; with fewer,
/// the one evicted would be asked for again and its whole subtree redone, making nesting quadratic.
const MEMO_SLOTS: usize = 4;
/// Subtree bounds of what paint must always walk (`Tree::bounds`): it meets every clip.
const EVERYWHERE: Rect = Rect::new(-1e30, -1e30, 2e30, 2e30);
/// "No value" in a memo key: a NaN bit pattern that arithmetic never produces.
const NO: u32 = u32::MAX;
/// `Kept::at` while a view is laid out for real this pass rather than answered from its record.
const LIVE: u32 = u32::MAX;
/// Measurements a window's layouts may make while reusing earlier ones, before one reuses
/// nothing, when its last such layout made fewer.
const MIN_BUDGET: u32 = 1024;

thread_local! {
    /// Bumped when a node's measurement can come out differently with nothing in its tree
    /// changed. Layout runs on the main thread, and so does everything that bumps it.
    static MEASURES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}
/// Source of `Tree::laid` stamps: every layout pass that writes a tree gets a new one.
static STAMPS: AtomicU64 = AtomicU64::new(1);

/// Something every measurement may depend on changed: fonts landed or unloaded, a window's
/// backing scale changed, lengths started rounding. No layout reuses an earlier answer after it.
pub(crate) fn measures_changed() {
    MEASURES.set(MEASURES.get().wrapping_add(1));
}

pub(crate) fn measure_epoch() -> u32 {
    MEASURES.get()
}

/// Measures a Text, Input, symbol, or native node: the tree, the node, and the widest its
/// content may be (`f32::INFINITY` = unbounded). Returns the content size in points.
pub(crate) type Measure<'a> = &'a mut dyn FnMut(&Tree, u32, f32) -> Size;

/// Scratch that layout reuses across frames, so steady-state layout doesn't allocate. Cx holds one.
#[derive(Default)]
pub(crate) struct LayoutEngine {
    /// Per window: transition targets to observe before deciding whether to lay out this frame.
    pub(crate) fresh_transitions: bool,
    /// Bumped by every layout call. Memo entries and tree bases stamped with an older pass are stale.
    pass: u32,
    memo: Vec<Memo>,
    /// Symbol metrics depend on the name, point size and weight, not the available width.
    symbol_memo: [SymbolMemo; 4],
    memo_len: usize,
    /// Last whole, self-contained window to own the memo at base zero. Subtree passes evict it.
    memo_root: u64,
    /// Lazily compiled on the first width-only root miss, not on first layout.
    widths: Option<Box<widths::WidthProgram>>,
    /// Remember structural rejection as well: unsupported trees shouldn't keep compiling.
    widths_tried: bool,
    /// One streaming scroller and one width-only text pane per window. Like
    /// memo_root these are valid only for the exact output that made them.
    tail: ScrollTail,
    spans: SpanColumn,
    /// Outermost changed views, or (for a self-contained root) rigid rows to patch.
    changed: Vec<u32>,
    prior: Vec<(u32, Rect, Rect, Size)>,
    /// Only measurements actually memoized this pass, indexed by current-pass `Memo` slots.
    answers: Vec<MemoAnswer>,
    /// A stack of flex items: each container pushes its children, lays them out, and truncates.
    items: Vec<Item>,
    /// Masonry packings, kept across frames and recomputed only when their inputs change.
    packs: Vec<items::Pack>,
    /// Measure-callback calls during the last layout call.
    pub(crate) measured: u32,
    /// Per slot id: what that view's tree was asked by the tree embedding it, and answered.
    entered: Vec<Kept>,
    /// Only mounted views need the placement snapshot, not roots or model slots.
    placements: Vec<Placement>,
    /// Views whose first question this pass was answered from their record.
    replayed: Vec<u32>,
    /// Views in `replayed` with calls left to replay that haven't switched to live layout.
    pending_replays: usize,
    /// `MEASURES` when this pass began.
    epoch: u32,
    /// This pass may answer from records.
    reuse: bool,
    /// Questions answered from records this pass.
    pub(crate) reused: u32,
    /// Measurements by the window's last layout that reused nothing, and by its layouts since.
    full: u32,
    since: u32,
}

/// A question a view's tree is asked by the tree embedding it: its size under a `Want`, or to
/// be placed at a rect.
#[derive(Clone, Copy)]
enum Ask {
    Measure(Want),
    Arrange(Rect),
    /// A window root fills the window via root(), not an embedded arrange.
    Root(Rect),
}

/// An answer: the size, or the bounds of the placed root.
#[derive(Clone, Copy)]
enum Answer {
    Size(Sized),
    Bounds(Rect),
}

impl Answer {
    fn same(self, other: Self) -> bool {
        match (self, other) {
            (Self::Size(a), Self::Size(b)) => {
                a.size.map(f32::to_bits) == b.size.map(f32::to_bits) && a.slack.map(f32::to_bits) == b.slack.map(f32::to_bits)
            }
            (Self::Bounds(a), Self::Bounds(b)) => same_rect(a, b),
            _ => false,
        }
    }
}

/// `style_of` also reads the mounted root directly, *outside* its calls. Include the
/// grower's initial padding/border basis, and the stack and absolute placement inputs.
#[derive(Default, PartialEq, Eq)]
struct Placement {
    lengths: [u64; 6],
    margin: [u32; 4],
    inset: [Option<u32>; 4],
    flex: [u32; 5],
    align: Option<Align>,
    position: Position,
    center: u8,
}

impl Placement {
    fn of(s: &Style) -> Self {
        Self {
            lengths: [s.w, s.h, s.min_w, s.min_h, s.max_w, s.max_h].map(|l| match l {
                Len::Auto => 0,
                Len::Px(v) => (1 << 32) | v.to_bits() as u64,
                Len::Frac(v) => (2 << 32) | v.to_bits() as u64,
            }),
            margin: s.margin.map(f32::to_bits),
            inset: std::array::from_fn(|i| s.inset.get(i).map(f32::to_bits)),
            flex: [s.grow, s.shrink, s.aspect, pad_border(s, 0), pad_border(s, 1)].map(f32::to_bits),
            align: s.align_self,
            position: s.position,
            center: s.flags & (Style::CENTER_X | Style::CENTER_Y),
        }
    }
}

/// Questions in the last pass that laid out a view, in order. A self-contained view
/// can replay directly. A tree with dependencies can only skip layout when the entire
/// embedding tree has been certified, including every changed boundary's answers.
#[derive(Default)]
struct Kept {
    /// Last pass to allocate memo slots for this tree, and the first such slot.
    region: (u32, u32),
    serial: u32,
    content: (u64, usize, u32, u32),
    laid: u64,
    epoch: u32,
    /// The tree is `reusable`; None until a question asks.
    ok: Option<bool>,
    calls: Vec<(Ask, Answer)>,
    /// Unique (parent slot, placeholder node), or None for a window root or shared mount.
    mount: Option<(u32, u32)>,
    /// One-based so an unmounted slot needs no separate tag.
    placement: Option<std::num::NonZeroUsize>,
    visited: u32,
    /// The pass that last asked it, and how many questions that pass answered from `calls`
    /// (`LIVE` once it laid the tree out for real).
    pass: u32,
    at: u32,
}

impl Ask {
    fn same(&self, other: &Ask) -> bool {
        let b = |v: f32| v.to_bits();
        let o = |v: Option<f32>| v.map(f32::to_bits);
        let r = |r: &Rect| [b(r.x), b(r.y), b(r.w), b(r.h)];
        match (self, other) {
            (Ask::Measure(a), Ask::Measure(c)) => {
                a.force.map(o) == c.force.map(o) && a.avail.map(b) == c.avail.map(b) && a.parent.map(o) == c.parent.map(o)
            }
            (Ask::Arrange(a), Ask::Arrange(c)) | (Ask::Root(a), Ask::Root(c)) => r(a) == r(c),
            _ => false,
        }
    }
}

/// Whether the tree's *local* inputs are stable under `measures_changed`. Dependencies
/// in `embedded` must be checked separately. Not a native view (its fitting size can
/// change unannounced), an image measured from a file, or a masonry with aspect
/// ratios (its packing reads the view's value and is kept in the engine).
fn reusable(t: &Tree) -> bool {
    !t.has_transitions && t.kinds.iter().all(|&kind| match kind {
        Kind::View { .. } => !t.embedded.is_empty(),
        Kind::Native(_) | Kind::Image(ImageSrc::Path(_)) => false,
        Kind::Items { layout: Collection::Masonry { aspect, .. }, .. } => !t.has_aspect(aspect),
        _ => true,
    })
}

impl LayoutEngine {
    fn begin(&mut self, slots: usize) {
        self.pass = self.pass.wrapping_add(1);
        if self.pass == 0 {
            self.pass = 1;
            self.memo.iter_mut().for_each(|m| m.pass = 0);
            self.symbol_memo = Default::default();
            self.entered.iter_mut().for_each(|k| (k.region.0, k.pass, k.visited) = (0, 0, 0));
        }
        if self.entered.len() < slots {
            if self.entered.capacity() == 0 { self.entered.reserve_exact(slots); }
            self.entered.resize_with(slots, Kept::default);
        }
        self.memo_len = 0;
        self.answers.clear();
        self.measured = 0;
        self.items.clear();
        self.replayed.clear();
        self.pending_replays = 0;
        self.epoch = MEASURES.get();
        self.reused = 0;
    }

    #[cold]
    fn grow_memo(&mut self, needed: usize) {
        if self.memo.capacity() == 0 {
            let slots = Box::<[Memo]>::new_zeroed_slice(needed);
            // SAFETY: Memo contains only integers, bools and floats and its
            // default is all zeroes (in particular, pass zero is invalid).
            self.memo = unsafe { slots.assume_init() }.into_vec();
        } else {
            self.memo.resize(needed, Memo::default());
        }
    }

    /// Follow the sparse view edges, not the nodes. Each edge must have been asked by
    /// this parent in the same prior window pass. This rejects shared mounts, cycles,
    /// lent trees, stale generations and records overwritten by a subtree or window.
    fn inspect(&mut self, slots: &[Slot], edge: (u32, u32), mount: (u32, u32), previous: u32, inside_dirty: bool) -> bool {
        let (id, generation) = edge;
        let Some(slot) = slots.get(id as usize) else { return false };
        let Some(t) = slot.tree.as_deref() else { return false };
        let k = &mut self.entered[id as usize];
        if slot.generation != generation || k.pass != previous || k.visited == self.pass || k.mount != Some(mount)
            || k.epoch != self.epoch || k.ok != Some(true) || k.calls.is_empty() || t.root as usize >= t.nodes.len()
        { return false; }
        k.visited = self.pass;
        let dirty = t.laid != k.laid || t.layout_content() != k.content;
        if dirty && (t.laid != 0 || !reusable(t)) { return false; }
        if !inside_dirty {
            if dirty {
                let Some(i) = k.placement else { return false };
                if Placement::of(&t.nodes[t.root as usize].style) != self.placements[i.get() - 1] { return false; }
                self.changed.push(id);
            } else {
                k.pass = self.pass;
                self.reused += k.calls.len() as u32;
            }
        }
        t.embedded.iter().all(|&(node, child, gen_id, _)| self.inspect(slots, (child, gen_id), (id, node), previous, inside_dirty || dirty))
    }

    /// Whether the next `layout_window_for` lays out every view for real, reusing nothing: when no
    /// view has a record to reuse, or the layouts since the last fresh one measured as much as it
    /// did (they stamp text with its number, `text::window_layout`, so text their re-rendered
    /// views no longer show stays cached until a fresh one, and this bounds it).
    pub(crate) fn fresh(&self) -> bool {
        self.since >= self.full.max(MIN_BUDGET) || !self.entered.iter().any(|k| k.ok == Some(true) && !k.calls.is_empty())
    }
}

/// Lays out the window whose root view is slot `root`, at `size` points. Every node reachable
/// from the root, through embedded views, gets its border box in its tree's `rects` (window
/// coordinates, before scrolling), and scroll containers get `scroll_size`.
pub(crate) fn layout_window_for(window: Option<usize>, slots: &mut [Slot], root: u32, size: Size, engine: &mut LayoutEngine, measure: Measure) {
    let fresh = engine.fresh();
    engine.begin(slots.len());
    engine.reuse = !fresh;
    if let Some(generation) = slots.get(root as usize).map(|s| s.generation) {
        let mut pass = Pass { eng: &mut *engine, slots, measure };
        let rect = Rect::new(0.0, 0.0, size.w, size.h);
        let pending = pass.slots[root as usize].tree.as_deref().is_some_and(|t| t.pending_layout().is_some());
        if pending && pass.patch_root(root, rect, window.is_some()) { return; }
        let mut layout = || {
            if (pending || !pass.patch_root(root, rect, window.is_some())) && !pass.patch_views(root, rect) {
                pass.ask(root, generation, None, Ask::Root(rect));
            }
            pass.settle();
        };
        if let Some(window) = window {
            crate::text::window_layout(window, fresh, layout);
        } else {
            layout();
        }
    }
    if fresh {
        (engine.full, engine.since) = (engine.measured, 0);
    } else {
        engine.since = engine.since.saturating_add(engine.measured);
    }
}

/// Lays out `tree` (for example one list or masonry item's nodes) with `root` placed in `rect`
/// the way a window root fills the window. `owner` is the slot of the view whose value the
/// tree's closures expect, for masonry aspect functions inside it.
pub(crate) fn layout_subtree(
    slots: &mut [Slot],
    owner: u32,
    tree: &mut Tree,
    root: u32,
    rect: Rect,
    engine: &mut LayoutEngine,
    measure: Measure,
) {
    if root == 0 && tree.nodes.len() == 1 && tree.text_nodes == 1 && !tree.has_effects {
        let n = &tree.nodes[0];
        let s = &n.style;
        if n.first_child == NONE && matches!(n.kind(tree), Kind::Text(_))
            && matches!(s.overflow, Overflow::Visible | Overflow::Clip)
            && matches!(s.align_self, None | Some(Align::Stretch)) && s.aspect == 0.0
            && s.margin == [0.0; 4] && matches!((s.w, s.h, s.min_w, s.min_h, s.max_w, s.max_h),
                (Len::Auto, Len::Auto, Len::Auto, Len::Auto, Len::Auto, Len::Auto))
        {
            tree.rects.resize(1, Rect::default());
            tree.bounds.resize(1, Rect::default());
            tree.scroll_size.clear();
            tree.holds_effects = false;
            tree.laid_out(STAMPS.fetch_add(1, Relaxed), measure_epoch());
            place_leaf(tree, 0, Rect::new(rect.x + 0.0, rect.y + 0.0, rect.w.max(0.0), rect.h.max(0.0)));
            return;
        }
    }
    engine.begin(slots.len());
    engine.reuse = true;
    if root as usize >= tree.nodes.len() {
        return;
    }
    let mut pass = Pass { eng: engine, slots, measure };
    let base = pass.enter(None, tree);
    pass.root(tree, base, owner, root, rect);
    if tree.has_effects { effect_bounds(tree); }
    pass.settle();
}

/// A single image or solid stretched in both directions is already arranged: the root
/// stack forces both axes, so it neither measures the source nor rounds the cell.
#[cfg(target_os = "macos")]
pub(crate) fn layout_tile(t: &mut Tree, cell: Rect) -> bool {
    if t.nodes.len() != 1 || t.root != 0 || t.has_effects { return false; }
    let n = &t.nodes[0];
    let s = &n.style;
    if !matches!(n.kind(t), Kind::Box | Kind::Image(ImageSrc::Path(_) | ImageSrc::Bytes(_) | ImageSrc::Pixels(_)))
        || n.first_child != NONE || s.align_self.is_some() || s.margin != [0.0; 4] || s.aspect != 0.0
        || s.overflow != Overflow::Visible || !matches!(s.w, Len::Auto | Len::Frac(1.0))
        || !matches!(s.h, Len::Auto | Len::Frac(1.0))
        || [s.min_w, s.max_w, s.min_h, s.max_h] != [Len::Auto; 4]
        || !(cell.w > 0.0 && cell.h > 0.0 && cell.w < 1e30)
    { return false; }
    let rect = cell.offset(0.0, 0.0);
    t.rects.clear();
    t.rects.push(rect);
    t.bounds.clear();
    t.bounds.push(rect);
    t.scroll_size.clear();
    t.holds_effects = false;
    t.laid_out(STAMPS.fetch_add(1, Relaxed), measure_epoch());
    true
}

/// One measurement: a border-box size per axis, and how much of it is scrollable content that a
/// parent may squeeze away before anything else shrinks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sized {
    size: [f32; 2],
    slack: [f32; 2],
}

/// What a parent asks of a child, per axis (0 = x, 1 = y).
#[derive(Clone, Copy, Debug)]
struct Want {
    /// Border-box size the parent has decided, if it has.
    force: [Option<f32>; 2],
    /// Room for the border box when not forced. INF = unbounded.
    avail: [f32; 2],
    /// The parent's content box, for fractions. None = not decided yet.
    parent: [Option<f32>; 2],
}

/// What a container knows about its own content box while it lays out its children.
#[derive(Clone, Copy, Debug)]
struct Frame {
    /// Content-box size per axis, if decided.
    inner: [Option<f32>; 2],
    /// Room for the content box per axis when not decided.
    avail: [f32; 2],
    /// The container's own min and max size, in content-box terms.
    min: [f32; 2],
    max: [f32; 2],
    /// Top-left of the content box when arranging; None when only measuring.
    origin: Option<[f32; 2]>,
}

/// Key, measurement and next slot. `Memo::len` ends the chain; zero is a valid slot.
type MemoAnswer = ([u32; 5], Sized, u32);

#[derive(Default)]
struct SymbolMemo {
    key: [u32; 4],
    name: u64,
    size: [f32; 2],
}

#[derive(Clone, Copy, Default)]
struct Memo {
    pass: u32,
    /// For INLINE, `first` and `natural` instead hold the width bits and
    /// measured size of a single bounded text/symbol answer (zero slack).
    len: u8,
    next: u8,
    first: u32,
    /// A measured leaf's unbounded (max-content) size when `has_natural`.
    natural: [f32; 2],
    has_natural: bool,
    /// This leaf's direct parent was certified by rigid_row on `pass`.
    direct_row: bool,
}

impl Memo {
    fn natural(&self, pass: u32) -> Option<[f32; 2]> {
        (self.pass == pass && self.has_natural).then_some(self.natural)
    }

    const INLINE: u8 = u8::MAX;

    fn inline_answer(&self) -> MemoAnswer {
        ([self.first, NO, NO, NO, NO], Sized { size: self.natural, slack: [0.0; 2] }, 0)
    }

    /// Only a second question needs the ordinary answer chain. Preserve
    /// the first answer and replacement order, including a later INF ask.
    fn prepare(&mut self, pass: u32, answers: &mut Vec<MemoAnswer>) {
        if self.pass != pass {
            *self = Memo { pass, ..Memo::default() };
        } else if self.len == Self::INLINE {
            let Ok(slot) = u32::try_from(answers.len()) else { self.len = 0; return };
            answers.push(self.inline_answer());
            self.first = slot;
            self.len = 1;
        }
    }

    fn set_natural(&mut self, pass: u32, answers: &mut Vec<MemoAnswer>, size: [f32; 2]) {
        self.prepare(pass, answers);
        self.natural = size;
        self.has_natural = true;
    }

    fn get(&self, pass: u32, answers: &[MemoAnswer], key: &[u32; 5]) -> Option<Sized> {
        if self.pass != pass {
            return None;
        }
        if self.len == Self::INLINE {
            let (k, val, _) = self.inline_answer();
            return (k == *key).then_some(val);
        }
        let mut slot = self.first;
        for _ in 0..self.len {
            let (k, val, next) = &answers[slot as usize];
            if k == key {
                return Some(*val);
            }
            slot = *next;
        }
        None
    }

    fn put(&mut self, pass: u32, answers: &mut Vec<MemoAnswer>, key: [u32; 5], val: Sized) {
        self.prepare(pass, answers);
        if (self.len as usize) < MEMO_SLOTS {
            let Ok(slot) = u32::try_from(answers.len()) else { return };
            answers.push((key, val, 0));
            let mut link = &mut self.first;
            for _ in 0..self.len {
                let index = *link as usize;
                link = &mut answers[index].2;
            }
            *link = slot;
            self.len += 1;
        } else {
            let i = self.next as usize;
            let mut slot = self.first;
            for _ in 0..i {
                slot = answers[slot as usize].2;
            }
            let answer = &mut answers[slot as usize];
            (answer.0, answer.1) = (key, val);
            self.next = ((i + 1) % MEMO_SLOTS) as u8;
        }
    }
}

/// A child being laid out by a row or column. Stacks use only `node` and the final placement.
#[derive(Clone, Copy, Default)]
struct Item {
    node: u32,
    /// Main start, main end, cross start, cross end.
    margin: [f32; 4],
    basis: f32,
    min: f32,
    max: f32,
    /// Hypothetical main size until this item's line is resolved, then the flexed size.
    target: f32,
    frozen: bool,
    grow: f32,
    shrink: f32,
    /// Scrollable slack in the basis until squeezed, then the clamp violation while flexing,
    /// then the measured (or stretched) cross size for placement.
    scratch: f32,
    /// Fixed cross size, or the aspect ratio when not fixed (zero means measure).
    cross: f32,
    align: Align,
    /// Align is stretch and the cross size is Auto.
    stretch: bool,
    /// Cross size known before the line is sized: explicit, or stretched to a known line.
    fixed: bool,
    cmin: f32,
    cmax: f32,
}

impl Item {
    /// Once the item is positioned, reuse its margins and cross limits for the final border
    /// box and the right and bottom margins needed for scroll extents.
    fn place(&mut self, rect: Rect, mend: [f32; 2]) {
        self.margin = [rect.x, rect.y, rect.w, rect.h];
        [self.cmin, self.cmax] = mend;
    }

    fn placement(&self) -> (Rect, [f32; 2]) {
        let [x, y, w, h] = self.margin;
        (Rect::new(x, y, w, h), [self.cmin, self.cmax])
    }
}

/// A stack child (or a root) measured against its parent: its size, margins (left, right, top,
/// bottom), and how it aligns.
struct Placed {
    size: Sized,
    margin: [f32; 4],
    align: Align,
}

/// The tree being read, where its memo region starts, and the view slot that owns its closures.
#[derive(Clone, Copy)]
struct Ctx<'t> {
    tree: &'t Tree,
    base: usize,
    owner: u32,
}

struct Pass<'a> {
    eng: &'a mut LayoutEngine,
    slots: &'a mut [Slot],
    measure: Measure<'a>,
}

/// Fit fixed trees exactly. Once a tree grows, leave room for more visible nodes
/// so scrolling doesn't reallocate the tape at every new high-water mark.
#[inline]
fn reset_tape<T: Default + Clone>(tape: &mut Vec<T>, len: usize) {
    let first = tape.capacity() == 0;
    tape.clear();
    if first {
        tape.reserve_exact(len);
    } else if tape.capacity() < len {
        tape.reserve(len);
    }
    tape.resize(len, T::default());
}

impl Pass<'_> {
    /// An unchanged window can keep all its geometry when each changed subtree gives
    /// the same answers to its parent. In particular, Arrange's answer is the subtree
    /// bounds, not the allocated rect: a new overflow must reach the enclosing clips.
    fn patch_views(&mut self, root: u32, rect: Rect) -> bool {
        let eng = &mut *self.eng;
        let k = &mut eng.entered[root as usize];
        let Some(t) = self.slots[root as usize].tree.as_deref() else { return false };
        if !eng.reuse || t.embedded.is_empty() || k.ok != Some(true) || k.pass == 0 || k.epoch != eng.epoch
            || t.laid == 0 || t.laid != k.laid || t.layout_content() != k.content
            || !matches!(k.calls.as_slice(), [(Ask::Root(r), _)] if same_rect(*r, rect))
        { return false; }
        let previous = std::mem::replace(&mut k.pass, eng.pass);
        eng.changed.clear();
        if t.embedded.iter().all(|&(node, child, generation, _)| eng.inspect(self.slots, (child, generation), (root, node), previous, false))
            && (0..eng.changed.len()).all(|i| self.relayout_view(self.eng.changed[i]) && self.effects_known(self.eng.changed[i]))
        {
            return true;
        }
        let spent = self.eng.measured;
        self.eng.begin(self.slots.len());
        self.eng.measured = spent;
        false
    }

    /// Whether the views around `id` already look past their placeholders for its effects, if it has any.
    fn effects_known(&self, id: u32) -> bool {
        let any = |id: u32| self.slots[id as usize].tree.as_deref().is_some_and(Tree::any_effects);
        !any(id) || self.eng.entered[id as usize].mount.is_some_and(|(parent, _)| any(parent))
    }

    fn relayout_view(&mut self, id: u32) -> bool {
        let i = id as usize;
        if matches!(self.eng.entered[i].calls.as_slice(), [(Ask::Arrange(_), _)]) && self.patch_tail(id) { return true; }
        let mut tree = self.slots[i].tree.take().unwrap();
        let calls = std::mem::take(&mut self.eng.entered[i].calls);
        let base = self.enter(Some(id), &mut tree);
        let matches = calls.iter().all(|&(q, old)| old.same(self.run(id, &mut tree, base, q)));
        self.slots[i].tree = Some(tree);
        let k = &mut self.eng.entered[i];
        k.calls = calls;
        k.ok = matches.then_some(true);
        matches
    }

    /// Only a single self-contained Root question can use a width or rigid-row patch.
    fn patch_root(&mut self, root: u32, rect: Rect, native_text: bool) -> bool {
        let eng = &mut *self.eng;
        let k = &eng.entered[root as usize];
        let [(Ask::Root(old), _)] = k.calls.as_slice() else { return false };
        let Some(tree) = self.slots[root as usize].tree.as_deref() else { return false };
        if !eng.reuse || k.ok != Some(true) || k.laid == 0 || k.epoch != eng.epoch || tree.has_effects
            || old.h.to_bits() != rect.h.to_bits() || eng.memo_root != k.laid
        {
            return false;
        }
        if old.w.to_bits() != rect.w.to_bits() {
            if k.laid != tree.laid || k.content != tree.layout_content() { return false; }
            if !eng.widths_tried {
                if let Some(column) = SpanColumn::compile(tree, &mut eng.memo, self.measure, &mut eng.measured) {
                    eng.spans = column;
                } else {
                    eng.widths = widths::WidthProgram::compile(tree, &eng.memo, self.measure, &mut eng.measured);
                }
                eng.widths_tried = true;
            }
            let tree = self.slots[root as usize].tree.as_deref_mut().unwrap();
            if eng.spans.laid == tree.laid {
                if !eng.spans.patch(tree, &eng.memo, rect.w) {
                    eng.widths_tried = false;
                    return false;
                }
                eng.spans.laid = STAMPS.fetch_add(1, Relaxed);
                tree.laid_out(eng.spans.laid, eng.epoch);
            } else {
                let Some(program) = &mut eng.widths else { return false };
                if !program.patch(tree, old.w, rect.w) { return false; }
                tree.laid_out(STAMPS.fetch_add(1, Relaxed), eng.epoch);
            }
        } else {
            let Some((laid, dirty, restyled)) = tree.pending_layout() else { return false };
            if laid != k.laid || dirty.len() > tree.nodes.len() / 4 { return false; }
            eng.changed.clear();
            for &i in dirty {
                if !restyled && eng.pass > 1 && eng.memo.get(i as usize).is_some_and(|m| m.direct_row && m.pass == eng.pass - 1) {
                    eng.changed.push(tree.nodes[i as usize].parent);
                } else if let Some(row) = rigid_row(tree, i) {
                    eng.changed.push(row);
                } else {
                    return self.patch_tail(root);
                }
            }
            let mut count = 0;
            for (j, &i) in dirty.iter().enumerate() {
                let row = eng.changed[j];
                if !restyled && same_intrinsic(tree, i, row, eng, self.measure, native_text && tree.same_mono_natural(j)) { continue; }
                if count == 0 || eng.changed[count - 1] != row {
                    eng.changed[count] = row;
                    count += 1;
                }
            }
            eng.changed.truncate(count);
            if count > 1 {
                eng.changed.sort_unstable();
                eng.changed.dedup();
            }
            eng.widths = None;
            eng.widths_tried = false;
            if restyled { eng.tail.laid = 0; }
            eng.spans.laid = 0;
            let mut tree = self.slots[root as usize].tree.take().unwrap();
            let mut changed = false;
            for j in 0..self.eng.changed.len() {
                let row = self.eng.changed[j];
                let prior = &mut self.eng.prior;
                prior.clear();
                save_subtree(&tree, row, prior);
                if !tree.scroll_size.is_empty() {
                    for &(i, ..) in prior.iter() {
                        if let Some(size) = tree.scroll_size.get_mut(i as usize) { *size = Size::default(); }
                    }
                }
                let rect = tree.rects[row as usize];
                self.arrange(&mut tree, 0, root, row, rect);
                let prior = &self.eng.prior;
                if !same_rect(tree.bounds[row as usize], prior[0].2) {
                    propagate_bounds(&mut tree, row);
                    changed = true;
                } else if !changed {
                    changed = prior.iter().any(|&(i, r, b, size)| {
                        let j = i as usize;
                        let new = tree.scroll_size.get(j).copied().unwrap_or_default();
                        !same_rect(tree.rects[j], r) || !same_rect(tree.bounds[j], b)
                            || size.w.to_bits() != new.w.to_bits() || size.h.to_bits() != new.h.to_bits()
                    });
                }
            }
            tree.laid_out(if changed { STAMPS.fetch_add(1, Relaxed) } else { laid }, self.eng.epoch);
            self.slots[root as usize].tree = Some(tree);
        }
        let tree = self.slots[root as usize].tree.as_deref().unwrap();
        let eng = &mut *self.eng;
        eng.memo_root = tree.laid;
        let k = &mut eng.entered[root as usize];
        (k.serial, k.laid, k.pass, k.at) = (tree.serial, tree.laid, eng.pass, LIVE);
        k.content = tree.layout_content();
        k.calls[0] = (Ask::Root(rect), Answer::Bounds(tree.bounds[tree.root as usize]));
        true
    }

    /// Reserves a memo region for `tree` and clears its outputs, the first time this pass sees it.
    /// A view whose first questions this pass were answered from its record is asked them again
    /// for real first, so its memo and outputs are what a pass reusing nothing would have.
    fn enter(&mut self, slot: Option<u32>, tree: &mut Tree) -> usize {
        let base = self.clear(slot, tree);
        let Some(s) = slot else { return base };
        let k = &mut self.eng.entered[s as usize];
        if k.mount.is_some() && (k.pass != self.eng.pass || k.at != LIVE) {
            let placement = Placement::of(&tree.nodes[tree.root as usize].style);
            let placements = &mut self.eng.placements;
            if let Some(i) = k.placement {
                placements[i.get() - 1] = placement;
            } else {
                placements.push(placement);
                k.placement = std::num::NonZeroUsize::new(placements.len());
            }
        }
        if k.pass == self.eng.pass && k.at != LIVE {
            let n = std::mem::replace(&mut k.at, LIVE) as usize;
            if n < k.calls.len() {
                self.eng.pending_replays -= 1;
            }
            k.calls.truncate(n);
            k.laid = tree.laid;
            for i in 0..n {
                let q = self.eng.entered[s as usize].calls[i].0;
                let a = self.run(s, tree, base, q);
                self.eng.entered[s as usize].calls[i].1 = a;
            }
        } else if k.pass != self.eng.pass {
            if k.serial != tree.serial {
                k.ok = None;
            }
            k.calls.clear();
            k.content = tree.layout_content();
            (k.serial, k.laid, k.epoch, k.pass, k.at) = (tree.serial, tree.laid, self.eng.epoch, self.eng.pass, LIVE);
        }
        base
    }

    /// `enter` without the replay: reserves the memo region, clears the outputs, stamps the tree.
    fn clear(&mut self, slot: Option<u32>, tree: &mut Tree) -> usize {
        let eng = &mut *self.eng;
        if let Some(s) = slot {
            let (pass, base) = eng.entered[s as usize].region;
            if pass == eng.pass {
                return base as usize;
            }
        }
        if eng.memo_root == 0 || eng.memo_root != tree.laid || tree.layout_epoch != eng.epoch || eng.spans.laid == tree.laid {
            eng.widths = None;
            eng.widths_tried = false;
        }
        eng.memo_root = 0;
        let base = eng.memo_len;
        let len = tree.nodes.len();
        eng.memo_len += len;
        if tree.measure_leaves != 0 && eng.memo.len() < eng.memo_len {
            eng.grow_memo(eng.memo_len);
        }
        reset_tape(&mut tree.rects, len);
        reset_tape(&mut tree.bounds, len);
        tree.scroll_size.clear();
        tree.holds_effects = false;
        tree.laid_out(STAMPS.fetch_add(1, Relaxed), eng.epoch);
        if let Some(s) = slot {
            eng.entered[s as usize].region = (eng.pass, base as u32);
        }
        base
    }

    /// Asks view `entity`'s tree `q`, from its record when the tree, the question so far this pass
    /// and every measurement's inputs are what they were when it was recorded. None when the
    /// view is gone, hasn't rendered, or is already being laid out further up (a cycle).
    /// Out of line: few nodes are views, and `measure` and `arrange` stay small without it.
    #[inline(never)]
    fn ask(&mut self, entity: u32, generation: u32, mount: Option<(u32, u32)>, q: Ask) -> Option<Answer> {
        let slot = self.slots.get_mut(entity as usize)?;
        if slot.generation != generation {
            return None;
        }
        let t = slot.tree.as_deref()?;
        if t.root as usize >= t.nodes.len() {
            return None;
        }
        let eng = &mut *self.eng;
        let k = &mut eng.entered[entity as usize];
        if k.pass != eng.pass {
            k.mount = mount;
        } else if k.mount != mount {
            k.mount = None;
        }
        if k.pass != eng.pass
            && t.embedded.is_empty()
            && eng.reuse
            && k.ok == Some(true)
            && k.laid != 0
            && (k.laid, k.content, k.epoch) == (t.laid, t.layout_content(), eng.epoch)
        {
            k.serial = t.serial;
            (k.pass, k.at) = (eng.pass, 0);
            eng.replayed.push(entity);
            if !k.calls.is_empty() {
                eng.pending_replays += 1;
            }
        }
        if k.pass == eng.pass
            && k.at != LIVE
            && let Some(&(asked, a)) = k.calls.get(k.at as usize)
            && asked.same(&q)
        {
            k.at += 1;
            if k.at as usize == k.calls.len() {
                eng.pending_replays -= 1;
            }
            eng.reused += 1;
            return Some(a);
        }
        let mut t = slot.tree.take()?;
        let base = self.enter(Some(entity), &mut t);
        let a = self.run(entity, &mut t, base, q);
        let k = &mut self.eng.entered[entity as usize];
        if *k.ok.get_or_insert_with(|| reusable(&t)) {
            if matches!(q, Ask::Root(_)) && t.embedded.is_empty() {
                self.eng.memo_root = t.laid;
            }
            if k.calls.capacity() == 0 {
                k.calls.reserve_exact(if matches!(q, Ask::Root(_)) { 1 } else { 2 });
            }
            k.calls.push((q, a));
        }
        self.slots[entity as usize].tree = Some(t);
        Some(a)
    }

    /// Asks view `entity`'s tree `q` for real.
    fn run(&mut self, entity: u32, t: &mut Tree, base: usize, q: Ask) -> Answer {
        let r = t.root;
        match q {
            Ask::Measure(want) => Answer::Size(self.measure(Ctx { tree: &*t, base, owner: entity }, r, want)),
            Ask::Arrange(rect) => {
                self.arrange(t, base, entity, r, rect);
                if t.has_effects { effect_bounds(t); }
                Answer::Bounds(t.bounds[r as usize])
            }
            Ask::Root(rect) => {
                self.root(t, base, entity, r, rect);
                if t.has_effects { effect_bounds(t); }
                Answer::Bounds(t.bounds[r as usize])
            }
        }
    }

    /// Ends a pass: a view answered from its record fewer questions than the record holds is
    /// asked them for real, since a pass reusing nothing would have cleared what the rest wrote.
    fn settle(&mut self) {
        if self.eng.pending_replays == 0 {
            return;
        }
        for i in 0..self.eng.replayed.len() {
            let e = self.eng.replayed[i];
            let k = &self.eng.entered[e as usize];
            if k.at == LIVE || k.at as usize == k.calls.len() {
                continue;
            }
            if let Some(mut t) = self.slots[e as usize].tree.take() {
                self.enter(Some(e), &mut t);
                self.slots[e as usize].tree = Some(t);
            }
        }
    }

    /// The style that decides how `idx` sits in its parent: for a view placeholder, the embedded
    /// view's root (the placeholder's own style is ignored).
    fn style_of<'s>(&'s self, c: Ctx<'s>, idx: u32) -> &'s Style {
        let n = &c.tree.nodes[idx as usize];
        if let Kind::View { entity, generation, .. } = n.kind(c.tree)
            && let Some(slot) = self.slots.get(entity as usize)
            && slot.generation == generation
            && let Some(t) = slot.tree.as_deref()
            && (t.root as usize) < t.nodes.len()
        {
            return &t.nodes[t.root as usize].style;
        }
        &n.style
    }

    /// Lays out `idx` as the only child of a stretched stack filling `rect`.
    fn root(&mut self, t: &mut Tree, base: usize, owner: u32, idx: u32, rect: Rect) {
        let c = Ctx { tree: &*t, base, owner };
        let inner = [Some(rect.w), Some(rect.h)];
        let p = self.stack_child(c, idx, inner, [rect.w, rect.h], [false; 2], Align::Stretch);
        let r = place_in(&p, [rect.x, rect.y], [rect.w, rect.h], [false; 2]);
        if t.nodes.len() >= 32 && self.arrange_cells(t, idx, r) { return; }
        self.arrange(t, base, owner, idx, r);
    }

    /// A wide item made of rigid stacks, each stretching a label to the cell.
    /// With no growers and room for all cells, neither flex nor the stack asks
    /// for an intrinsic size. Match their order of position and bounds sums.
    #[inline(never)]
    fn arrange_cells(&self, t: &mut Tree, idx: u32, rect: Rect) -> bool {
        let root = &t.nodes[idx as usize];
        let s = &root.style;
        if s.dir != Dir::Row || s.flags & Style::WRAP != 0 || !matches!(root.kind(t), Kind::Box)
            || s.justify != Justify::Start || s.align != Align::Stretch || s.overflow != Overflow::Visible
            || !(s.gap_x >= 0.0 && rect.w.is_finite() && rect.h.is_finite())
        { return false; }
        let cbox = shrink_rect(shrink_rect(rect, s.border), s.pad);
        let mut ch = root.first_child;
        let (mut pos, mut sum, mut count) = (0.0, 0.0, 0usize);
        let mut bounds = rect;
        let mut checked_label = None;
        let plain = |s: &Style| s.position == Position::Relative && s.overflow == Overflow::Visible
            && s.align_self.is_none() && s.aspect == 0.0 && s.margin.map(f32::to_bits) == [0; 4]
            && matches!((s.min_w, s.max_w, s.min_h, s.max_h), (Len::Auto, Len::Auto, Len::Auto, Len::Auto));
        while ch != NONE {
            let cell = &t.nodes[ch as usize];
            let cs = &cell.style;
            let (Len::Px(w), Len::Px(h)) = (cs.w, cs.h) else { return false };
            if cell.first_child == NONE || cell.first_child != cell.last_child || !matches!(cell.kind(t), Kind::Box)
                || cs.dir != Dir::Stack || cs.align != Align::Stretch || !plain(cs) || cs.grow != 0.0
                || cs.pad.map(f32::to_bits) != [0; 4] || cs.border.map(f32::to_bits) != [0; 4]
                || !(w > 0.0 && w < 1e30 && h > 0.0 && h.is_finite())
            { return false; }
            let i = cell.first_child as usize;
            let label = &t.nodes[i];
            if label.first_child != NONE || !matches!(label.kind(t), Kind::Text(_)) { return false; }
            if !checked_label.is_some_and(|prev| label.same_style(prev)) {
                let ls = &label.style;
                if !plain(ls) || !matches!((ls.w, ls.h), (Len::Auto, Len::Auto)) { return false; }
                checked_label = Some(label);
            }
            let r = Rect::new(cbox.x + pos, cbox.y, w, h);
            t.rects[ch as usize] = r;
            t.rects[i] = r;
            t.bounds[i] = r;
            let b = cover(r, r);
            if b.w >= 1e30 { return false; }
            t.bounds[ch as usize] = b;
            bounds = cover(bounds, b);
            pos += w + s.gap_x;
            sum += w;
            count += 1;
            ch = cell.next;
        }
        if count == 0 || sum >= cbox.w - s.gap_x * (count - 1) as f32 { return false; }
        t.rects[idx as usize] = rect;
        t.bounds[idx as usize] = if bounds.w >= 1e30 { EVERYWHERE } else { bounds };
        true
    }

    /// The border-box size of `idx` under `want`, without placing anything.
    fn measure(&mut self, c: Ctx, idx: u32, want: Want) -> Sized {
        if let Kind::View { entity, generation, .. } = c.tree.nodes[idx as usize].kind(c.tree) {
            let empty = Sized { size: [want.force[0].unwrap_or(0.0), want.force[1].unwrap_or(0.0)], slack: [0.0; 2] };
            return match self.ask(entity, generation, Some((c.owner, idx)), Ask::Measure(want)) {
                Some(Answer::Size(s)) => s,
                _ => empty,
            };
        }
        if let [Some(w), Some(h)] = want.force {
            return Sized { size: [w, h], slack: [0.0; 2] };
        }
        let n = &c.tree.nodes[idx as usize];
        let s = &n.style;
        let mut lim = [[0.0, INF]; 2];
        let mut size = want.force;
        if !matches!(
            (s.w, s.h, s.min_w, s.min_h, s.max_w, s.max_h),
            (Len::Auto, Len::Auto, Len::Auto, Len::Auto, Len::Auto, Len::Auto)
        ) {
            for a in 0..2 {
                let (mn, mx) = limits(s, a, want.parent[a]);
                lim[a] = [mn, mx];
                size[a] = want.force[a].or_else(|| resolve(axis_len(s, a), want.parent[a]).map(|v| clamp(v, mn, mx)));
            }
        }
        apply_aspect(s.aspect, &mut size, &lim);
        if let [Some(w), Some(h)] = size {
            return Sized { size: [w, h], slack: [0.0; 2] };
        }
        let leaf = matches!(n.kind(c.tree), Kind::Text(_) | Kind::Image(ImageSrc::Symbol(_)))
            && !(s.aspect > 0.0 && s.aspect.is_finite());
        let key = if leaf { None } else { Some(memo_key(s, &size, &want)) };
        let slot = c.base + idx as usize;
        if slot >= self.eng.memo.len() {
            self.eng.grow_memo(c.base + c.tree.nodes.len());
        }
        if let Some(key) = &key
            && let Some(v) = self.eng.memo[slot].get(self.eng.pass, &self.eng.answers, key)
        {
            return v;
        }
        let pb = [pad_border(s, 0), pad_border(s, 1)];
        let content = if let [Some(w), None] = size
            && matches!(n.kind(c.tree), Kind::Text(_) | Kind::Input { .. } | Kind::Image(_) | Kind::Native(_))
            && let Some(natural) = self.eng.memo[slot].natural(self.eng.pass)
            && (w - pb[0]).max(0.0) >= natural[0]
        {
            Sized { size: natural, slack: [0.0; 2] }
        } else {
            let frame = Frame {
                inner: [size[0].map(|v| (v - pb[0]).max(0.0)), size[1].map(|v| (v - pb[1]).max(0.0))],
                avail: [sub(want.avail[0], pb[0]), sub(want.avail[1], pb[1])],
                min: [sub(lim[0][0], pb[0]), sub(lim[1][0], pb[1])],
                max: [sub(lim[0][1], pb[0]), sub(lim[1][1], pb[1])],
                origin: None,
            };
            if leaf { self.leaf_content(c, idx, frame.inner[0].unwrap_or(frame.avail[0])) } else { self.content(c, idx, frame) }
        };
        let all_scrolls = matches!(n.kind(c.tree), Kind::Items { .. });
        let mut out = Sized::default();
        for a in 0..2 {
            if let Some(v) = size[a] {
                out.size[a] = v;
                continue;
            }
            let raw = content.size[a] + pb[a];
            let fit = if a == 0 { raw.min(want.avail[0].max(0.0)) } else { raw };
            let v = clamp(fit, lim[a][0], lim[a][1]);
            let slack = if all_scrolls || scrolls(s.overflow, a) { content.size[a] } else { content.slack[a] };
            out.size[a] = v;
            out.slack[a] = (slack - (raw - v).max(0.0)).min(v - lim[a][0]).max(0.0);
        }
        if size == [None, None] && s.aspect > 0.0 && s.aspect.is_finite() {
            out.size[1] = clamp(out.size[0] / s.aspect, lim[1][0], lim[1][1]);
            out.slack[1] = 0.0;
        }
        if let Some(key) = key {
            self.eng.memo[slot].put(self.eng.pass, &mut self.eng.answers, key, out);
        }
        out
    }

    /// Text/symbol content depends only on its width within a pass. The four ordinary memo
    /// slots hold bounded widths; unbounded content uses the existing natural-size record.
    fn leaf_content(&mut self, c: Ctx, idx: u32, max_w: f32) -> Sized {
        let (slot, pass) = (c.base + idx as usize, self.eng.pass);
        if let Some(size) = self.eng.memo[slot].natural(pass)
            && size[0] <= max_w
        {
            return Sized { size, slack: [0.0; 2] };
        }
        let key = [max_w.to_bits(), NO, NO, NO, NO];
        if max_w != INF
            && let Some(size) = self.eng.memo[slot].get(pass, &self.eng.answers, &key)
        {
            return size;
        }
        let mut measure = || {
            self.eng.measured += 1;
            let m = (self.measure)(c.tree, idx, max_w);
            [finite(m.w), finite(m.h)]
        };
        let n = &c.tree.nodes[idx as usize];
        let size = if let Kind::Image(ImageSrc::Symbol(s)) = n.kind(c.tree) && s.len <= 8 {
            let mut bytes = [0; 8];
            bytes[..s.len as usize].copy_from_slice(c.tree.str(s).as_bytes());
            let name = u64::from_le_bytes(bytes);
            let key = [pass, n.style.font_size.to_bits(), n.style.weight.to_bits(), s.len];
            let entry = &mut self.eng.symbol_memo[(s.len as usize ^ (name >> 16) as usize) & 3];
            if entry.key != key || entry.name != name {
                *entry = SymbolMemo { key, name, size: measure() };
            }
            entry.size
        } else { measure() };
        let out = Sized { size, slack: [0.0; 2] };
        if max_w == INF {
            self.eng.memo[slot].set_natural(pass, &mut self.eng.answers, size);
        } else if self.eng.memo[slot].pass != pass {
            self.eng.memo[slot] = Memo { pass, first: key[0], natural: size, len: Memo::INLINE, ..Memo::default() };
        } else {
            self.eng.memo[slot].put(pass, &mut self.eng.answers, key, out);
        }
        out
    }

    /// Content-box size of `idx` from what's inside it.
    fn content(&mut self, c: Ctx, idx: u32, f: Frame) -> Sized {
        let n = &c.tree.nodes[idx as usize];
        match n.kind(c.tree) {
            Kind::Box => match n.style.dir {
                Dir::Stack => self.stack(c, idx, f),
                Dir::Row | Dir::Col => {
                    let start = self.eng.items.len();
                    let r = self.flex(c, idx, f);
                    self.eng.items.truncate(start);
                    r
                }
            },
            Kind::Text(_) | Kind::Input { .. } | Kind::Image(_) | Kind::Native(_) => {
                let max_w = f.inner[0].unwrap_or(f.avail[0]);
                let (slot, pass) = (c.base + idx as usize, self.eng.pass);
                if let Some(size) = self.eng.memo[slot].natural(pass)
                    && size[0] <= max_w
                {
                    return Sized { size, slack: [0.0; 2] };
                }
                self.eng.measured += 1;
                let m = (self.measure)(c.tree, idx, max_w);
                let size = [finite(m.w), finite(m.h)];
                if max_w == INF {
                    self.eng.memo[slot].set_natural(pass, &mut self.eng.answers, size);
                }
                Sized { size, slack: [0.0; 2] }
            }
            Kind::Items { .. } => self.collection(c, idx, f.inner[0]),
            Kind::Canvas(_) | Kind::View { .. } => Sized::default(),
        }
    }

    /// Keep the leaf exit outside the recursive frame, including for uniform grow lines.
    #[inline(always)]
    fn arrange(&mut self, t: &mut Tree, base: usize, owner: u32, idx: u32, rect: Rect) {
        let n = &t.nodes[idx as usize];
        if n.first_child == NONE && matches!(n.kind(t), Kind::Box | Kind::Text(_) | Kind::Input { .. } | Kind::Image(_))
            && matches!(n.style.overflow, Overflow::Visible | Overflow::Clip)
        {
            place_leaf(t, idx, rect);
        } else {
            self.arrange_contents(t, base, owner, idx, rect);
        }
    }

    /// Places `idx` at `rect` and lays out everything under it, writing rects and scroll sizes.
    #[inline(never)]
    fn arrange_contents(&mut self, t: &mut Tree, base: usize, owner: u32, idx: u32, rect: Rect) {
        t.rects[idx as usize] = rect;
        let n = &t.nodes[idx as usize];
        let kind = n.kind(t);
        if let Kind::View { entity, generation, .. } = kind {
            let answer = self.ask(entity, generation, Some((owner, idx)), Ask::Arrange(rect));
            t.holds_effects |= self.slots.get(entity as usize).and_then(|s| s.tree.as_deref()).is_some_and(Tree::any_effects);
            t.bounds[idx as usize] = match answer {
                Some(Answer::Bounds(b)) => b,
                _ => rect,
            };
            return;
        }
        let s = &n.style;
        let (dir, overflow, pad) = (s.dir, s.overflow, s.pad);
        let has_children = n.first_child != NONE;
        let scrolling = matches!(overflow, Overflow::ScrollX | Overflow::ScrollY | Overflow::Scroll);
        let pbox = shrink_rect(rect, s.border);
        if dir == Dir::Stack && matches!(kind, Kind::Box) && !scrolling
            && let Some(kids) = Self::absolute_leaves(n.first_child, &t.nodes, &t.kinds, &mut t.rects, &mut t.bounds, pbox, rect)
        {
            t.bounds[idx as usize] = if kids.w >= 1e30 { EVERYWHERE } else if overflow == Overflow::Clip { rect } else { kids };
            return;
        }
        let cbox = shrink_rect(pbox, pad);
        if matches!(kind, Kind::Box) && dir != Dir::Stack && !scrolling && s.flags & Style::WRAP == 0
            && s.justify == Justify::Start && cbox.w.is_finite() && cbox.h.is_finite()
        {
            let align = s.align;
            if align == Align::Stretch && self.arrange_uniform_grow(t, base, owner, idx, cbox) {
                return;
            }
            if dir == Dir::Row && matches!(align, Align::Center | Align::Stretch) && self.arrange_leaf_row(t, base, owner, idx, cbox) {
                return;
            }
        }
        let f = Frame {
            inner: [Some(cbox.w), Some(cbox.h)],
            avail: [cbox.w, cbox.h],
            min: [0.0; 2],
            max: [INF; 2],
            origin: Some([cbox.x, cbox.y]),
        };
        let start = self.eng.items.len();
        let c = Ctx { tree: &*t, base, owner };
        let mut collection_h = None;
        match kind {
            Kind::Box if dir != Dir::Stack => {
                self.flex(c, idx, f);
            }
            Kind::Items { .. } => {
                collection_h = Some(self.collection(c, idx, Some(cbox.w)).size[1]);
                if has_children {
                    self.stack(c, idx, f);
                }
            }
            _ if has_children => {
                self.stack(c, idx, f);
            }
            _ => {}
        }
        let unbounded = scrolling || matches!(kind, Kind::Native(_) | Kind::Canvas(_));
        let need_extent = scrolling && collection_h.is_none();
        let mut ext = [0.0f32; 2];
        let mut kids = rect;
        let mut first_unmatched = t.nodes[idx as usize].first_child;
        for k in start..self.eng.items.len() {
            let it = self.eng.items[k];
            if first_unmatched == it.node {
                first_unmatched = t.nodes[it.node as usize].next;
            }
            let (r, mend) = it.placement();
            if need_extent {
                ext[0] = ext[0].max(r.x + r.w + mend[0] - pbox.x);
                ext[1] = ext[1].max(r.y + r.h + mend[1] - pbox.y);
            }
            self.arrange(t, base, owner, it.node, r);
            if !unbounded {
                kids = cover(kids, t.bounds[it.node as usize]);
            }
        }
        self.eng.items.truncate(start);
        let mut ch = first_unmatched;
        while ch != NONE {
            let next = t.nodes[ch as usize].next;
            let c = Ctx { tree: &*t, base, owner };
            if self.style_of(c, ch).position == Position::Absolute {
                let (r, mend) = self.absolute(c, ch, pbox);
                if need_extent {
                    ext[0] = ext[0].max(r.x + r.w + mend[0] - pbox.x);
                    ext[1] = ext[1].max(r.y + r.h + mend[1] - pbox.y);
                }
                self.arrange(t, base, owner, ch, r);
                if !unbounded {
                    kids = cover(kids, t.bounds[ch as usize]);
                }
            }
            ch = next;
        }
        t.bounds[idx as usize] = if unbounded || kids.w >= 1e30 {
            EVERYWHERE
        } else if overflow != Overflow::Visible {
            rect
        } else {
            kids
        };
        if scrolling || collection_h.is_some() {
            let content = match collection_h {
                Some(h) => Size { w: pbox.w, h: pad[0] + h + pad[2] },
                None => Size { w: ext[0] + pad[1], h: ext[1] + pad[2] },
            };
            if t.scroll_size.is_empty() {
                reset_tape(&mut t.scroll_size, idx as usize + 1);
            } else if idx as usize >= t.scroll_size.len() {
                t.scroll_size.resize(idx as usize + 1, Size::default());
            }
            t.scroll_size[idx as usize] = Size { w: content.w.max(pbox.w), h: content.h.max(pbox.h) };
        }
    }

    /// A definite row of text/symbol leaves with at most one zero-basis grower.
    /// Fixed leaves may have horizontal padding (e.g. gutters). Shrinking uses
    /// the same resolver as flex; only auto leaves need new cross measurements.
    #[inline(never)]
    fn arrange_leaf_row(&mut self, t: &mut Tree, base: usize, owner: u32, idx: u32, cbox: Rect) -> bool {
        let i = idx as usize;
        let s = &t.nodes[i].style;
        let mut line = [(NONE, 0.0, None, 0.0, false); 16];
        let mut count = 0;
        let mut grow = None;
        let mut sum = -0.0;
        for ch in t.children(idx) {
            let n = &t.nodes[ch as usize];
            if count == line.len() || n.first_child != NONE || !matches!(n.kind(t), Kind::Text(_) | Kind::Image(ImageSrc::Symbol(_))) {
                return false;
            }
            let st = &n.style;
            if st.position != Position::Relative || !matches!(st.overflow, Overflow::Visible | Overflow::Clip)
                || st.align_self.is_some() || st.aspect != 0.0 || st.margin.map(f32::to_bits) != [0; 4]
                || st.border.map(f32::to_bits) != [0; 4] || st.pad[0] != 0.0 || st.pad[2] != 0.0
                || !matches!((st.min_w, st.min_h, st.max_w, st.max_h), (Len::Auto, Len::Auto, Len::Auto, Len::Auto))
            { return false; }
            let mut h = resolve(st.h, Some(cbox.h)).or((s.align == Align::Stretch).then_some(cbox.h));
            let pad = pad_border(st, 0);
            let auto = st.w == Len::Auto && st.grow == 0.0;
            let w = if st.grow != 0.0 {
                if grow.is_some() || st.grow != 1.0 || st.w != Len::Auto || pad != 0.0 { return false; }
                grow = Some(count);
                0.0
            } else if let Some(w) = resolve(st.w, Some(cbox.w)) {
                w
            } else {
                if pad != 0.0 { return false; }
                let [w, height] = self.leaf_content(Ctx { tree: t, base, owner }, ch, INF).size;
                h = h.or(Some(height));
                w
            };
            sum += w;
            line[count] = (ch, w, h, pad, auto);
            count += 1;
        }
        if count < 2 { return false; }
        let available = cbox.w - s.gap_x * (count - 1) as f32;
        if !available.is_finite() || !sum.is_finite() { return false; }
        if available <= sum {
            if grow.is_some() { return false; }
            let start = self.eng.items.len();
            for &(ch, w, _, _, auto) in &line[..count] {
                let shrink = t.nodes[ch as usize].style.shrink.max(0.0);
                self.eng.items.push(Item { basis: w, target: w, shrink, min: if auto { 0.0 } else { w }, max: INF, ..Item::default() });
            }
            let items = &mut self.eng.items[start..];
            resolve_flexible(items, available);
            for ((ch, w, h, _, _), item) in line[..count].iter_mut().zip(items) {
                let target = item.target;
                if target < *w && s.align != Align::Stretch && t.nodes[*ch as usize].style.h == Len::Auto {
                    self.eng.measured += 1;
                    *h = Some(finite((self.measure)(t, *ch, target).h));
                }
                *w = target;
            }
            self.eng.items.truncate(start);
        } else if let Some(grow) = grow { line[grow].1 = available - sum; }
        let (gap, align, clip) = (s.gap_x, s.align, s.overflow == Overflow::Clip);
        let rect = t.rects[i];
        let mut kids = rect;
        let mut pos = 0.0;
        for &(ch, w, h, pad, _) in &line[..count] {
            let h = h.unwrap_or_else(|| self.leaf_content(Ctx { tree: t, base, owner }, ch, (w - pad).max(0.0)).size[1]);
            let off = if align == Align::Center { (cbox.h - h) / 2.0 } else { 0.0 };
            let r = Rect::new(cbox.x + pos, cbox.y + 0.0 + off, w, h);
            pos += w + gap + 0.0;
            kids = cover(kids, place_leaf(t, ch, r));
        }
        t.bounds[i] = if kids.w >= 1e30 { EVERYWHERE } else if clip { rect } else { kids };
        true
    }

    /// A stack of fixed absolute leaves needs neither a flow scan nor a measure pass.
    /// These writes have no side effects: if a later sibling doesn't qualify, the
    /// ordinary pass replaces all of them before reading any child bounds.
    fn absolute_leaves(mut ch: u32, nodes: &[crate::node::NodeData], kinds: &[Kind], rects: &mut [Rect], bounds: &mut [Rect], pbox: Rect, mut kids: Rect) -> Option<Rect> {
        while ch != NONE {
            let i = ch as usize;
            let n = &nodes[i];
            let s = &n.style;
            if s.position != Position::Absolute || n.first_child != NONE
                || !matches!(n.kind_in(kinds), Kind::Box | Kind::Text(_) | Kind::Input { .. } | Kind::Image(_))
                || !matches!(s.overflow, Overflow::Visible | Overflow::Clip)
                || s.flags & (Style::CENTER_X | Style::CENTER_Y) != 0
            {
                return None;
            }
            let (Len::Px(w), Len::Px(h), Len::Auto, Len::Auto, Len::Auto, Len::Auto) =
                (s.w, s.h, s.min_w, s.min_h, s.max_w, s.max_h) else { return None };
            let x = pbox.x + s.inset.get(3)? + s.margin[3];
            let y = pbox.y + s.inset.get(0)? + s.margin[0];
            let r = Rect::new(x, y, w.max(0.0), h.max(0.0));
            rects[i] = r;
            bounds[i] = if r.w >= 1e30 { EVERYWHERE } else { r };
            kids = cover(kids, bounds[i]);
            ch = n.next;
        }
        Some(kids)
    }

    /// A packed line of leaves sharing one zero-basis style. A nested line
    /// can come straight from its parent, so check the same flow conditions
    /// as arrange_contents and every sibling link before writing either tape.
    #[inline(never)]
    fn packed_grow_leaves(t: &mut Tree, i: usize, rect: Rect) -> bool {
        let parent = &t.nodes[i];
        let (first, last) = (parent.first_child, parent.last_child);
        if first >= last || last - first >= 64 { return false; }
        let s = &parent.style;
        if !matches!(parent.kind(t), Kind::Box) || s.dir == Dir::Stack || !matches!(s.overflow, Overflow::Visible | Overflow::Clip)
            || s.flags & Style::WRAP != 0 || s.justify != Justify::Start || s.align != Align::Stretch
        { return false; }
        let clip = s.overflow == Overflow::Clip;
        let row = s.dir == Dir::Row;
        let gap = if row { s.gap_x } else { s.gap_y };
        let cbox = shrink_rect(shrink_rect(rect, s.border), s.pad);
        if !cbox.w.is_finite() || !cbox.h.is_finite() { return false; }
        let range = first as usize..last as usize + 1;
        let Some(nodes) = t.nodes.get(range.clone()) else { return false };
        let styled: &crate::node::Styled = &nodes[0];
        let (a, b) = edges(styled.style.pad, usize::from(!row));
        if !styled.plain_grow || (a + b).to_bits() != 0 || !matches!(styled.style.overflow, Overflow::Visible | Overflow::Clip) {
            return false;
        }
        let main = if row { cbox.w } else { cbox.h };
        let available = main - gap * (last - first) as f32;
        if !(0.0..INF).contains(&available) { return false; }
        let share = 0.0 + available / nodes.len() as f32;
        let (w, h) = if row { (share, cbox.h) } else { (cbox.w, share) };
        if w >= 1e30 { return false; }
        for (ch, n) in (first..).zip(nodes.iter()) {
            let next = if ch == last { NONE } else { ch + 1 };
            if (n.next != next) | (n.first_child != NONE) | !std::ptr::eq(&**n, styled)
                || !matches!(n.kind(t), Kind::Box | Kind::Text(_) | Kind::Input { .. } | Kind::Image(_))
            { return false; }
        }
        t.rects[i] = rect;
        let mut kids = rect;
        let mut pos = 0.0;
        for (r, b) in t.rects[range.clone()].iter_mut().zip(&mut t.bounds[range]) {
            let (dx, dy) = if row { (pos, 0.0) } else { (0.0, pos) };
            let leaf = Rect::new(cbox.x + dx, cbox.y + dy, w, h);
            *r = leaf;
            *b = leaf;
            pos += share + gap;
            kids = cover(kids, leaf);
        }
        t.bounds[i] = if kids.w >= 1e30 { EVERYWHERE } else if clip { rect } else { kids };
        true
    }

    /// A definite, non-scrolling line of unclamped unit growers. Every cross size
    /// is forced, so the only contributions are padding and equal shares of free
    /// space. Prove the whole line before writing any output or visiting a child.
    #[inline(never)]
    fn arrange_uniform_grow(&mut self, t: &mut Tree, base: usize, owner: u32, idx: u32, cbox: Rect) -> bool {
        let i = idx as usize;
        let s = &t.nodes[i].style;
        let row = s.dir == Dir::Row;
        let (main, gap) = if row { (cbox.w, s.gap_x) } else { (cbox.h, s.gap_y) };
        let clip = s.overflow != Overflow::Visible;
        if Self::packed_grow_leaves(t, i, t.rects[i]) { return true; }
        let mut children = [std::mem::MaybeUninit::uninit(); 64];
        let mut leaves = true;
        let mut count = 0;
        let mut used = -0.0;
        for ch in t.children(idx) {
            let node = &t.nodes[ch as usize];
            let styled: &crate::node::Styled = node;
            if count == children.len() || !styled.plain_grow { return false; }
            let kind = node.kind(t);
            if matches!(kind, Kind::View { .. }) { return false; }
            leaves &= node.first_child == NONE
                && matches!(kind, Kind::Box | Kind::Text(_) | Kind::Input { .. } | Kind::Image(_))
                && matches!(styled.style.overflow, Overflow::Visible | Overflow::Clip);
            let pad = styled.style.pad;
            let basis = if row { pad[3] + pad[1] } else { pad[0] + pad[2] };
            if basis.is_sign_negative() { return false; }
            used += basis;
            children[count].write((ch, basis));
            count += 1;
        }
        let available = main - gap * (count - 1) as f32;
        if !available.is_finite() || !used.is_finite() || available < used { return false; }
        let share = (available - used) / count as f32;
        let rect = t.rects[i];
        let mut kids = rect;
        let mut pos = 0.0;
        // SAFETY: each iteration above initialized one pair before advancing count.
        let children = unsafe { children[..count].assume_init_ref() };
        for &(ch, basis) in children {
            let target = basis + share;
            let r = if row {
                Rect::new(cbox.x + pos, cbox.y + 0.0, target, cbox.h)
            } else {
                Rect::new(cbox.x + 0.0, cbox.y + pos, cbox.w, target)
            };
            pos += target + gap;
            let b = if leaves {
                place_leaf(t, ch, r)
            } else {
                if !Self::packed_grow_leaves(t, ch as usize, r) {
                    self.arrange(t, base, owner, ch, r);
                }
                t.bounds[ch as usize]
            };
            kids = cover(kids, b);
        }
        t.bounds[i] = if kids.w >= 1e30 { EVERYWHERE } else if clip { rect } else { kids };
        true
    }

    /// A flex item for `child`, or None when it's out of flow.
    fn flex_item(s: &Style, child: u32, m: usize, parent: [Option<f32>; 2], align: Align) -> Option<(Item, f32)> {
        if s.position == Position::Absolute {
            return None;
        }
        let x = 1 - m;
        let (ms, me) = edges(s.margin, m);
        let (xs, xe) = edges(s.margin, x);
        let (min, max, explicit, cmin, cmax, cross_fixed) = if let
            (Len::Auto, Len::Auto, Len::Auto, Len::Auto, Len::Auto) = (s.w, s.min_w, s.min_h, s.max_w, s.max_h)
        {
            let h = resolve(s.h, parent[1]);
            let clamped = h.map(|v| clamp(v, 0.0, INF));
            if m == 1 {
                (clamped.unwrap_or(0.0), INF, h, 0.0, INF, None)
            } else {
                (0.0, INF, None, 0.0, INF, clamped)
            }
        } else {
            let (mut min, max) = limits(s, m, parent[m]);
            let explicit = resolve(axis_len(s, m), parent[m]);
            if let Some(e) = explicit
                && axis_min(s, m) == Len::Auto
            {
                min = clamp(e, min, max);
            }
            let (cmin, cmax) = limits(s, x, parent[x]);
            let cross_fixed = resolve(axis_len(s, x), parent[x]).map(|v| clamp(v, cmin, cmax));
            (min, max, explicit, cmin, cmax, cross_fixed)
        };
        let align = s.align_self.unwrap_or(align);
        let aspect = if s.aspect > 0.0 && s.aspect.is_finite() { s.aspect } else { 0.0 };
        let item = Item {
            node: child,
            margin: [ms, me, xs, xe],
            basis: explicit.unwrap_or(f32::NAN),
            min,
            max,
            grow: s.grow.max(0.0),
            shrink: s.shrink.max(0.0),
            cross: cross_fixed.unwrap_or(aspect),
            align,
            stretch: align == Align::Stretch && cross_fixed.is_none() && !(aspect > 0.0 && explicit.is_some()),
            fixed: cross_fixed.is_some(),
            cmin,
            cmax,
            ..Item::default()
        };
        Some((item, aspect))
    }

    /// Lays out a row or column's children. Pushes them onto `items` (the caller truncates), with
    /// final rects when `f.origin` is set. Returns the content size.
    fn flex(&mut self, c: Ctx, idx: u32, f: Frame) -> Sized {
        let s = &c.tree.nodes[idx as usize].style;
        let m = if s.dir == Dir::Row { 0 } else { 1 };
        let x = 1 - m;
        let gap_m = if m == 0 { s.gap_x } else { s.gap_y };
        let gap_x = if m == 0 { s.gap_y } else { s.gap_x };
        let scroll_m = scrolls(s.overflow, m);
        let scroll_x = scrolls(s.overflow, x);
        let wrap = s.flags & Style::WRAP != 0 && !scroll_m;
        let (justify, align) = (s.justify, s.align);
        let parent = f.inner;
        let known_line = if wrap || scroll_x { None } else { f.inner[x] };
        let cross_avail = if scroll_x { INF } else { f.inner[x].unwrap_or(f.avail[x]) };
        let start = self.eng.items.len();
        let fixed_line = !wrap && !scroll_m && f.inner[m].is_some();
        let mut eligible = fixed_line;
        let mut grower = None;
        let mut sum = -0.0_f32;
        let mut scroll_used = 0.0f32;
        let mut scroll_exact = scroll_m;

        let mut ch = c.tree.nodes[idx as usize].first_child;
        while ch != NONE {
            let next = c.tree.nodes[ch as usize].next;
            let child_style = self.style_of(c, ch);
            if let Some((mut it, aspect)) = Self::flex_item(child_style, ch, m, parent, align) {
                let mx = it.margin[2] + it.margin[3];
                if it.stretch {
                    match known_line {
                        Some(l) => {
                            it.cross = clamp((l - mx).max(0.0), it.cmin, it.cmax);
                            it.fixed = true;
                        }
                        None if aspect > 0.0 => it.stretch = false,
                        None => {}
                    }
                }
                if it.basis.is_nan() && it.grow > 0.0 && !scroll_m && f.inner[m].is_some_and(f32::is_finite) {
                    it.basis = pad_border(child_style, m);
                }
                if it.basis.is_nan() {
                    it.basis = if it.fixed && aspect > 0.0 {
                        if m == 0 { it.cross * aspect } else { it.cross / aspect }
                    } else {
                        let want = Want {
                            force: pick(m, None, it.fixed.then_some(it.cross)),
                            avail: pick(m, INF, sub(cross_avail, mx)),
                            parent,
                        };
                        let r = self.measure(c, ch, want);
                        it.scratch = r.slack[m];
                        r.size[m]
                    };
                }
                it.basis = it.basis.max(0.0);
                it.target = clamp(it.basis, it.min, it.max);
                if eligible {
                    sum += it.target + it.margin[0] + it.margin[1];
                    if it.grow != 0.0 {
                        eligible = grower.is_none() && it.grow == 1.0 && it.basis.to_bits() == it.target.to_bits();
                        grower = Some(self.eng.items.len());
                    }
                } else if scroll_m {
                    let w = it.target + it.margin[0] + it.margin[1];
                    scroll_used += if self.eng.items.len() > start { gap_m + w } else { w };
                    sum += w;
                    scroll_exact &= it.basis > 0.0 && it.basis.to_bits() == it.target.to_bits() && it.shrink.is_finite();
                }
                self.eng.items.push(it);
            }
            ch = next;
        }
        let end = self.eng.items.len();

        let break_at = if wrap { f.inner[m].unwrap_or(if m == 0 { f.avail[0] } else { INF }) } else { INF };
        let first_line = if fixed_line {
            (end, 0.0)
        } else if scroll_m {
            (end, scroll_used)
        } else {
            self.line(start, end, break_at, gap_m)
        };
        let mut main_slack = 0.0f32;
        let main = match f.inner[m] {
            Some(v) => v,
            None => {
                let mut longest = 0.0f32;
                let mut i = start;
                while i < end {
                    let (j, used) = if i == start { first_line } else { self.line(i, end, break_at, gap_m) };
                    longest = longest.max(used);
                    i = j;
                }
                if !wrap {
                    main_slack = self.eng.items[start..end].iter().map(|it| it.scratch).sum();
                }
                let fit = if m == 0 { longest.min(f.avail[0]) } else { longest };
                let v = clamp(fit, f.min[m], f.max[m]);
                main_slack = (main_slack - (longest - v).max(0.0)).max(0.0);
                v
            }
        };

        if f.origin.is_none()
            && f.inner[m].is_none()
            && known_line.is_some()
            && self.eng.items[start..end].iter().all(|it| it.fixed)
        {
            let mut out = Sized::default();
            out.size[m] = main;
            out.slack[m] = main_slack;
            out.size[x] = if start < end { known_line.unwrap_or_default() } else { 0.0 };
            return out;
        }

        let o = f.origin;
        let mut cursor = 0.0f32;
        let mut lines = 0;
        let mut cross_slack = 0.0f32;
        let mut i = start;
        while i < end {
            let (j, used) = if i == start { first_line } else { self.line(i, end, break_at, gap_m) };
            let gaps = gap_m * (j - i - 1) as f32;
            let space = if scroll_m { main.max(used) } else { main };
            let available = space - gaps;
            if eligible
                && let Some(k) = grower
                && sum.is_finite()
                && available.is_finite()
                && sum < available
                && let it = &mut self.eng.items[k]
                && let t = it.basis + (available - sum)
                && t.is_finite()
            {
                it.target = clamp(t, it.min, it.max).max(0.0);
            } else if !(eligible && grower.is_none() && sum.is_finite() && available.is_finite() && sum < available
                || scroll_exact && i == start && j == end && sum == available && sum.is_finite())
            {
                resolve_flexible(&mut self.eng.items[i..j], available);
            }
            let place = |it: &mut Item, origin: [f32; 2], line: f32, pos: &mut f32, extra: f32, cross: f32| {
                *pos += it.margin[0];
                let outer = cross + it.margin[2] + it.margin[3];
                let off = match it.align {
                    Align::Center => (line - outer) / 2.0,
                    Align::End => line - outer,
                    Align::Start | Align::Stretch => 0.0,
                } + it.margin[2];
                let p = pick(m, origin[m] + *pos, origin[x] + cursor + off);
                let sz = pick(m, it.target, cross);
                let rect = Rect::new(p[0], p[1], sz[0], sz[1]);
                let mend = pick(m, it.margin[1], it.margin[3]);
                *pos += it.target + it.margin[1] + gap_m + extra;
                it.place(rect, mend);
            };
            let immediate = match (o, known_line, justify) {
                (Some(origin), Some(line), Justify::Start) => Some((origin, line)),
                _ => None,
            };
            let mut pos = 0.0;
            let mut line_cross = 0.0f32;
            let mut floor = 0.0f32;
            for k in i..j {
                let it = self.eng.items[k];
                let mx = it.margin[2] + it.margin[3];
                let (cross, slack) = if it.fixed {
                    (it.cross, 0.0)
                } else if it.cross > 0.0 {
                    let aspect = it.cross;
                    let v = if m == 0 { it.target / aspect } else { it.target * aspect };
                    (clamp(v, it.cmin, it.cmax), 0.0)
                } else {
                    let want = Want {
                        force: pick(m, Some(it.target), None),
                        avail: pick(m, INF, sub(cross_avail, mx)),
                        parent,
                    };
                    let r = self.measure(c, it.node, want);
                    (r.size[x], r.slack[x])
                };
                if let Some((origin, line)) = immediate {
                    place(&mut self.eng.items[k], origin, line, &mut pos, 0.0, cross);
                } else if o.is_some() {
                    self.eng.items[k].scratch = cross;
                }
                line_cross = line_cross.max(cross + mx);
                floor = floor.max(cross + mx - slack);
            }
            let line = match known_line {
                Some(v) => v,
                None if scroll_x && !wrap => f.inner[x].map_or(line_cross, |v| v.max(line_cross)),
                None => line_cross,
            };
            if let Some(origin) = o
                && immediate.is_none()
            {
                let mut used = gaps;
                for it in &mut self.eng.items[i..j] {
                    if it.stretch && !it.fixed {
                        it.scratch = clamp((line - it.margin[2] - it.margin[3]).max(0.0), it.cmin, it.cmax);
                    }
                    used += it.target + it.margin[0] + it.margin[1];
                }
                let (mut pos, extra) = justify_offsets(justify, space - used, j - i);
                for it in &mut self.eng.items[i..j] {
                    let cross = it.scratch;
                    place(it, origin, line, &mut pos, extra, cross);
                }
            }
            cross_slack = line_cross - floor;
            cursor += line;
            lines += 1;
            if j < end {
                cursor += gap_x;
            }
            i = j;
        }
        if scroll_exact && m == 1 && s.overflow == Overflow::ScrollY && o.is_some() && start < end {
            let gaps = gap_m * (end - start - 1) as f32;
            let available = main.max(scroll_used) - gaps;
            if sum <= available && available.is_finite()
                && let Some(a) = ScrollTail::capture(c.tree, idx, &self.eng.items[start..end], gaps)
            { self.eng.tail = a; }
        }
        let mut out = Sized::default();
        out.size[m] = main;
        out.size[x] = cursor;
        out.slack[m] = main_slack;
        out.slack[x] = if lines == 1 { cross_slack.max(0.0) } else { 0.0 };
        out
    }

    /// The items from `i` that fit on one line, as (end, outer length with gaps).
    fn line(&self, i: usize, end: usize, break_at: f32, gap: f32) -> (usize, f32) {
        let mut used = 0.0;
        let mut j = i;
        while j < end {
            let it = &self.eng.items[j];
            let w = it.target + it.margin[0] + it.margin[1];
            let add = if j > i { gap + w } else { w };
            if j > i && used + add > break_at + EPS {
                break;
            }
            used += add;
            j += 1;
        }
        (j, used)
    }

    /// Lays out a stack's children, each against the whole content box. Pushes them onto `items`
    /// with rects when `f.origin` is set. Returns the content size.
    fn stack(&mut self, c: Ctx, idx: u32, f: Frame) -> Sized {
        let s = &c.tree.nodes[idx as usize].style;
        let scroll = [scrolls(s.overflow, 0), scrolls(s.overflow, 1)];
        let align = s.align;
        let mut content = [0.0f32; 2];
        let mut floor = [0.0f32; 2];
        let mut ch = c.tree.nodes[idx as usize].first_child;
        while ch != NONE {
            let next = c.tree.nodes[ch as usize].next;
            if self.style_of(c, ch).position != Position::Absolute {
                let p = self.stack_child(c, ch, f.inner, f.avail, scroll, align);
                for a in 0..2 {
                    let outer = p.size.size[a] + p.margin[2 * a] + p.margin[2 * a + 1];
                    content[a] = content[a].max(outer);
                    floor[a] = floor[a].max(outer - p.size.slack[a]);
                }
                if let Some(o) = f.origin {
                    let inner = [f.inner[0].unwrap_or(0.0), f.inner[1].unwrap_or(0.0)];
                    let rect = place_in(&p, o, inner, scroll);
                    let mut it = Item { node: ch, ..Item::default() };
                    it.place(rect, [p.margin[1], p.margin[3]]);
                    self.eng.items.push(it);
                }
            }
            ch = next;
        }
        Sized { size: content, slack: [(content[0] - floor[0]).max(0.0), (content[1] - floor[1]).max(0.0)] }
    }

    /// Measures a stack child (or a root) against a content box of `inner`.
    fn stack_child(&mut self, c: Ctx, child: u32, inner: [Option<f32>; 2], avail: [f32; 2], scroll: [bool; 2], align: Align) -> Placed {
        let mut force = [None; 2];
        let mut room = [0.0; 2];
        let mut margin = [0.0; 4];
        let al;
        {
            let s = self.style_of(c, child);
            al = s.align_self.unwrap_or(align);
            let mut stretched = [false; 2];
            for a in 0..2 {
                let (m0, m1) = edges(s.margin, a);
                (margin[2 * a], margin[2 * a + 1]) = (m0, m1);
                let (mn, mx) = limits(s, a, inner[a]);
                force[a] = resolve(axis_len(s, a), inner[a]).map(|v| clamp(v, mn, mx));
                if force[a].is_none()
                    && al == Align::Stretch
                    && !scroll[a]
                    && let Some(v) = inner[a]
                {
                    force[a] = Some(clamp((v - m0 - m1).max(0.0), mn, mx));
                    stretched[a] = true;
                }
                room[a] = if scroll[a] { INF } else { sub(inner[a].unwrap_or(avail[a]), m0 + m1) };
            }
            if s.aspect > 0.0 && s.aspect.is_finite() {
                if stretched[1] && force[0].is_some() {
                    force[1] = None;
                } else if stretched[0] && force[1].is_some() {
                    force[0] = None;
                }
            }
        }
        let size = self.measure(c, child, Want { force, avail: room, parent: inner });
        Placed { size, margin, align: al }
    }

    /// Where an absolute child goes in its parent's padding box, and its right and bottom margins.
    fn absolute(&mut self, c: Ctx, child: u32, pbox: Rect) -> (Rect, [f32; 2]) {
        let parent = [Some(pbox.w), Some(pbox.h)];
        let room = [pbox.w, pbox.h];
        let mut force = [None; 2];
        let mut avail = [0.0; 2];
        let mut ins = [(None, None); 2];
        let mut mg = [(0.0, 0.0); 2];
        let center;
        {
            let s = self.style_of(c, child);
            center = [s.flags & Style::CENTER_X != 0, s.flags & Style::CENTER_Y != 0];
            for a in 0..2 {
                ins[a] = inset_edges(s.inset, a);
                mg[a] = edges(s.margin, a);
                let (mn, mx) = limits(s, a, parent[a]);
                let (st, en) = ins[a];
                let m = mg[a].0 + mg[a].1;
                force[a] = resolve(axis_len(s, a), parent[a]).map(|v| clamp(v, mn, mx));
                if force[a].is_none()
                    && let (Some(st), Some(en)) = (st, en)
                {
                    force[a] = Some(clamp((room[a] - st - en - m).max(0.0), mn, mx));
                }
                avail[a] = (room[a] - st.unwrap_or(0.0) - en.unwrap_or(0.0) - m).max(0.0);
            }
        }
        let r = self.measure(c, child, Want { force, avail, parent });
        let origin = [pbox.x, pbox.y];
        let mut pos = [0.0; 2];
        for a in 0..2 {
            let (m0, m1) = mg[a];
            let size = r.size[a];
            pos[a] = match ins[a] {
                _ if center[a] => origin[a] + (room[a] - size - m0 - m1) / 2.0 + m0,
                (Some(st), _) => origin[a] + st + m0,
                (None, Some(en)) => origin[a] + room[a] - en - m1 - size,
                (None, None) => origin[a] + m0,
            };
        }
        (Rect::new(pos[0], pos[1], r.size[0], r.size[1]), [mg[0].1, mg[1].1])
    }
}

/// Sets each item's `target` so the line fills `space` (CSS flexbox 9.7). When the line is too
/// long, scrollable content is squeezed first, then everything shrinks by `shrink` × basis.
fn resolve_flexible(items: &mut [Item], space: f32) {
    let sum: f32 = items.iter().map(|it| it.target + it.margin[0] + it.margin[1]).sum();
    if sum == space
        && sum.is_finite()
        && items.iter().all(|it| it.basis > 0.0 && it.basis.to_bits() == it.target.to_bits() && it.shrink.is_finite())
    {
        return;
    }
    let growing = sum < space;
    if sum > space {
        let give = |it: &Item| if it.shrink > 0.0 { it.scratch.min(it.target - it.min).max(0.0) } else { 0.0 };
        let cap: f32 = items.iter().map(give).sum();
        if cap > 0.0 {
            let deficit = sum - space;
            let take = (deficit / cap).min(1.0);
            for it in items.iter_mut() {
                it.target -= give(it) * take;
                it.basis = it.target;
            }
            if deficit <= cap {
                return;
            }
        }
    }
    let mut any_unfrozen = false;
    let mut used = -0.0_f32;
    let mut factors = -0.0_f32;
    let mut scaled = -0.0_f32;
    for it in items.iter_mut() {
        let factor = if growing { it.grow } else { it.shrink };
        it.frozen = factor == 0.0 || (growing && it.basis > it.target) || (!growing && it.basis < it.target);
        used += (if it.frozen { it.target } else { it.basis }) + it.margin[0] + it.margin[1];
        if !it.frozen {
            any_unfrozen = true;
            if growing {
                factors += it.grow;
            } else {
                factors += it.shrink;
                scaled += it.shrink * it.basis;
            }
        }
    }
    let initial = space - used;
    let mut remaining = initial;
    while any_unfrozen {
        let mut free = remaining;
        if factors < 1.0 && (initial * factors).abs() < free.abs() {
            free = initial * factors;
        }
        let factor = |it: &Item| if growing { it.grow } else { it.shrink };
        let target = |basis: f32, factor: f32| {
            if growing {
                basis + free * factor / factors
            } else if scaled > 0.0 {
                basis + free * factor * basis / scaled
            } else {
                basis
            }
        };
        let apply = |it: &mut Item, t: f32, total: &mut f32| {
            let v = clamp(t, it.min, it.max).max(0.0);
            it.scratch = v - t;
            it.target = v;
            *total += it.scratch;
        };
        let scalar = |items: &mut [Item], total: &mut f32| {
            for it in items.iter_mut().filter(|it| !it.frozen) {
                let t = target(it.basis, factor(it));
                apply(it, t, total);
            }
        };
        let mut total = 0.0;
        let (chunks, rest) = items.as_chunks_mut::<4>();
        for chunk in chunks {
            if chunk.iter().any(|it| it.frozen) {
                scalar(chunk, &mut total);
                continue;
            }
            let bases: [f32; 4] = std::array::from_fn(|i| chunk[i].basis);
            let weights: [f32; 4] = std::array::from_fn(|i| factor(&chunk[i]));
            #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
            let targets = if growing || scaled > 0.0 {
                use core::arch::aarch64::{vaddq_f32, vdivq_f32, vdupq_n_f32, vld1q_f32, vmulq_f32, vst1q_f32};
                let mut out = [0.0; 4];
                // SAFETY: NEON is enabled. Both inputs have four initialized f32s, and out is a
                // separate, writable four-f32 array. Keep the scalar target's operation order.
                unsafe {
                    let basis = vld1q_f32(bases.as_ptr());
                    let weight = vld1q_f32(weights.as_ptr());
                    let product = vmulq_f32(vdupq_n_f32(free), weight);
                    let (numerator, divisor) = if growing {
                        (product, factors)
                    } else {
                        (vmulq_f32(product, basis), scaled)
                    };
                    let delta = vdivq_f32(numerator, vdupq_n_f32(divisor));
                    vst1q_f32(out.as_mut_ptr(), vaddq_f32(basis, delta));
                }
                out
            } else {
                bases
            };
            #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
            let targets: [f32; 4] = std::array::from_fn(|i| target(bases[i], weights[i]));
            for (it, t) in chunk.iter_mut().zip(targets) {
                apply(it, t, &mut total);
            }
        }
        scalar(rest, &mut total);
        if total.abs() < 1e-4 {
            break;
        }
        any_unfrozen = false;
        used = -0.0;
        factors = -0.0;
        scaled = -0.0;
        for it in items.iter_mut() {
            if !it.frozen && ((total > 0.0 && it.scratch > 0.0) || (total < 0.0 && it.scratch < 0.0)) {
                it.frozen = true;
            }
            used += (if it.frozen { it.target } else { it.basis }) + it.margin[0] + it.margin[1];
            if !it.frozen {
                any_unfrozen = true;
                if growing {
                    factors += it.grow;
                } else {
                    factors += it.shrink;
                    scaled += it.shrink * it.basis;
                }
            }
        }
        remaining = space - used;
    }
}

/// Offset of the first item and extra space after each, for `free` leftover space.
fn justify_offsets(j: Justify, free: f32, n: usize) -> (f32, f32) {
    let n = n as f32;
    match j {
        Justify::Start => (0.0, 0.0),
        Justify::Center => (free / 2.0, 0.0),
        Justify::End => (free, 0.0),
        Justify::Between if free > 0.0 && n > 1.0 => (0.0, free / (n - 1.0)),
        Justify::Around if free > 0.0 => (free / (2.0 * n), free / n),
        Justify::Evenly if free > 0.0 => (free / (n + 1.0), free / (n + 1.0)),
        Justify::Between | Justify::Around | Justify::Evenly => (0.0, 0.0),
    }
}

/// A placed child's border box inside a content box at `origin` of size `inner`.
fn place_in(p: &Placed, origin: [f32; 2], inner: [f32; 2], scroll: [bool; 2]) -> Rect {
    let mut pos = [0.0; 2];
    for a in 0..2 {
        let (m0, m1) = (p.margin[2 * a], p.margin[2 * a + 1]);
        let mut free = inner[a] - (p.size.size[a] + m0 + m1);
        if scroll[a] {
            free = free.max(0.0);
        }
        pos[a] = origin[a]
            + m0
            + match p.align {
                Align::Center => free / 2.0,
                Align::End => free,
                Align::Start | Align::Stretch => 0.0,
            };
    }
    Rect::new(pos[0], pos[1], p.size.size[0], p.size.size[1])
}

/// The memo key for a measurement: what the result can depend on, with irrelevant inputs blanked.
/// The room across counts and the room down doesn't: no measurement reads it, it's only passed on.
fn memo_key(s: &Style, size: &[Option<f32>; 2], want: &Want) -> [u32; 5] {
    let bits = |v: Option<f32>| v.map_or(NO, f32::to_bits);
    let mut k = [bits(size[0]), bits(size[1]), NO, NO, NO];
    if size[0].is_none() {
        k[2] = want.avail[0].to_bits();
    }
    for a in 0..2 {
        if size[a].is_none() && (matches!(axis_min(s, a), Len::Frac(_)) || matches!(axis_max(s, a), Len::Frac(_))) {
            k[3 + a] = bits(want.parent[a]);
        }
    }
    k
}

/// Place a non-scrolling leaf whose only bounds are its own border box.
fn place_leaf(t: &mut Tree, idx: u32, rect: Rect) -> Rect {
    let bounds = if rect.w >= 1e30 { EVERYWHERE } else { rect };
    t.rects[idx as usize] = rect;
    t.bounds[idx as usize] = bounds;
    bounds
}

/// An effect draws a node, and all it holds, away from where it's placed here, so neither the node
/// nor anything holding it is ever skipped. One pass over a tree that has any, for no arranging path to ask.
#[cold]
#[inline(never)]
fn effect_bounds(t: &mut Tree) {
    for i in 0..t.nodes.len() as u32 {
        if !t.effect(i) { continue; }
        let mut j = i;
        while j != NONE && t.bounds[j as usize].w < 1e30 {
            t.bounds[j as usize] = EVERYWHERE;
            j = t.nodes[j as usize].parent;
        }
    }
}

/// The smallest rect holding both.
fn cover(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect::new(x, y, (a.x + a.w).max(b.x + b.w) - x, (a.y + a.h).max(b.y + b.h) - y)
}

/// Fills in the missing dimension from `aspect` (width / height) when exactly one is known.
fn apply_aspect(aspect: f32, size: &mut [Option<f32>; 2], lim: &[[f32; 2]; 2]) {
    if !(aspect > 0.0 && aspect.is_finite()) {
        return;
    }
    match *size {
        [Some(w), None] => size[1] = Some(clamp(w / aspect, lim[1][0], lim[1][1])),
        [None, Some(h)] => size[0] = Some(clamp(h * aspect, lim[0][0], lim[0][1])),
        _ => {}
    }
}

/// `[x, y]` from a main-axis and a cross-axis value.
fn pick<T>(m: usize, main: T, cross: T) -> [T; 2] {
    if m == 0 { [main, cross] } else { [cross, main] }
}

fn axis_len(s: &Style, a: usize) -> Len {
    if a == 0 { s.w } else { s.h }
}

fn axis_min(s: &Style, a: usize) -> Len {
    if a == 0 { s.min_w } else { s.min_h }
}

fn axis_max(s: &Style, a: usize) -> Len {
    if a == 0 { s.max_w } else { s.max_h }
}

/// Start and end of a top/right/bottom/left array along axis `a`.
fn edges(e: [f32; 4], a: usize) -> (f32, f32) {
    if a == 0 { (e[3], e[1]) } else { (e[0], e[2]) }
}

fn inset_edges(e: Insets4, a: usize) -> (Option<f32>, Option<f32>) {
    if a == 0 { (e.get(3), e.get(1)) } else { (e.get(0), e.get(2)) }
}

fn pad_border(s: &Style, a: usize) -> f32 {
    let (p0, p1) = edges(s.pad, a);
    let (b0, b1) = edges(s.border, a);
    p0 + p1 + b0 + b1
}

/// `r` minus a top/right/bottom/left inset, never negative.
fn shrink_rect(r: Rect, e: [f32; 4]) -> Rect {
    Rect::new(r.x + e[3], r.y + e[0], (r.w - e[1] - e[3]).max(0.0), (r.h - e[0] - e[2]).max(0.0))
}

fn resolve(l: Len, parent: Option<f32>) -> Option<f32> {
    match l {
        Len::Px(v) => Some(v.max(0.0)),
        Len::Frac(f) => parent.map(|p| (f * p).max(0.0)),
        Len::Auto => None,
    }
}

/// Min and max along axis `a`: min defaults to 0, max to unbounded.
fn limits(s: &Style, a: usize, parent: Option<f32>) -> (f32, f32) {
    (resolve(axis_min(s, a), parent).unwrap_or(0.0), resolve(axis_max(s, a), parent).unwrap_or(INF))
}

/// Max first, then min, so min wins when the two conflict (as in CSS).
fn clamp(v: f32, min: f32, max: f32) -> f32 {
    v.min(max).max(min)
}

fn sub(room: f32, v: f32) -> f32 {
    (room - v).max(0.0)
}

fn finite(v: f32) -> f32 {
    if v.is_finite() && v > 0.0 { v } else { 0.0 }
}

fn scrolls(o: Overflow, a: usize) -> bool {
    matches!((o, a), (Overflow::Scroll, _) | (Overflow::ScrollX, 0) | (Overflow::ScrollY, 1))
}

/// State before a vertical scroller's last card. Flex adds gaps in two
/// different orders, so keep both prefix sums, not just the last y.
#[derive(Default, Clone, Copy)]
struct ScrollTail {
    laid: u64,
    node: u32,
    extent: f32,
    used: f32,
    sum: f32,
    gaps: f32,
}

impl ScrollTail {
    /// Called only on a single, unsqueezed scroll line with exact bases.
    /// A stretched window root (or a grower in a definite row/column)
    /// doesn't contribute its content height to its own placement.
    fn capture(t: &Tree, idx: u32, items: &[Item], gaps: f32) -> Option<Self> {
        let root = t.nodes.get(t.root as usize)?;
        let n = &t.nodes[idx as usize];
        let s = &n.style;
        if items.len() < 2 || !t.embedded.is_empty() || s.justify != Justify::Start
            || root.style.aspect != 0.0 || root.style.align_self.unwrap_or(Align::Stretch) != Align::Stretch
        { return None; }
        if idx != t.root {
            let p = &root.style;
            if n.parent != t.root || !matches!(root.kind(t), Kind::Box) || p.dir == Dir::Stack || p.flags & Style::WRAP != 0
                || !matches!(p.overflow, Overflow::Visible | Overflow::Clip) || !s.grow.is_finite() || s.grow <= 0.0 || s.aspect != 0.0
                || s.position != Position::Relative || s.align_self.unwrap_or(p.align) != Align::Stretch
                || !t.rects[t.root as usize].w.is_finite() || !t.rects[t.root as usize].h.is_finite()
            { return None; }
        }
        let (&last, prefix) = items.split_last()?;
        let card = &t.nodes[last.node as usize].style;
        if last.node != n.last_child || last.grow != 0.0 || !last.fixed || card.h != Len::Auto || card.aspect != 0.0 {
            return None;
        }
        let mut a = Self { laid: t.laid, node: idx, gaps, sum: -0.0, ..Self::default() };
        let pbox = shrink_rect(t.rects[idx as usize], s.border);
        let mut ch = n.first_child;
        for (i, it) in prefix.iter().enumerate() {
            if ch != it.node || it.grow != 0.0 { return None; }
            let node = &t.nodes[ch as usize];
            let (r, mend) = it.placement();
            let h = it.target + node.style.margin[0] + mend[1];
            a.used += if i == 0 { h } else { s.gap_y + h };
            a.sum += h;
            a.extent = a.extent.max(r.y + r.h + mend[1] - pbox.y);
            ch = node.next;
        }
        (ch == last.node).then_some(a)
    }
}

impl Pass<'_> {
    /// BuildDiff proves the same links, styles and kinds. If all changed
    /// strings belong to the last card, the old x, y and width still hold
    /// unless flex would distribute a rounding deficit across the line.
    fn patch_tail(&mut self, owner: u32) -> bool {
        let a = self.eng.tail;
        let k = &self.eng.entered[owner as usize];
        if a.laid == 0 || k.laid != a.laid { return false; }
        let tree = self.slots[owner as usize].tree.as_deref().unwrap();
        let Some((laid, dirty, false)) = tree.pending_layout() else { return false };
        if laid != a.laid || self.eng.memo_len + tree.nodes.len() > self.eng.memo.len() { return false; }
        let i = a.node as usize;
        let last = tree.nodes[i].last_child;
        for &d in dirty {
            let mut j = d;
            for _ in 0..tree.nodes.len() {
                if j == last { break; }
                if j == NONE || j == a.node { return false; }
                j = tree.nodes[j as usize].parent;
            }
            if j != last { return false; }
        }
        let mut tree = self.slots[owner as usize].tree.take().unwrap();
        let s = &tree.nodes[i].style;
        let p = shrink_rect(tree.rects[i], s.border);
        let c = shrink_rect(p, s.pad);
        let m = tree.nodes[last as usize].style.margin;
        let mut r = tree.rects[last as usize];
        let want = Want { force: [Some(r.w), None], avail: [sub(c.w, m[3] + m[1]), INF], parent: [Some(c.w), Some(c.h)] };
        let base = self.eng.memo_len;
        let root = k.mount.is_none();
        r.h = self.measure(Ctx { tree: &tree, base, owner }, last, want).size[1];
        let h = r.h + m[0] + m[2];
        let available = c.h.max(a.used + (s.gap_y + h)) - a.gaps;
        if r.h <= 0.0 || !available.is_finite() || !(a.sum + h).is_finite() || a.sum + h > available {
            self.slots[owner as usize].tree = Some(tree);
            if root { self.eng.begin(self.slots.len()); }
            return false;
        }
        let extent = a.extent.max(r.y + r.h + m[2] - p.y);
        let height = (extent + s.pad[2]).max(p.h);
        self.eng.memo_len += tree.nodes.len();
        self.eng.widths = None;
        self.eng.widths_tried = false;
        self.arrange(&mut tree, base, owner, last, r);
        tree.scroll_size[i].h = height;
        tree.laid_out(STAMPS.fetch_add(1, Relaxed), self.eng.epoch);
        self.eng.tail = ScrollTail { laid: tree.laid, ..a };
        let k = &mut self.eng.entered[owner as usize];
        (k.serial, k.laid, k.pass, k.at) = (tree.serial, tree.laid, self.eng.pass, LIVE);
        k.content = tree.layout_content();
        self.eng.memo_root = if k.mount.is_some() { 0 } else { tree.laid };
        self.slots[owner as usize].tree = Some(tree);
        true
    }
}

/// A column with definite cross size never asks a stretched, explicitly tall row about
/// its descendants. Prove the width stays definite through every ancestor, including
/// intrinsic-height questions. A change to the boundary itself must use the full pass.
fn rigid_row(t: &Tree, idx: u32) -> Option<u32> {
    if matches!(t.nodes[idx as usize].kind(t), Kind::Box) { return None; }
    let mut i = t.nodes[idx as usize].parent;
    let mut boundary = None;
    for _ in 0..t.nodes.len() {
        let n = t.nodes.get(i as usize)?;
        let s = &n.style;
        if boundary.is_none() {
            if !matches!(n.kind(t), Kind::Box) || s.dir != Dir::Row || !matches!(s.h, Len::Px(h) if h.is_finite())
                || !matches!(s.overflow, Overflow::Visible | Overflow::Clip) || s.min_h != Len::Auto || s.grow != 0.0
            {
                i = n.parent;
                continue;
            }
            boundary = Some(i);
        } else if !matches!(n.kind(t), Kind::Box) || s.dir != Dir::Col || scrolls(s.overflow, 0) {
            return None;
        }
        if s.flags & Style::WRAP != 0 || s.position == Position::Absolute || s.aspect != 0.0 {
            return None;
        }
        if i == t.root {
            return (s.w != Len::Auto || s.align_self.unwrap_or(Align::Stretch) == Align::Stretch).then_some(boundary?);
        }
        let parent = &t.nodes.get(n.parent as usize)?.style;
        if s.w == Len::Auto && s.align_self.unwrap_or(parent.align) != Align::Stretch { return None; }
        i = n.parent;
    }
    None
}

/// The old rect alone isn't sufficient evidence: the previous word could have shrunk to
/// exactly this width. Also compare the old max-content answer from the root's memo region.
fn same_intrinsic(t: &Tree, idx: u32, row: u32, eng: &mut LayoutEngine, measure: Measure, same_mono: bool) -> bool {
    let i = idx as usize;
    let n = &t.nodes[i];
    let s = &n.style;
    if n.parent != row || n.first_child != NONE || !matches!(n.kind(t), Kind::Text(_))
        || s.position == Position::Absolute || s.aspect != 0.0 || s.w != Len::Auto
    { return false; }
    if s.grow > 0.0 {
        let parent = &t.nodes[row as usize].style;
        let inner = shrink_rect(shrink_rect(t.rects[row as usize], parent.border), parent.pad);
        if !inner.w.is_finite() || !pad_border(s, 0).is_finite() { return false; }
        if s.h != Len::Auto || s.align_self.unwrap_or(parent.align) == Align::Stretch { return true; }
        let r = t.rects[i];
        eng.measured += 1;
        let height = finite(measure(t, idx, sub(r.w, pad_border(s, 0))).h) + pad_border(s, 1);
        let (min, max) = limits(s, 1, Some(inner.h));
        return clamp(height, min, max).to_bits() == r.h.to_bits();
    }
    let m = &mut eng.memo[i];
    if s.h != Len::Auto || !m.has_natural { return false; }
    let old = m.natural;
    let new = if same_mono {
        old
    } else {
        eng.measured += 1;
        let size = measure(t, idx, INF);
        [finite(size.w), finite(size.h)]
    };
    m.set_natural(eng.pass, &mut eng.answers, new);
    m.direct_row = true;
    let r = t.rects[i];
    new.map(f32::to_bits) == old.map(f32::to_bits)
        && (r.w - pad_border(s, 0)).to_bits() == new[0].to_bits()
        && (r.h - pad_border(s, 1)).to_bits() == new[1].to_bits()
}

fn save_subtree(t: &Tree, idx: u32, out: &mut Vec<(u32, Rect, Rect, Size)>) {
    let i = idx as usize;
    out.push((idx, t.rects[i], t.bounds[i], t.scroll_size.get(i).copied().unwrap_or_default()));
    for ch in t.children(idx) { save_subtree(t, ch, out); }
}

fn same_rect(a: Rect, b: Rect) -> bool {
    [a.x, a.y, a.w, a.h].map(f32::to_bits) == [b.x, b.y, b.w, b.h].map(f32::to_bits)
}

fn propagate_bounds(t: &mut Tree, mut idx: u32) {
    while idx != t.root {
        idx = t.nodes[idx as usize].parent;
        let i = idx as usize;
        let overflow = t.nodes[i].style.overflow;
        if !matches!(overflow, Overflow::Visible | Overflow::Clip) { break; }
        let mut b = t.rects[i];
        for absolute in [false, true] {
            for ch in t.children(idx) {
                if (t.nodes[ch as usize].style.position == Position::Absolute) == absolute {
                    b = cover(b, t.bounds[ch as usize]);
                }
            }
        }
        if b.w >= 1e30 { b = EVERYWHERE; } else if overflow == Overflow::Clip { b = t.rects[i]; }
        if same_rect(t.bounds[i], b) { break; }
        t.bounds[i] = b;
    }
}

/// Compile the horizontal part of a stretched column tree. Heights (including the intrinsic
/// heights used in a column's flex basis) must be constant over the whole certified interval.
/// The program only exists for a window which actually resizes.
mod widths {
    use super::*;
    use std::collections::HashMap;
    use std::ops::Range;

    #[derive(Default)]
    pub(super) struct WidthProgram {
        min: f32,
        max: f32,
        lanes: Vec<Lane>,
        classes: Vec<WidthClass>,
        stretched: Vec<(u32, u32)>,
        runs: Vec<Run>,
        rows: Vec<Row>,
        suffix: Vec<u32>,
        folds: Vec<Fold>,
        kids: Vec<FoldChild>,
    }

    struct Lane {
        parent: usize,
        margin: f32,
        edges: [f32; 4],
        pb: f32,
        min: f32,
        max: f32,
        natural: f32,
        width: f32,
        pbox: f32,
        inner: f32,
        floor: f32,
    }

    /// Adjacent copies of one row expression, built in arena order with the
    /// grower and one trailing leaf last. No per-row index tape is needed.
    struct Run {
        nodes: Range<u32>,
        class: u32,
    }

    struct Row {
        node: u32,
        class: u32,
        grow: u32,
        suffix: u32,
    }

    struct FoldChild {
        node: u32,
        right: f32,
        count: u32,
    }

    struct Fold {
        node: u32,
        lane: u32,
        children: Range<usize>,
        scroll: bool,
        pbox_x: f32,
        pad_end: f32,
    }

    /// One copy per exact expression, not per row. The first position is relative to the
    /// content origin, so adding that origin back is the *last* operation, just as in flex.
    struct WidthClass {
        lane: usize,
        x: f32,
        origin: f32,
        gap: f32,
        gaps: f32,
        sum: f32,
        grow: usize,
        min: f32,
        max: f32,
        pb: f32,
        natural: f32,
        children: Vec<Step>,
        clip: bool,
        bounds: f32,
        target: f32,
    }

    #[derive(Clone, Copy)]
    struct Step {
        basis: f32,
        left: f32,
        right: f32,
        x: f32,
    }

    impl WidthClass {
        fn evaluate(&mut self, lane: &Lane) -> bool {
            let available = lane.inner - self.gaps;
            if self.sum >= available { return false; }
            if let Some(step) = self.children.get(self.grow) {
                self.target = clamp(step.basis + (available - self.sum), self.min, self.max).max(0.0);
                if sub(self.target, self.pb) < self.natural { return false; }
            }
            let mut pos = 0.0;
            let mut bound = lane.width;
            for (i, step) in self.children.iter_mut().enumerate() {
                pos += step.left;
                step.x = self.origin + pos;
                let w = if i == self.grow { self.target } else { step.basis };
                pos += w + step.right + self.gap + 0.0;
                bound = (self.x + bound).max(step.x + w) - self.x;
            }
            self.bounds = if self.clip { lane.width } else { bound };
            true
        }
    }

    #[derive(Default)]
    struct Compiler {
        program: WidthProgram,
        lanes: HashMap<[u32; 6], u32>,
        classes: HashMap<Vec<u32>, u32>,
        key: Vec<u32>,
        children: Vec<Step>,
        pending: Vec<FoldChild>,
    }

    impl WidthProgram {
        pub(super) fn compile(t: &Tree, memo: &[Memo], measure: Measure, measured: &mut u32) -> Option<Box<Self>> {
            let mut compiler = Compiler::default();
            let mut natural = |idx: u32, intrinsic: bool| {
                let m = &memo[idx as usize];
                if intrinsic && m.has_natural { return m.natural[0]; }
                *measured += 1;
                finite(measure(t, idx, INF).w)
            };
            compiler.visit(t, t.root, NONE, &mut natural)?;
            let mut p = compiler.program;
            const LIMIT: f32 = 1e20;
            if !p.evaluate(LIMIT).0 { return None; }
            let (mut lo, mut hi) = (0, LIMIT.to_bits());
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                if p.evaluate(f32::from_bits(mid)).0 { hi = mid; } else { lo = mid + 1; }
            }
            p.min = f32::from_bits(lo);
            (lo, hi) = (0, LIMIT.to_bits());
            while lo < hi {
                let mid = lo + (hi - lo).div_ceil(2);
                if p.evaluate(f32::from_bits(mid)).1 { lo = mid; } else { hi = mid - 1; }
            }
            p.max = f32::from_bits(lo);
            Some(Box::new(p))
        }

        fn evaluate(&mut self, width: f32) -> (bool, bool) {
            let (mut lower, mut upper) = (true, true);
            for i in 0..self.lanes.len() {
                let (parents, this) = self.lanes.split_at_mut(i);
                let l = &mut this[0];
                let (inner, floor) = if i == 0 { (width, width) } else {
                    let p = &parents[l.parent];
                    (p.inner, p.floor)
                };
                let [br, bl, pr, pl] = l.edges;
                l.width = sub(inner, l.margin);
                l.pbox = (l.width - br - bl).max(0.0);
                l.inner = (l.pbox - pr - pl).max(0.0);
                let smallest = sub(floor, l.margin);
                l.floor = l.inner.min(sub(smallest, l.pb));
                lower &= smallest >= l.min && sub(smallest, l.pb) >= l.natural;
                upper &= l.width <= l.max;
            }
            for c in &mut self.classes { lower &= c.evaluate(&self.lanes[c.lane]); }
            (lower, upper)
        }

        pub(super) fn patch(&mut self, t: &mut Tree, old: f32, width: f32) -> bool {
            let valid = self.min..=self.max;
            if !valid.contains(&old) || !valid.contains(&width) || self.evaluate(width) != (true, true) { return false; }
            let (rects, bounds) = (&mut t.rects, &mut t.bounds);
            for &(i, lane) in &self.stretched {
                let w = self.lanes[lane as usize].width;
                rects[i as usize].w = w;
                if bounds[i as usize].w < 1e30 { bounds[i as usize].w = w; }
            }
            for run in &self.runs {
                let c = &self.classes[run.class as usize];
                let (w, bound, target) = (self.lanes[c.lane].width, c.bounds, c.target);
                let grow = c.grow + 1;
                let x = c.children[grow].x;
                let stride = grow + 2;
                let nodes = run.nodes.start as usize..run.nodes.end as usize;
                for (tape, width) in [(&mut rects[nodes.clone()], w), (&mut bounds[nodes], bound)] {
                    let patch = |r: &mut [Rect]| {
                        r[0].w = width;
                        r[r.len() - 2].w = target;
                        r[r.len() - 1].x = x;
                    };
                    match stride {
                        3 => for r in tape.as_chunks_mut::<3>().0 { patch(r); },
                        4 => for r in tape.as_chunks_mut::<4>().0 { patch(r); },
                        _ => for r in tape.chunks_exact_mut(stride) { patch(r); },
                    }
                }
            }
            for row in &self.rows {
                let c = &self.classes[row.class as usize];
                rects[row.node as usize].w = self.lanes[c.lane].width;
                bounds[row.node as usize].w = c.bounds;
                if row.grow != NONE {
                    rects[row.grow as usize].w = c.target;
                    bounds[row.grow as usize].w = c.target;
                    for (&i, step) in self.suffix[row.suffix as usize..].iter().zip(&c.children[c.grow + 1..]) {
                        rects[i as usize].x = step.x;
                        bounds[i as usize].x = step.x;
                    }
                }
            }
            for f in &self.folds {
                let i = f.node as usize;
                let kids = &self.kids[f.children.clone()];
                if f.scroll {
                    let mut extent = 0.0f32;
                    for kid in kids {
                        let r = rects[kid.node as usize];
                        extent = extent.max(r.x + r.w + kid.right - f.pbox_x);
                    }
                    t.scroll_size[i].w = (extent + f.pad_end).max(self.lanes[f.lane as usize].pbox);
                } else {
                    let mut w = rects[i].w;
                    let x = rects[i].x;
                    for kid in kids {
                        let b = bounds[kid.node as usize];
                        for _ in 0..kid.count {
                            let next = (x + w).max(b.x + b.w) - x;
                            if next.to_bits() == w.to_bits() { break; }
                            w = next;
                        }
                    }
                    bounds[i].w = w;
                }
            }
            true
        }
    }

    fn supported(s: &Style) -> bool {
        s.position != Position::Absolute && s.aspect == 0.0 && s.flags & Style::WRAP == 0
            && !matches!(s.min_w, Len::Frac(_)) && !matches!(s.max_w, Len::Frac(_))
            && !matches!(s.h, Len::Frac(_)) && !matches!(s.min_h, Len::Frac(_)) && !matches!(s.max_h, Len::Frac(_))
            && [s.margin[1], s.margin[3], s.border[1], s.border[3], s.pad[1], s.pad[3], s.gap_x]
                .into_iter().all(|v| (0.0..=1e20).contains(&v))
    }

    impl Compiler {
        fn visit(&mut self, t: &Tree, idx: u32, parent: u32, natural: &mut impl FnMut(u32, bool) -> f32) -> Option<u32> {
            let n = &t.nodes[idx as usize];
            let s = &n.style;
            let mx = s.margin[3] + s.margin[1];
            if parent == NONE {
                if mx != 0.0 || !matches!(s.w, Len::Auto | Len::Frac(1.0)) || s.align_self.unwrap_or(Align::Stretch) != Align::Stretch
                    || (!matches!(s.h, Len::Frac(1.0)) && matches!(s.h, Len::Frac(_)))
                { return None; }
                if !supported(&Style { h: Len::Auto, ..*s }) { return None; }
            } else if !supported(s) || s.w != Len::Auto || s.align_self.unwrap_or(Align::Stretch) != Align::Stretch {
                return None;
            }
            let edges = [s.border[1], s.border[3], s.pad[1], s.pad[3]];
            let [br, bl, pr, pl] = edges.map(f32::to_bits);
            let p = &mut self.program;
            let lane = *self.lanes.entry([parent, mx.to_bits(), br, bl, pr, pl]).or_insert_with(|| {
                let id = p.lanes.len() as u32;
                p.lanes.push(Lane { parent: parent as usize, margin: mx, edges, pb: pad_border(s, 0),
                    min: 0.0, max: INF, natural: 0.0, width: 0.0, pbox: 0.0, inner: 0.0, floor: 0.0 });
                id
            });
            let (min, max) = limits(s, 0, None);
            let l = &mut p.lanes[lane as usize];
            l.min = l.min.max(min);
            l.max = l.max.min(max);
            match n.kind(t) {
                Kind::Text(_) if n.first_child == NONE && s.overflow == Overflow::Visible && s.lines == 0 => {
                    l.natural = l.natural.max(natural(idx, false));
                }
                Kind::Box if s.dir == Dir::Row && matches!(s.h, Len::Px(_)) => return self.row(t, idx, lane, natural),
                Kind::Box if s.dir == Dir::Col && s.align == Align::Stretch && !scrolls(s.overflow, 0) => {}
                _ => return None,
            }
            p.stretched.push((idx, lane));
            let scroll = s.overflow == Overflow::ScrollY;
            let fold = scroll || (s.overflow == Overflow::Visible && n.first_child != NONE && t.bounds[idx as usize].w < 1e30);
            let base = self.pending.len();
            let mut previous = NONE;
            for ch in t.children(idx) {
                let class = self.visit(t, ch, lane, natural)?;
                if !fold { continue; }
                let right = t.nodes[ch as usize].style.margin[1];
                if class != NONE && class == previous && let Some(last) = self.pending.last_mut()
                    && (!scroll || last.right.to_bits() == right.to_bits())
                {
                    last.count += 1;
                } else {
                    self.pending.push(FoldChild { node: ch, right, count: 1 });
                }
                previous = class;
            }
            if fold {
                let p = &mut self.program;
                let start = p.kids.len();
                p.kids.extend(self.pending.drain(base..));
                p.folds.push(Fold { node: idx, lane, children: start..p.kids.len(), scroll,
                    pbox_x: t.rects[idx as usize].x + s.border[3], pad_end: s.pad[1] });
            }
            Some(NONE)
        }

        fn row(&mut self, t: &Tree, idx: u32, lane: u32, natural: &mut impl FnMut(u32, bool) -> f32) -> Option<u32> {
            let s = &t.nodes[idx as usize].style;
            if !matches!(s.overflow, Overflow::Visible | Overflow::Clip) || s.justify != Justify::Start { return None; }
            let p = &mut self.program;
            let x = t.rects[idx as usize].x;
            let origin = x + s.border[3] + s.pad[3];
            let mut sum = -0.0f32;
            let mut grow = usize::MAX;
            let (mut min, mut max, mut pb, mut need) = (0.0, INF, 0.0, 0.0);
            let mut row = Row { node: idx, class: 0, grow: NONE, suffix: p.suffix.len() as u32 };
            let mut packed = true;
            self.key.clear();
            self.children.clear();
            for ch in t.children(idx) {
                packed &= ch as usize == idx as usize + 1 + self.children.len();
                let n = &t.nodes[ch as usize];
                let st = &n.style;
                if n.first_child != NONE || !matches!(n.kind(t), Kind::Text(_) | Kind::Image(ImageSrc::Symbol(_)) | Kind::Box)
                    || !supported(st) || !matches!(st.overflow, Overflow::Visible | Overflow::Clip) || matches!(st.w, Len::Frac(_))
                { return None; }
                let (it, _) = Pass::flex_item(st, ch, 0, [None; 2], s.align)?;
                let leaf_width = |intrinsic, natural: &mut dyn FnMut(u32, bool) -> f32| {
                    if matches!(n.kind(t), Kind::Box) { 0.0 } else { natural(ch, intrinsic) }
                };
                let basis = if it.grow != 0.0 {
                    if row.grow != NONE || it.grow != 1.0 || st.lines != 0 { return None; }
                    grow = self.children.len();
                    row.grow = ch;
                    (min, max, pb) = (it.min, it.max, pad_border(st, 0));
                    need = leaf_width(false, natural);
                    let b = if it.basis.is_nan() { pb } else { it.basis };
                    if clamp(b, min, max).to_bits() != b.to_bits() { return None; }
                    b
                } else {
                    if row.grow != NONE { p.suffix.push(ch); }
                    let b = if it.basis.is_nan() { leaf_width(true, natural) + pad_border(st, 0) } else { it.basis };
                    clamp(b, it.min, it.max)
                };
                let [left, right, ..] = it.margin;
                sum += basis + left + right;
                self.key.extend([basis, left, right].map(f32::to_bits));
                self.children.push(Step { basis, left, right, x: 0.0 });
            }
            if !sum.is_finite() || self.children.is_empty() { return None; }
            let gaps = s.gap_x * (self.children.len() - 1) as f32;
            self.key.extend([lane, grow as u32, s.overflow as u32]);
            self.key.extend([x, origin, s.gap_x, gaps, sum, min, max, pb].map(f32::to_bits));
            row.class = if let Some(&id) = self.classes.get(&self.key) {
                let c = &mut p.classes[id as usize];
                c.natural = c.natural.max(need);
                id
            } else {
                let id = p.classes.len() as u32;
                self.classes.insert(self.key.clone(), id);
                p.classes.push(WidthClass { lane: lane as usize, x, origin, gap: s.gap_x, gaps, sum, grow, min, max,
                    pb, natural: need, children: self.children.clone(), clip: s.overflow == Overflow::Clip, bounds: 0.0, target: 0.0 });
                id
            };
            let class = row.class;
            if packed && row.grow != NONE && grow + 2 == self.children.len() {
                p.suffix.pop();
                let end = idx + 1 + self.children.len() as u32;
                if let Some(last) = p.runs.last_mut() && last.class == row.class && last.nodes.end == idx {
                    last.nodes.end = end;
                } else {
                    p.runs.push(Run { nodes: idx..end, class: row.class });
                }
            } else {
                p.rows.push(row);
            }
            Some(class)
        }
    }
}

/// A vertical pane of fixed-height lines. Unlike a general WidthProgram,
/// only the row and (optionally) its last span respond to width. Store the
/// expression in each row's unused Memo, not a table of every token.
#[derive(Default)]
struct SpanColumn {
    laid: u64,
    pane: u32,
    fixed: f32,
    min: f32,
    right: f32,
    grow: bool,
}

impl SpanColumn {
    fn compile(t: &Tree, memo: &mut [Memo], measure: Measure, measured: &mut u32) -> Option<Self> {
        let plain = |s: &Style| {
            s.position == Position::Relative && s.aspect == 0.0 && s.flags & Style::WRAP == 0
                && s.align_self.is_none() && s.margin.map(f32::to_bits) == [0; 4]
                && s.border.map(f32::to_bits) == [0; 4] && s.pad.map(f32::to_bits) == [0; 4]
                && matches!((s.min_w, s.min_h, s.max_w, s.max_h), (Len::Auto, Len::Auto, Len::Auto, Len::Auto))
        };
        let root = &t.nodes[t.root as usize];
        let r = &root.style;
        if !matches!(root.kind(t), Kind::Box) || !plain(r) || !matches!(r.w, Len::Auto | Len::Frac(1.0)) || memo.len() < t.nodes.len() {
            return None;
        }
        let mut p = Self { laid: t.laid, pane: t.root, ..Self::default() };
        if r.dir == Dir::Row {
            if !matches!(r.overflow, Overflow::Visible | Overflow::Clip) || r.justify != Justify::Start
                || r.align != Align::Stretch || r.gap_x != 0.0 { return None; }
            p.pane = root.last_child;
            for i in t.children(t.root).take_while(|&i| i != p.pane) {
                let s = &t.nodes[i as usize].style;
                if !plain(s) || s.grow != 0.0 || !matches!(s.w, Len::Px(_)) { return None; }
                p.fixed += t.rects[i as usize].w;
            }
        }
        let pane = t.nodes.get(p.pane as usize)?;
        let s = &pane.style;
        if !matches!(pane.kind(t), Kind::Box) || s.dir != Dir::Col || s.align != Align::Stretch || s.overflow != Overflow::ScrollY
            || pane.first_child == NONE || (p.pane != t.root && (!plain(s) || s.grow != 1.0 || s.w != Len::Auto))
        { return None; }
        let old = t.rects[p.pane as usize].w;
        for line in t.children(p.pane) {
            let i = line as usize;
            let n = &t.nodes[i];
            let s = &n.style;
            if !matches!(n.kind(t), Kind::Box) || s.dir != Dir::Row || !matches!(s.h, Len::Px(_)) || s.w != Len::Auto
                || !plain(s) || s.justify != Justify::Start || s.gap_x != 0.0 || s.overflow != Overflow::Visible
            { return None; }
            let mut sum = -0.0f32;
            let mut grow = NONE;
            for ch in t.children(line) {
                let leaf = &t.nodes[ch as usize];
                let s = &leaf.style;
                if leaf.first_child != NONE || !matches!(leaf.kind(t), Kind::Text(_)) || !plain(s) || s.overflow != Overflow::Visible
                    || matches!(s.w, Len::Frac(_)) { return None; }
                if s.grow != 0.0 {
                    if s.grow != 1.0 || leaf.next != NONE || s.w != Len::Auto || s.lines != 0 { return None; }
                    if n.style.align != Align::Stretch && s.h == Len::Auto {
                        *measured += 1;
                        let need = finite(measure(t, ch, INF).w);
                        p.min = p.min.max(sum + need);
                        if old - sum < need { return None; }
                    }
                    p.grow = true;
                    grow = ch;
                } else {
                    let m = &memo[ch as usize];
                    if s.w == Len::Auto && (!m.has_natural || m.natural[0] != t.rects[ch as usize].w) { return None; }
                    let b = t.rects[ch as usize];
                    p.right = p.right.max(b.x + b.w);
                    sum += b.w;
                }
            }
            if !sum.is_finite() || old <= sum { return None; }
            p.min = p.min.max(sum);
            memo[i] = Memo { first: grow, natural: [sum, 0.0], ..Memo::default() };
        }
        Some(p)
    }

    fn patch(&self, t: &mut Tree, memo: &[Memo], width: f32) -> bool {
        let pane = self.pane as usize;
        let w = width - self.fixed;
        let x = t.rects[pane].x;
        if !(self.min < w && width < 1e20 && x + w >= self.right && (x + w) - x == w) { return false; }
        t.rects[t.root as usize].w = width;
        t.rects[pane].w = w;
        t.scroll_size[pane].w = w;
        let mut ch = t.nodes[pane].first_child;
        while ch != NONE {
            let i = ch as usize;
            let mut bound = w;
            if self.grow && memo[i].first != NONE {
                let j = memo[i].first as usize;
                let target = w - memo[i].natural[0];
                t.rects[j].w = target;
                t.bounds[j].w = target;
                bound = (x + w).max(t.rects[j].x + target) - x;
            }
            t.rects[i].w = w;
            t.bounds[i].w = bound;
            ch = t.nodes[i].next;
        }
        true
    }
}
