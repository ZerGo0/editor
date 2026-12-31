//! The app: entities, views, the one context type, windows, and the frame loop.

#[cfg(target_arch = "wasm32")]
#[path = "web/runtime.rs"]
mod runtime;
#[cfg(target_arch = "wasm32")]
pub use runtime::run;

use crate::event::Phase;
use crate::gpu::Gpu;
#[cfg(not(target_arch = "wasm32"))]
use crate::gpu::Rasterize;
use crate::node::{self, build_into, Node, RenderFn, Tree};
use crate::platform::{self, MouseButton, PlatformEvent, PlatformWindow, WindowOptions};
use crate::sys::CGSize;
use crate::input::InputState;
use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::fmt::Write as _;
use std::marker::PhantomData;

/// An `on_activate` handler bound to its entity's slot.
type ActivateFn = (u32, std::rc::Rc<dyn Fn(&mut Cx)>);
/// An `on_window_closed` handler bound to its entity.
type ClosedFn = Box<dyn FnOnce(&mut Cx)>;
/// An `on_should_close` handler bound to its entity.
#[cfg(not(target_arch = "wasm32"))]
type ShouldCloseFn = std::rc::Rc<dyn Fn(&mut Cx) -> bool>;
/// An `on_should_quit` handler bound to its entity's slot.
#[cfg(not(target_arch = "wasm32"))]
type ShouldQuitFn = (u32, std::rc::Rc<dyn Fn(&mut Cx) -> Quit>);
/// An `on_open_urls` handler bound to its entity's slot.
#[cfg(not(target_arch = "wasm32"))]
type UrlsFn = (u32, std::rc::Rc<dyn Fn(&mut Cx, &[String])>);
/// An `on_launched` handler bound to its entity's slot, run once.
type LaunchedFn = (u32, Box<dyn FnOnce(&mut Cx, bool)>);

/// What an `on_should_quit` handler answers when the app is asked to quit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quit {
    /// Quit now.
    Yes,
    /// Keep the app running; the quit is off.
    No,
    /// Not yet: the app goes on running while a sheet asks, and answers with `cx.reply_to_quit(..)`.
    Later,
}

impl From<bool> for Quit {
    fn from(quit: bool) -> Quit {
        if quit { Quit::Yes } else { Quit::No }
    }
}

/// Where the app stands as a login item, which the user can change in System Settings at any time.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginItem {
    /// The app does not open at login.
    Off,
    /// The app opens at login.
    On,
    /// The app is registered, and the user has yet to allow it in System Settings.
    NeedsApproval,
    /// There is nothing to say: the app isn't running from an `.app` bundle, the system answers
    /// something Coffee doesn't know, or it is an iOS app.
    Unavailable,
}

/// A handle to state Coffee owns. Copy it freely; it's two integers.
pub struct Entity<T> {
    pub(crate) id: u32,
    pub(crate) generation: u32,
    pub(crate) _type: PhantomData<fn() -> T>,
}

impl<T> Clone for Entity<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Entity<T> {}

impl<T> PartialEq for Entity<T> {
    fn eq(&self, other: &Self) -> bool {
        (self.id, self.generation) == (other.id, other.generation)
    }
}
impl<T> Eq for Entity<T> {}

impl<T> std::hash::Hash for Entity<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (self.id, self.generation).hash(state);
    }
}

impl<T> std::fmt::Debug for Entity<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Entity<{}>#{}", node::short_type(std::any::type_name::<T>()), self.id)
    }
}

/// A piece of UI with state. Implement `render` and return a tree of nodes.
#[diagnostic::on_unimplemented(
    message = "`{Self}` isn't a view",
    note = "implement it: `impl View for {Self} {{ fn render(&mut self, cx: &mut Cx) -> Node {{ col() }} }}`"
)]
pub trait View: 'static {
    /// Describes this view's UI from its current state. Runs only when something it read changed.
    fn render(&mut self, cx: &mut Cx) -> Node;
}

pub(crate) struct Slot {
    /// `None` while the value is lent out to a render or handler.
    pub value: Option<Box<dyn Any>>,
    pub generation: u32,
    pub type_name: &'static str,
    /// Views that read this entity during their last render.
    pub readers: Vec<u32>,
    /// Set for views: their nodes from the last render.
    pub tree: Option<Box<Tree>>,
    /// The installed tree embeds no views. A clean walk can check this without opening the box.
    leaf: bool,
    pub render: Option<RenderFn>,
    pub dirty: bool,
    /// The windows whose last walk reached this view: the ones that draw when it changes.
    pub windows: Vec<u32>,
    /// The walk that last reached it.
    walked: u64,
    /// Half-open subtree interval in the window's certified view order, while active.
    order: u16,
    end: u16,
    /// Rendered since `animate` last looked at it, so its nodes state new targets.
    fresh: bool,
    /// The nodes `animate` last observed, in tree order. Spring ticks visit only these.
    transition_nodes: Vec<crate::anim::Tracked>,
    /// The transition scan saw only boxes and labels: no external measurements.
    local_ticks: bool,
    /// Rendered since its window's layout last shaped its new text (`text::prepare`).
    unshaped: bool,
    /// Its last render read `window_size()`, so a resize re-renders it.
    reads_size: bool,
    /// Its last render read `is_focused`, `is_key_window` or `dragging`, so a change re-renders it.
    reads_focus: bool,
    /// Its last render read `mods()`, so a modifier change re-renders it.
    reads_mods: bool,
    /// Its last render read `is_dark()`, so an appearance change re-renders it.
    reads_appearance: bool,
    /// Its last render read `safe_area` or `keyboard_inset`, so a change re-renders it.
    reads_insets: bool,
    /// Its last render read `text_scale`, so a Dynamic Type change re-renders it.
    reads_text_scale: bool,
    /// The keyed nodes its last render asked `cx.rect` about, with the rects they were last laid
    /// out at, so a layout that moves or resizes one re-renders it.
    pub(crate) frames: Vec<Watched>,
}

/// A keyed node a view reads the laid-out rect of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Watched {
    pub key: u64,
    pub rect: Option<crate::geom::Rect>,
    /// What this layout found, before it's compared with `rect`.
    pub found: Option<crate::geom::Rect>,
    /// Asked for again by the render in progress.
    pub read: bool,
}

/// Fills in each watched node's rect from `tree` as it's laid out now. Returns whether any changed;
/// a node the tree no longer has reads as none.
pub(crate) fn find_frames(tree: &Tree, frames: &mut [Watched]) -> bool {
    if tree.rects.len() != tree.nodes.len() || frames.is_empty() || tree.pending_layout().is_some() {
        return false;
    }
    if let [f] = frames {
        f.found = tree
            .nodes
            .iter()
            .rposition(|n| n.extra(tree).key != 0 && n.extra(tree).key == f.key)
            .map(|i| tree.rects[i]);
        let changed = f.rect != f.found;
        f.rect = f.found;
        return changed;
    }
    for f in frames.iter_mut() {
        f.found = None;
    }
    for (n, rect) in tree.nodes.iter().zip(&tree.rects) {
        if n.extra(tree).key != 0
            && let Some(f) = frames.iter_mut().find(|f| f.key == n.extra(tree).key)
        {
            f.found = Some(*rect);
        }
    }
    let mut changed = false;
    for f in frames.iter_mut() {
        changed |= f.rect != f.found;
        f.rect = f.found;
    }
    changed
}

impl Slot {
    pub(crate) fn new(value: Option<Box<dyn Any>>, type_name: &'static str, tree: Option<Box<Tree>>, dirty: bool) -> Slot {
        Slot {
            value,
            generation: 0,
            type_name,
            readers: Vec::new(),
            leaf: tree.as_deref().is_some_and(|t| t.embedded.is_empty()),
            tree,
            render: None,
            dirty,
            windows: Vec::new(),
            walked: 0,
            order: u16::MAX,
            end: 0,
            fresh: false,
            transition_nodes: Vec::new(),
            local_ticks: false,
            unshaped: false,
            reads_size: false,
            reads_focus: false,
            reads_mods: false,
            reads_appearance: false,
            reads_insets: false,
            reads_text_scale: false,
            frames: Vec::new(),
        }
    }

    /// A clean leaf already shown only here needs just the walk mark from render_view.
    #[inline]
    fn stamp_clean_leaf(&mut self, window: usize, pass: u64, walk_count: &mut Option<usize>) -> bool {
        if self.render.is_some()
            && !self.dirty
            && self.windows.as_slice() == [window as u32]
            && self.tree.is_some()
            && self.leaf
        {
            if self.walked != pass {
                if let Some(count) = walk_count {
                    *count += 1;
                }
                self.walked = pass;
            }
            true
        } else {
            false
        }
    }
}

/// A window you opened. Copy it freely; once the window has closed, using it does nothing. Ids
/// sort in the order their windows opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WindowId(pub(crate) u32);

/// Windows by slot. A slot never moves and is never reused, so a `WindowId` can't come to mean
/// another window, and a closed window costs one pointer.
#[derive(Default)]
pub(crate) struct Windows(Vec<Option<Box<WindowState>>>);

impl Windows {
    /// Takes every window out, for a hot update handing them to the new build: their slots read as
    /// closed from now on.
    #[cfg(target_os = "macos")]
    #[allow(clippy::vec_box, reason = "a window's state is boxed so its slot stays one pointer; the boxes move as they are")]
    pub fn take_all(&mut self) -> Vec<Box<WindowState>> {
        self.0.iter_mut().filter_map(Option::take).collect()
    }

    pub fn get(&self, window: usize) -> Option<&WindowState> {
        self.0.get(window)?.as_deref()
    }

    pub fn get_mut(&mut self, window: usize) -> Option<&mut WindowState> {
        self.0.get_mut(window)?.as_deref_mut()
    }

    /// The slots of open windows, oldest first. One that's closing this turn doesn't count.
    pub fn open(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().filter(|(_, w)| w.as_ref().is_some_and(|w| !w.closing)).map(|(i, _)| i)
    }

    /// One past the last slot, for walking them while changing what's in them.
    pub fn slots(&self) -> usize {
        self.0.len()
    }
}

#[cold]
#[inline(never)]
#[track_caller]
fn closed_window() -> ! {
    panic!("this window has closed")
}

impl std::ops::Index<usize> for Windows {
    type Output = WindowState;
    fn index(&self, window: usize) -> &WindowState {
        let Some(w) = self.get(window) else { closed_window() };
        w
    }
}

impl std::ops::IndexMut<usize> for Windows {
    fn index_mut(&mut self, window: usize) -> &mut WindowState {
        let Some(w) = self.get_mut(window) else { closed_window() };
        w
    }
}

/// Sparse flags in traversal order. One summary bit per word lets a walk skip a
/// gap of thousands of clean siblings without reading their slots.
#[derive(Default)]
struct ViewMarks {
    groups: u64,
    words: Vec<u64>,
}

impl ViewMarks {
    fn reset(&mut self, len: usize) {
        self.groups = 0;
        self.words.clear();
        self.words.resize(len.div_ceil(64), 0);
    }

    fn mark(&mut self, at: u16) {
        self.groups |= 1 << (at / 64);
        self.words[at as usize / 64] |= 1 << (at % 64);
    }

    /// Consume only marks ahead of the walker. Earlier ones, including
    /// next_frame from the current render, belong to the next pass.
    fn take_from(&mut self, at: u16) -> u16 {
        if self.groups == 0 || at >= 4096 { return u16::MAX; }
        let mut groups = self.groups & (u64::MAX << (at / 64));
        while groups != 0 {
            let i = groups.trailing_zeros() as usize;
            let word = &mut self.words[i];
            let bits = *word & (u64::MAX << (at as usize).saturating_sub(i * 64));
            if bits != 0 {
                let bit = bits.trailing_zeros() as usize;
                *word ^= 1 << bit;
                if *word == 0 {
                    self.groups ^= 1 << i;
                }
                return (i * 64 + bit) as u16;
            }
            groups &= groups - 1;
        }
        u16::MAX
    }
}

/// A single window whose attachment order is exactly the ordinary depth-first
/// walk, with each view reached once. No assumptions about entity allocation order.
#[derive(Default)]
struct ViewWalk {
    active: bool,
    dirty: ViewMarks,
    prepare: ViewMarks,
    tracked: bool,
}

impl ViewWalk {
    fn index(&mut self, slots: &mut [Slot], views: &[u32], id: u32, at: u16) -> Option<u16> {
        if views.get(at as usize) != Some(&id) {
            return None;
        }
        let slot = &mut slots[id as usize];
        let count = slot.tree.as_ref()?.embedded.len();
        if slot.render.is_none() || slot.windows.len() != 1 {
            return None;
        }
        slot.order = at;
        if slot.dirty { self.dirty.mark(at); }
        if slot.unshaped { self.prepare.mark(at); }
        self.tracked |= !slot.frames.is_empty();
        let mut end = at + 1;
        for i in 0..count {
            let (_, child, generation, _) = slots[id as usize].tree.as_ref()?.embedded[i];
            if slots[child as usize].generation != generation { return None; }
            end = self.index(slots, views, child, end)?;
        }
        slots[id as usize].end = end;
        Some(end)
    }

    /// A new layout can still have the same children. Check just the edges
    /// of this rebuilt view; each unchanged subtree still spans its interval.
    fn same_children(slots: &[Slot], slot: &Slot) -> bool {
        if slot.leaf { return slot.order + 1 == slot.end; }
        let Some(tree) = &slot.tree else { return false };
        if tree.layout_reused { return true; }
        let mut next = slot.order + 1;
        for &(_, id, generation, _) in &tree.embedded {
            let child = &slots[id as usize];
            if child.order != next || child.generation != generation { return false; }
            next = child.end;
        }
        next == slot.end
    }
}

/// The one context type. Handed to setup, renders, and handlers.
pub struct Cx {
    pub(crate) slots: Vec<Slot>,
    free: Vec<u32>,
    /// The view currently rendering, so reads can be recorded.
    rendering: Option<u32>,
    /// The entity whose code is running (its render, a handler, an update), with its generation,
    /// for `cx.entity()`.
    pub(crate) running: Option<(u32, u32)>,
    reads: RefCell<Vec<u32>>,
    /// RefCells so paint, which borrows the trees, can still upload and request images.
    pub(crate) gpu: RefCell<Gpu>,
    pub(crate) images: RefCell<crate::image::ImageCache>,
    /// The paint list, rebuilt every frame with capacity kept.
    scene: crate::scene::Scene,
    /// What `.above_native()` nodes paint, for the layer over the hosted views: empty unless some do.
    scene_upper: crate::scene::Scene,
    /// Address identity only: while painting a live frame both scenes are on the stack, not in Cx.
    #[cfg(target_os = "macos")]
    pub(crate) painting_lower: *const crate::scene::Scene,
    pub(crate) windows: Windows,
    /// Windows asked to close this turn, finished when it ends.
    closing: Vec<usize>,
    /// Windows to draw when this turn ends: opened during it, so they reach the screen with
    /// content, or asked for by `draw_now` from their own handler.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) opened: Vec<usize>,
    /// Sheets to attach once their first frame is drawn: (parent, sheet).
    #[cfg(not(target_arch = "wasm32"))]
    sheets: Vec<(WindowId, WindowId)>,
    /// Windows whose drag was cancelled this turn: its targets hear it left when the turn ends,
    /// since the handler that cancelled it may be running on their view.
    pub(crate) drag_left: Vec<usize>,
    /// Counts walks over a window's views.
    walk_pass: u64,
    /// Single-view edits set bits in mark_dirty. Bulk invalidations, new
    /// attachments and releases discard the shortcut and walk as usual.
    walk: ViewWalk,
    /// Distinct attached views stamped this walk, unless membership changed.
    walk_count: Option<usize>,
    /// The scroll container that owns the current trackpad gesture: (window, node id).
    pub(crate) scroll_owner: Option<(usize, u64)>,
    /// The `on_wheel` node that owns the current scroll gesture: (window, node id).
    pub(crate) wheel_owner: Option<(usize, u64)>,
    /// The current frame's display time, in seconds on the platform's monotonic clock.
    pub(crate) frame_now: f64,
    /// When the caret's blink cycle restarted (last edit or focus).
    pub(crate) blink_from: f64,
    pub(crate) blink_scheduled: bool,
    pub(crate) visible_scratch: Vec<(u32, crate::geom::Rect)>,
    /// Scrollers to notify, collected before any handler runs: (key, repeats).
    pub(crate) moved_scratch: Vec<(u64, u32)>,
    /// Views in built items, collected before any of them renders.
    embedded_scratch: Vec<(u32, u32, RenderFn)>,
    /// File faces unloaded so far (`text::file_faces`): text in one measures in the system font.
    #[cfg(not(target_arch = "wasm32"))]
    faces_unloaded: usize,
    /// Emptied item trees from items that scrolled away, reused with their capacity by new items.
    #[allow(clippy::vec_box, reason = "items hold Box<Tree>; pooling the boxes is what avoids the allocation")]
    pub(crate) tree_pool: Vec<Box<Tree>>,
    pub(crate) paint_pass: u64,
    pub(crate) canvas_scratch: crate::canvas::Scratch,
    /// The tooltip rects of the window being painted.
    pub(crate) tips_scratch: Vec<crate::geom::Rect>,
    pub(crate) anims: crate::anim::Animations,
    /// Set by `cx.propagate()` inside an `on_key` handler.
    pub(crate) propagate: bool,
    /// Keys that went down in a window and haven't come up, for `on_key_up`.
    pub(crate) held_keys: Vec<crate::input::HeldKey>,
    /// The modifier keys held, as of the last event that said. The keyboard is one for all windows.
    pub(crate) mods: crate::event::Mods,
    /// (window, view slot) of the handler running right now.
    pub(crate) dispatching: Option<(usize, u32)>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) recorder: Option<crate::record::Recorder>,
    /// The movie `coffee record PATH.mov` is recording.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) video: Option<crate::sys::video::Video>,
    /// A `coffee shot` is painting: carets draw steady, so shots don't depend on the blink.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) shooting: bool,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) perf: crate::perf::Perf,
    /// Frames left that `coffee perf --frames` forces to fully re-render, in `perf_window`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) perf_force: u32,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) perf_window: usize,
    /// The scroll container `coffee perf --scroll` drives during forced frames.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) perf_scroll: Option<u64>,
    /// The window whose render or handler is running, if one is.
    pub(crate) current_window: Option<usize>,
    /// Handlers from `on_activate`, run each time a window becomes key.
    activate: Vec<ActivateFn>,
    /// Handlers from `on_deactivate`, run each time a window stops being key.
    deactivate: Vec<ActivateFn>,
    #[cfg(not(target_arch = "wasm32"))]
    activation: crate::activation::Activation,
    /// Handlers from `on_open_urls`, `on_reopen` and `on_quit`.
    #[cfg(not(target_arch = "wasm32"))]
    open_urls: Vec<UrlsFn>,
    /// Whether AppKit has finished launching, and if so whether it started the app to open documents.
    pub(crate) launched: Option<bool>,
    on_launch: Vec<LaunchedFn>,
    #[cfg(not(target_arch = "wasm32"))]
    reopen: Vec<ActivateFn>,
    #[cfg(not(target_arch = "wasm32"))]
    quit: Vec<ActivateFn>,
    /// The handler from `on_should_quit`, asked before the app quits.
    #[cfg(not(target_arch = "wasm32"))]
    should_quit: Option<ShouldQuitFn>,
    /// Frames drawn since launch, across windows.
    frames: u64,
    /// Native nodes found by paint, kept for its capacity.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) natives_scratch: Vec<crate::platform::native::Placement>,
    /// Those nodes' text, interned once per frame into kept capacity: a `Placement` names a span in
    /// it, so a scroll frame copies no control's text into a `String`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) native_texts: String,
    /// Coffee's own drawing over a hosted view, kept for its capacity: what answers the pointer there.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) chrome_scratch: Vec<crate::paint::Piece>,
    /// The same per hosted node, as the native hosts take it.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) overlay_scratch: Vec<crate::platform::native::Overlay>,
    /// This paint skipped a view that was lent out, so a native view it didn't reach isn't gone.
    pub(crate) paint_skipped: bool,
    #[cfg(target_os = "macos")]
    pub(crate) paint_effects: bool,
    #[cfg(target_os = "macos")]
    last_static: Option<StaticPaint>,
    /// This paint is the one assistive tech asked for: it skips no offscreen subtree, so what
    /// VoiceOver is handed is the whole tree. Every other frame culls as usual.
    pub(crate) a11y_paint: bool,
    /// The ids paint must not skip, kept for its capacity.
    pub(crate) keep_scratch: Vec<u64>,
    /// Which build of the app this is, what the last one handed over, and the windows it left.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) hot: crate::hot::HotCx,
}

/// The built items of one list or masonry: (item index, its nodes), plus the owner tree's serial
/// they were built from, so a re-render of the owner rebuilds them.
#[derive(Default)]
pub(crate) struct ItemSet {
    pub serial: u32,
    /// The paint pass that last drew this list; sets not drawn in a pass are dropped.
    pub painted: u64,
    pub items: Vec<(u32, Box<Tree>)>,
    /// Sticky across recycling: a handler can temporarily take an item out.
    pub may_embed: bool,
    /// Empty between frames: last frame's items while this frame's are matched against them.
    pub prev: Vec<(u32, Box<Tree>)>,
    /// A bounded cache for the visible item trees, recycled as they leave the viewport.
    #[cfg(target_os = "macos")]
    pub(crate) tapes: Vec<crate::paint::ItemTape>,
}

/// Window keys are already hashes. Rotate the product so the low bit shared
/// by all node ids doesn't steer every lookup to an odd bucket.
#[derive(Default)]
pub(crate) struct KeyHasher(u64);

impl std::hash::Hasher for KeyHasher {
    #[inline(always)]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline(always)]
    fn write_u64(&mut self, i: u64) {
        self.0 = i.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_right(32);
    }

    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        for &b in bytes {
            h = (h ^ b as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
        self.0 = h;
    }
}

pub(crate) type KeyMap<V> = HashMap<u64, V, std::hash::BuildHasherDefault<KeyHasher>>;

/// A single-view window with no paint-time callbacks or ticking state.
/// A new build, a new placement or even a non-presenting inspector paint
/// invalidates this proof. Keep no references into the published input tree.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, PartialEq)]
struct StaticPaint {
    pass: u64,
    serial: u32,
    laid: u64,
    measures: u32,
    scroll: Option<(u64, crate::geom::Point)>,
    focus: Option<u64>,
    pointer: Option<crate::geom::Point>,
    hovered: Option<u64>,
}

#[cfg(target_os = "macos")]
impl StaticPaint {
    #[inline]
    fn capture(pass: u64, root: &Slot, input: &InputState, scrollers: &KeyMap<crate::scrolling::Scroller>,
               pending: bool, layout: bool, force: u32) -> Option<Self> {
        if root.dirty || !root.leaf || root.value.is_none() || layout || force != 0 || pending || scrollers.len() > 1
            || input.focus != input.told_focus || input.pressed.is_some() || input.dragging.is_some()
            || input.drag_entered || !input.drag_over.is_empty()
        { return None; }
        let tree = root.tree.as_ref()?;
        let scroll = if let Some((&id, s)) = scrollers.iter().next() {
            if s.pending.is_some() || s.state.is_moving() { return None; }
            Some((id, s.state.offset()))
        } else { None };
        Some(Self {
            pass, serial: tree.serial, laid: tree.laid, measures: crate::layout::measure_epoch(),
            scroll, focus: input.focus, pointer: input.pointer, hovered: input.hovered.first().copied(),
        })
    }
}

pub(crate) struct WindowState {
    pub platform: PlatformWindow,
    pub root: u32,
    pub title: String,
    pub size: CGSize,
    pub scale: f64,
    pub input: InputState,
    #[cfg(all(feature = "preheat", target_os = "macos"))]
    pub preload: Option<Box<crate::preload::Preloads>>,
    pub native: crate::platform::native::NativeHost,
    /// Between AppKit's will-start and did-end live resize.
    #[cfg(not(target_arch = "wasm32"))]
    pub live_resize: bool,
    /// When a changed size last drew inside this drag, on the input clock.
    #[cfg(target_os = "macos")]
    last_live_draw: f64,
    /// `draw_now` asked: the next frame reaches the window server before `frame` returns.
    #[cfg(not(target_arch = "wasm32"))]
    pub present_now: bool,
    /// Its layer keeps three drawables instead of two: it drew on two refreshes in a row, hosted a
    /// native view, or drew a second frame before the run loop turned.
    #[cfg(not(target_arch = "wasm32"))]
    pub three_drawables: bool,
    /// Keyed nodes `cx.slide` moves: key hash, how far, and the last paint pass that found the
    /// node, so a slide whose node left the tree is forgotten. A handful at most.
    pub slides: Vec<(u64, crate::geom::Point, u64)>,
    /// How full its queue of presented frames looks, and how long it holds its frames back for that.
    #[cfg(not(target_arch = "wasm32"))]
    queue: crate::queue::FrameQueue,
    /// The scene the window's drawable shows, kept to tell whether a frame would draw it again.
    #[cfg(not(target_arch = "wasm32"))]
    pub drawn: crate::scene::Scene,
    /// The same for the layer over the hosted views (empty while nothing is `.above_native()`).
    #[cfg(not(target_arch = "wasm32"))]
    pub drawn_upper: crate::scene::Scene,
    /// The drawable size and scale `drawn` was drawn at, or `None` once what's on screen may
    /// differ from it: nothing drawn yet, a draw that left a glyph out, a resize, an appearance
    /// or key change.
    #[cfg(not(target_arch = "wasm32"))]
    pub drawn_at: Option<(CGSize, f64, u64)>,
    /// Whether `drawn` and `drawn_upper` show a spinner that Coffee draws itself, so each refresh draws it again.
    #[cfg(not(target_arch = "wasm32"))]
    spins: [bool; 2],
    /// When a breath Coffee draws itself in `drawn`, and in `drawn_upper`, next steps and is drawn again, in media time; infinity for none.
    #[cfg(not(target_arch = "wasm32"))]
    breaths: [f64; 2],
    /// The armed one-shot and the step it serves.
    #[cfg(not(target_arch = "wasm32"))]
    breath_timer: Option<(crate::sys::MainTimer, f64)>,
    /// Whether the upper scene has a spinning or breathing effect, so Coffee draws every one in the window.
    #[cfg(not(target_arch = "wasm32"))]
    upper_spins: bool,
    /// This frame's paint changed a hosted view (`NativeHost::sync`): on macOS the frame presents
    /// in the Core Animation transaction that carries the change, so the view and the pixels land
    /// together; on iOS the two are in one run-loop commit anyway.
    #[cfg(not(target_arch = "wasm32"))]
    pub native_wrote: bool,
    /// When it last drew, on the display link's clock.
    #[cfg(not(target_arch = "wasm32"))]
    pacing: crate::pacing::Pacing,
    /// Transaction frames since the run loop last turned, whose drawables may not be free yet.
    #[cfg(not(target_arch = "wasm32"))]
    uncommitted: u8,
    /// When it last drew in the transaction.
    #[cfg(not(target_arch = "wasm32"))]
    last_flush: f64,
    /// The key window: the one keystrokes go to. Carets only show in it.
    pub key: bool,
    /// Closing: `cx.windows()` no longer lists it, it draws no more, and it's freed when this turn ends.
    pub closing: bool,
    /// AppKit is already closing it: the red button, or Window > Close.
    #[cfg(not(target_arch = "wasm32"))]
    appkit_closing: bool,
    /// The window it is a sheet of, from `begin_sheet`.
    #[cfg(not(target_arch = "wasm32"))]
    sheet_parent: Option<WindowId>,
    /// Runs when it closes, before its views are released.
    on_closed: Vec<ClosedFn>,
    /// Asked before the red button, Cmd-W or `performClose:` closes it (`on_should_close`).
    #[cfg(not(target_arch = "wasm32"))]
    should_close: Option<ShouldCloseFn>,
    /// The corner radius macOS gave the window, read before the app set one.
    #[cfg(not(target_arch = "wasm32"))]
    system_radius: f32,
    /// The radius the app set, if it set one.
    #[cfg(not(target_arch = "wasm32"))]
    corner_radius: Option<f32>,
    /// During paint, only ask for a new animation frame once we know this one did not satisfy the request.
    #[cfg(target_arch = "wasm32")]
    drawing: bool,
    pub frame_requested: bool,
    /// Off screen between two openings of a status item's panel: it keeps what it is asked to draw, and draws none of it.
    pub asleep: bool,
    /// A status item's panel, and the most its content may take of the screen: the window is its root's size, up to this.
    pub panel_room: Option<crate::geom::Size>,
    /// Set when a view it shows re-rendered or it resized; cleared by its layout.
    pub needs_layout: bool,
    /// Its layout buffers and masonry packings, which another window's layouts can't evict.
    pub layout: crate::layout::LayoutEngine,
    /// Something it shows was moving in its last frame.
    pub(crate) moved: bool,
    /// Frames this window has drawn.
    pub frames: u64,
    /// Every view it has shown: its root and what embeds in it. They're released with it unless
    /// another window shows them.
    pub views: Vec<u32>,
    /// Built list/masonry items, by the items node's id: (item index, its nodes).
    pub item_trees: KeyMap<ItemSet>,
    /// Scroll offsets by scroll container id (content origin shown at the viewport's top-left).
    pub scrollers: KeyMap<crate::scrolling::Scroller>,
    /// Stays true after the first indicator paint: culled scrollers can keep their last bars.
    pub(crate) ever_indicators: bool,
    /// The wake for the end of its scroll bars' hold, dropped with the window.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) bar_wake: crate::scrollbar::Wake<crate::sys::MainTimer>,
    /// Paint found an `on_scroll` since the last scan that found none.
    pub(crate) has_scroll_listeners: bool,
    /// `cx.scroll_to` calls waiting for their container's next paint.
    pub scroll_pending: KeyMap<(crate::geom::Point, bool)>,
    /// Editing state of every input node drawn, by node id.
    pub fields: KeyMap<crate::editing::Field>,
    /// The field AppKit's text input is talking to in this window.
    pub active_field: Option<u64>,
    /// Insertion point for the host layer, in clipped window points and sRGB.
    #[cfg(target_os = "macos")]
    pub(crate) native_caret_spec: Option<(crate::geom::Rect, [f32; 4])>,
    /// The armed one-shot and the blink edge it serves, in media time.
    #[cfg(target_os = "macos")]
    caret_timer: Option<(crate::sys::MainTimer, f64)>,
    /// Set by `cx.focus` and `cx.focus_range`: this node, if it's a field, selects this text range
    /// as it takes focus: `None` selects everything.
    pub select_on_focus: Option<(u64, Option<(usize, usize)>)>,
    /// Its last paint asked for an image or font that hasn't landed.
    pub waiting: bool,
    /// The tooltip rects AppKit has.
    pub tips: Vec<crate::geom::Rect>,
    /// What the Dynamic Island, the status bar and the home indicator cover, and how much of the
    /// bottom the software keyboard hides, in points: zero on macOS.
    pub safe_area: crate::geom::Insets,
    pub keyboard_inset: f32,
    /// Its last paint skipped subtrees outside the clip, so their frame nodes are missing.
    pub culled: bool,
    /// The children of each container with many that its last paint walked, so paint steps over
    /// the offscreen ones without reading their nodes (`paint::BigKids`).
    pub big_kids: Vec<crate::paint::BigKids>,
    /// The stationary drawing around one independently scrolling collection.
    #[cfg(target_os = "macos")]
    pub(crate) splice: Option<Box<crate::paint::ScrollerSplice>>,
    /// Embedded view ink and hit spans, indexed by entity slot.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) view_tapes: Vec<crate::paint::ViewTape>,
    /// A hot update morphing what the old build drew into what this one draws, while it plays.
    #[cfg(not(target_arch = "wasm32"))]
    pub hot_morph: Option<Box<crate::hot::HotMorph>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl WindowState {
    fn use_tiles(&self) -> bool {
        cfg!(target_os = "macos") && !platform::headless() && self.native.is_empty()
    }

    #[cold]
    #[inline(never)]
    fn enable_third_drawable(&mut self) {
        self.three_drawables = true;
        self.platform.set_three_drawables();
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[inline(never)]
fn take_scene(scene: &mut crate::scene::Scene) -> crate::scene::Scene {
    std::mem::take(scene)
}

impl Cx {
    pub(crate) fn create(gpu: Gpu) -> Cx {
        Cx {
            slots: Vec::new(),
            free: Vec::new(),
            rendering: None,
            running: None,
            reads: RefCell::new(Vec::new()),
            #[cfg(not(target_arch = "wasm32"))]
            images: RefCell::new({
                let mut images = crate::image::ImageCache::new(
                    crate::image::DEFAULT_BUDGET,
                    crate::image::default_concurrency(),
                    Some(images_landed),
                );
                images.set_device(gpu.device().clone());
                images
            }),
            #[cfg(target_arch = "wasm32")]
            images: RefCell::new(runtime::image_cache()),
            gpu: RefCell::new(gpu),
            scene: crate::scene::Scene::new(),
            scene_upper: crate::scene::Scene::new(),
            #[cfg(target_os = "macos")]
            painting_lower: std::ptr::null(),
            windows: Windows::default(),
            closing: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            opened: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            sheets: Vec::new(),
            drag_left: Vec::new(),
            walk_pass: 0,
            walk: ViewWalk::default(),
            walk_count: None,
            scroll_owner: None,
            wheel_owner: None,
            frame_now: 0.0,
            blink_from: 0.0,
            blink_scheduled: false,
            visible_scratch: Vec::new(),
            moved_scratch: Vec::new(),
            embedded_scratch: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            faces_unloaded: 0,
            tree_pool: Vec::new(),
            paint_pass: 0,
            canvas_scratch: Default::default(),
            tips_scratch: Vec::new(),
            anims: Default::default(),
            propagate: false,
            held_keys: Vec::new(),
            mods: Default::default(),
            dispatching: None,
            #[cfg(not(target_arch = "wasm32"))]
            recorder: None,
            #[cfg(not(target_arch = "wasm32"))]
            video: None,
            #[cfg(not(target_arch = "wasm32"))]
            shooting: false,
            #[cfg(not(target_arch = "wasm32"))]
            perf: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            perf_force: 0,
            #[cfg(not(target_arch = "wasm32"))]
            perf_window: 0,
            #[cfg(not(target_arch = "wasm32"))]
            perf_scroll: None,
            current_window: None,
            activate: Vec::new(),
            deactivate: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            activation: Default::default(),
            #[cfg(not(target_arch = "wasm32"))]
            open_urls: Vec::new(),
            launched: None,
            on_launch: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            reopen: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            quit: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            should_quit: None,
            frames: 0,
            #[cfg(not(target_arch = "wasm32"))]
            natives_scratch: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            native_texts: String::new(),
            #[cfg(not(target_arch = "wasm32"))]
            chrome_scratch: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            overlay_scratch: Vec::new(),
            paint_skipped: false,
            #[cfg(target_os = "macos")]
            paint_effects: false,
            #[cfg(target_os = "macos")]
            last_static: None,
            a11y_paint: false,
            keep_scratch: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            hot: Default::default(),
        }
    }

    /// Runs `f` on view slot `view`'s value, then re-renders it, unless that view has been released.
    /// Used where only the slot is known.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn update_view_raw(&mut self, view: u32, generation: u32, f: &mut dyn FnMut(&mut dyn Any, &mut Cx)) {
        let Some(slot) = self.slots.get_mut(view as usize).filter(|s| s.generation == generation) else { return };
        let Some(mut value) = slot.value.take() else { return };
        let prev = self.running.replace((view, generation));
        let prev_window = self.enter_view(view);
        f(value.as_mut(), self);
        self.running = prev;
        self.current_window = prev_window;
        if self.slots[view as usize].generation == generation {
            self.slots[view as usize].value = Some(value);
            self.mark_dirty(view);
        }
    }

    /// Makes a view's own window the current one while its code runs (a timer's, a spawn's), so
    /// `cx.focus` and `cx.scroll_to` there mean that window. Returns the one to go back to.
    fn enter_view(&mut self, view: u32) -> Option<usize> {
        let prev = self.current_window;
        let windows = &self.slots[view as usize].windows;
        if let Some(&first) = windows.first()
            && !prev.is_some_and(|w| windows.contains(&(w as u32)))
        {
            self.current_window = Some(first as usize);
        }
        prev
    }

    /// The entity whose code is running: inside its render, one of its handlers, or an update of
    /// it (which is how `spawn`, timer, message and panel callbacks run). Hand it to anything that
    /// calls you back later: `cx.spawn(&cx.entity(), work, |this: &mut Files, result, cx| ..)`.
    #[track_caller]
    pub fn entity<T: 'static>(&self) -> Entity<T> {
        let want = std::any::type_name::<T>();
        let Some((id, generation)) = self.running else {
            panic!(
                "cx.entity::<{}>() only works inside a render, a handler, or an update; in setup, use the Entity that cx.new returned",
                node::short_type(want)
            )
        };
        let slot = &self.slots[id as usize];
        if slot.generation == generation && slot.type_name != want {
            let got = node::short_type(slot.type_name);
            panic!("cx.entity::<{}>() ran inside `{got}`'s code\n  help: ask for `Entity<{got}>`, e.g. `cx.entity::<{got}>()`", node::short_type(want));
        }
        Entity { id, generation, _type: PhantomData }
    }

    /// Creates an entity holding `value`.
    #[allow(clippy::new_ret_no_self)]
    pub fn new<T: 'static>(&mut self, value: T) -> Entity<T> {
        let slot = Slot::new(Some(Box::new(value)), std::any::type_name::<T>(), None, true);
        let id = match self.free.pop() {
            Some(id) => {
                let generation = self.slots[id as usize].generation;
                self.slots[id as usize] = Slot { generation, ..slot };
                id
            }
            None => {
                self.slots.push(slot);
                self.slots.len() as u32 - 1
            }
        };
        Entity { id, generation: self.slots[id as usize].generation, _type: PhantomData }
    }

    fn slot(&self, id: u32, generation: u32) -> &Slot {
        let s = &self.slots[id as usize];
        assert!(
            s.generation == generation,
            "this entity was released (by cx.release, or with the window that showed it), so its handle is stale\n  help: check `entity.is_alive(cx)` first"
        );
        s
    }

    /// Frees `entity`: its value is dropped, and its handle's `is_alive` goes false. Whatever still
    /// targets it (a handler, a timer, a spawn result, a message) quietly does nothing. A
    /// `view(&entity)` left in some render draws nothing, and releasing a window's root closes the
    /// window. Views it embeds stay until you release them or their window closes.
    pub fn release<T: 'static>(&mut self, entity: Entity<T>) {
        if !entity.is_alive(self) {
            return;
        }
        for w in 0..self.windows.slots() {
            if self.windows.get(w).is_some_and(|w| w.root == entity.id) {
                self.begin_close(w, false);
            }
        }
        self.release_slot(entity.id);
    }

    /// Empties a slot. If its value is lent out (it's the entity whose code is running), that code
    /// finishes on the lent value, and whoever lent it sees the new generation and drops it.
    fn release_slot(&mut self, id: u32) {
        self.walk.active = false;
        self.walk_count = None;
        let slot = &mut self.slots[id as usize];
        slot.generation = slot.generation.wrapping_add(1);
        let value = slot.value.take();
        let tree = slot.tree.take();
        let windows = std::mem::take(&mut slot.windows);
        slot.render = None;
        slot.readers = Vec::new();
        slot.dirty = false;
        slot.fresh = false;
        slot.transition_nodes = Vec::new();
        slot.reads_mods = false;
        slot.reads_appearance = false;
        slot.frames = Vec::new();
        self.free.push(id);
        for s in &mut self.slots {
            s.readers.retain(|&r| r != id);
        }
        for w in 0..self.windows.slots() {
            if let Some(w) = self.windows.get_mut(w) {
                w.views.retain(|&v| v != id);
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(tape) = w.view_tapes.get_mut(id as usize) {
                    *tape = Default::default();
                }
            }
        }
        self.anims.forget_view(id);
        self.activate.retain(|(e, _)| *e != id);
        self.deactivate.retain(|(e, _)| *e != id);
        #[cfg(not(target_arch = "wasm32"))]
        self.open_urls.retain(|(e, _)| *e != id);
        self.on_launch.retain(|(e, _)| *e != id);
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.reopen.retain(|(e, _)| *e != id);
            self.quit.retain(|(e, _)| *e != id);
            if self.should_quit.as_ref().is_some_and(|(e, _)| *e == id) {
                self.should_quit = None;
            }
        }
        crate::task::entity_released(id);
        for w in windows {
            if let Some(window) = self.windows.get_mut(w as usize) {
                window.needs_layout = true;
            }
            self.request_frame(w as usize);
        }
        drop((value, tree));
    }

    /// Lets go of what this build's `Cx` holds, for the hot update that replaced it: every entity and its
    /// tree, and with them its channels; every image texture; the paint lists. The windows have gone to
    /// the new build. The rest goes with the `Cx` (`task::retire_cx`).
    #[cfg(target_os = "macos")]
    pub(crate) fn retire_all_resources(&mut self) {
        for id in 0..self.slots.len() as u32 {
            let slot = &self.slots[id as usize];
            if slot.value.is_some() || slot.tree.is_some() || slot.render.is_some() {
                self.release_slot(id);
            }
        }
        let gpu = self.gpu.get_mut();
        self.images.get_mut().clear_all(&mut |id| gpu.free_image(id));
        self.scene = crate::scene::Scene::new();
        self.scene_upper = crate::scene::Scene::new();
        self.slots = Vec::new();
        self.free = Vec::new();
    }

    /// Marks a view dirty and asks the windows showing it for a frame.
    #[track_caller]
    pub(crate) fn mark_dirty(&mut self, id: u32) {
        let slot = &mut self.slots[id as usize];
        slot.dirty = true;
        if self.walk.active && !slot.windows.is_empty() {
            self.walk.dirty.mark(slot.order);
        }
        for i in 0..self.slots[id as usize].windows.len() {
            self.request_frame(self.slots[id as usize].windows[i] as usize);
        }
    }

    #[track_caller]
    fn mark_readers_dirty(&mut self, id: u32) {
        let readers = std::mem::take(&mut self.slots[id as usize].readers);
        for &r in &readers {
            if Some(r) != self.rendering {
                self.mark_dirty(r);
            }
        }
        self.slots[id as usize].readers = readers;
        if self.slots[id as usize].render.is_some() {
            self.mark_dirty(id);
        }
    }

    /// Asks for a frame that lays out every window again, list and masonry items included,
    /// without re-rendering views: something every text measurement depends on changed.
    #[track_caller]
    pub(crate) fn relayout(&mut self) {
        crate::layout::measures_changed();
        for window in 0..self.windows.slots() {
            let Some(w) = self.windows.get_mut(window) else { continue };
            w.needs_layout = true;
            for set in w.item_trees.values_mut() {
                for (_, tree) in &mut set.items {
                    tree.rects.clear();
                }
            }
            self.request_frame(window);
        }
    }

    /// Asks for a frame that repaints `window` without re-rendering views (hover, focus, scroll).
    #[track_caller]
    pub(crate) fn request_repaint(&mut self, window: usize) {
        #[cfg(target_os = "macos")]
        { self.last_static = None; }
        self.request_frame(window);
    }

    /// Asks for one frame of `window`. A frame belongs to its window: drawing another doesn't answer it.
    #[track_caller]
    pub(crate) fn request_frame(&mut self, window: usize) {
        #[cfg(not(target_arch = "wasm32"))]
        crate::probe::asked(window);
        if let Some(w) = self.windows.get_mut(window)
            && !w.frame_requested
            && !w.closing
        {
            w.frame_requested = true;
            #[cfg(target_arch = "wasm32")]
            if w.drawing {
                return;
            }
            if w.asleep {
                return;
            }
            #[cfg(target_os = "macos")]
            {
                w.pacing.note_request(crate::sys::media_time());
                w.platform.set_frame_wanted(true);
            }
            #[cfg(not(target_os = "macos"))]
            w.platform.set_frames_paused(false);
        }
    }

    /// Asks every window for a frame, for glyphs that just landed in the background.
    #[cfg(not(target_arch = "wasm32"))]
    #[track_caller]
    pub(crate) fn request_all_frames(&mut self) {
        for w in 0..self.windows.slots() {
            self.request_frame(w);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Cx {
    /// Sets the soft budget for decoded images across all windows, in bytes (default 256 MiB).
    pub fn set_image_cache_budget(&mut self, bytes: usize) {
        self.images.get_mut().set_budget(bytes);
    }

    /// Until the image file `new` is decoded, images of it draw `old`, if that is decoded. For a
    /// file that replaces one on screen.
    pub fn image_stand_in(&mut self, new: &std::path::Path, old: &std::path::Path) {
        let new = new.to_string_lossy();
        let old = old.to_string_lossy();
        self.images
            .get_mut()
            .stand_in(crate::image::Source::Path(&new), crate::image::Source::Path(&old));
    }

    /// A decode finished on a background thread: the windows waiting for images paint again.
    pub(crate) fn images_landed(&mut self) {
        self.images.get_mut().poll();
        if self.images.get_mut().take_updated() {
            self.request_all_frames();
        }
        self.wake_waiting(None);
    }

    /// iOS says memory is short, or the app is in the background: the decoded images and their
    /// textures that no frame drew this frame or the last give their memory back. What is on screen
    /// stays drawn, since a variant the last two frames used is kept.
    #[cfg_attr(target_os = "macos", allow(dead_code, reason = "only iOS tells an app memory is short"))]
    pub(crate) fn trim_memory(&mut self) {
        let mut gpu = self.gpu.borrow_mut();
        self.images.borrow_mut().trim(&mut |id| gpu.free_image(id));
    }

    /// The app is back in the foreground: every window draws a fresh frame before it is seen again,
    /// since the system may have taken its drawable while it was away, and a ProMotion window takes
    /// its third drawable back, which leaving the foreground gave up.
    #[cfg_attr(target_os = "macos", allow(dead_code, reason = "only iOS suspends an app"))]
    pub(crate) fn resumed(&mut self) {
        for i in 0..self.windows.slots() {
            if let Some(w) = self.windows.get_mut(i)
                && !w.closing
            {
                w.drawn_at = None;
                if cfg!(target_os = "ios") && w.platform.refresh_hz() > 60.0 {
                    w.enable_third_drawable();
                }
            }
        }
        self.request_all_frames();
    }

    /// iOS needs the memory a third drawable holds (it went to the background, or memory is short):
    /// every window gives it back and takes it again on the next frame that draws back to back.
    #[cfg_attr(target_os = "macos", allow(dead_code, reason = "only iOS asks for memory back"))]
    pub(crate) fn drawables_reduced(&mut self) {
        for i in 0..self.windows.slots() {
            if let Some(w) = self.windows.get_mut(i) {
                w.three_drawables = false;
            }
        }
    }

    /// The user changed Dynamic Type: every view that read `text_scale` renders and lays out again,
    /// so text laid out from it reflows at its new size.
    #[cfg_attr(target_os = "macos", allow(dead_code, reason = "Dynamic Type is iOS's"))]
    pub(crate) fn text_scale_changed(&mut self) {
        self.walk.active = false;
        for i in 0..self.windows.slots() {
            let Some(w) = self.windows.get_mut(i) else { continue };
            if w.closing {
                continue;
            }
            w.needs_layout = true;
            w.drawn_at = None;
            let mut dirty = false;
            for &v in &w.views {
                let s = &mut self.slots[v as usize];
                if s.reads_text_scale {
                    s.dirty = true;
                    dirty = true;
                }
            }
            if dirty {
                self.request_frame(i);
            }
        }
    }

    /// Whether `window` painted an image whose decode has not finished.
    pub(crate) fn awaits_images(&mut self, window: usize) -> bool {
        let images = self.images.get_mut();
        self.windows.get(window).is_some_and(|w| w.waiting) && images.in_flight() + images.queued() > 0
    }

    /// Something landed in the background, or a busy window's frames aged out what an idle one had
    /// queued: the windows still waiting paint again, and ask again if they have to. `except` is the
    /// window that just painted.
    fn wake_waiting(&mut self, except: Option<usize>) {
        let news = self.images.get_mut().take_news() | crate::text::take_outdated();
        if !news {
            return;
        }
        for w in 0..self.windows.slots() {
            if Some(w) != except && self.windows.get(w).is_some_and(|w| w.waiting) {
                self.request_frame(w);
            }
        }
    }
}

impl Cx {
    /// Re-renders `entity` on the next display frame. Call it from its render or a handler for as
    /// long as something is still moving; when nothing asks, the display link pauses again.
    #[track_caller]
    pub fn next_frame<T: View>(&mut self, entity: &Entity<T>) {
        if entity.is_alive(self) {
            self.mark_dirty(entity.id);
        }
    }

    /// Draws window `id` now and sends the frame to the window server before returning, whether or
    /// not anything changed: inside an AppKit tracking loop or layout pass, or for a `.hidden()`
    /// window about to come on screen. Called from a render, or from a handler of a view that
    /// window shows, it draws as the handler's turn ends, because those views are lent out.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn draw_now(&mut self, id: WindowId) {
        let window = id.0 as usize;
        let Some(w) = self.windows.get_mut(window).filter(|w| !w.closing) else { return };
        w.present_now = true;
        let w = &self.windows[window];
        if self.rendering.is_some() || w.views.iter().any(|&v| self.slots[v as usize].value.is_none()) {
            self.request_frame(window);
            if !self.opened.contains(&window) {
                self.opened.push(window);
            }
            return;
        }
        let now = crate::sys::media_time();
        let w = &mut self.windows[window];
        let period = w.platform.refresh_period();
        w.pacing.input_drawing(now, w.platform.refresh_began(now, period), period);
        self.frame(window, now);
    }

    /// The window that `this_window` means, if any is open.
    pub(crate) fn this_index(&self) -> Option<usize> {
        self.current_window
            .filter(|&w| self.windows.get(w).is_some())
            .or_else(|| self.key_index())
            .or_else(|| self.windows.open().filter(|&w| self.windows[w].panel_room.is_none()).last())
    }

    pub(crate) fn key_index(&self) -> Option<usize> {
        self.windows.open().find(|&w| self.windows[w].platform.is_key())
    }

    /// The window whose render or handler is running; a view's timer or spawn callback counts as
    /// its handler. Otherwise the key window, or failing that the newest. With no window open
    /// it's an id that's already closed.
    pub fn this_window(&self) -> WindowId {
        WindowId(self.this_index().map_or(u32::MAX, |w| w as u32))
    }

    /// Whether this is a test run (`run_test`): nothing comes on screen, and `activate_window` only makes a window key.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn is_headless(&self) -> bool {
        platform::headless()
    }

    /// The window keystrokes go to, if it's one of this app's.
    pub fn key_window(&self) -> Option<WindowId> {
        self.key_index().map(|w| WindowId(w as u32))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Cx {
    /// Every open window, front to back. AppKit doesn't order panels or windows that aren't on
    /// screen, so those follow the rest, oldest first.
    pub fn windows(&self) -> Vec<WindowId> {
        let open = |w: &usize| WindowId(*w as u32);
        let mut out: Vec<WindowId> = platform::ordered_windows()
            .into_iter()
            .filter_map(|ns| self.windows.open().find(|&w| self.windows[w].platform.window.id() == ns))
            .map(|w| open(&w))
            .collect();
        for w in self.windows.open() {
            if !out.contains(&open(&w)) {
                out.push(open(&w));
            }
        }
        out
    }

    /// The window's NSWindow on macOS or UIWindow on iOS, for what Coffee doesn't wrap; null once it
    /// has closed or when embedded in a UIView. Good while the window is open.
    pub fn ns_window(&self, id: WindowId) -> *mut std::ffi::c_void {
        #[cfg(target_os = "ios")]
        if platform::embedded() {
            return std::ptr::null_mut();
        }
        self.windows.get(id.0 as usize).map_or(std::ptr::null_mut(), |w| {
            #[cfg(target_os = "macos")]
            w.platform.ensure_titlebar();
            w.platform.window.id()
        })
    }

    /// The view of window `id` that hosts the Metal layer: an NSView on macOS, a UIView on iOS; null
    /// once it has closed. You can move it into your own view hierarchy, such as a split view's pane,
    /// even sized larger than the pane: it lays out to whatever size you give it.
    pub fn ns_view(&self, id: WindowId) -> *mut std::ffi::c_void {
        self.windows.get(id.0 as usize).map_or(std::ptr::null_mut(), |w| {
            #[cfg(target_os = "macos")]
            w.platform.ensure_titlebar();
            w.platform.view.id()
        })
    }

    /// The window's UIWindow on iOS, or null on a Mac. Good while the window is open.
    pub fn ui_window(&self, id: WindowId) -> *mut std::ffi::c_void {
        self.ns_window(id)
    }

    /// The window's UIView on iOS, or null on a Mac: the view that hosts the Metal layer.
    pub fn ui_view(&self, id: WindowId) -> *mut std::ffi::c_void {
        self.ns_view(id)
    }
}

impl Cx {
    /// Safe-area insets of this window in points (Dynamic Island, status bar, home indicator);
    /// re-renders on change. Zero on a Mac.
    pub fn safe_area(&mut self) -> crate::geom::Insets {
        if let Some(v) = self.rendering {
            self.slots[v as usize].reads_insets = true;
        }
        self.this_index().map_or(crate::geom::Insets::ZERO, |w| self.windows[w].safe_area)
    }

    /// Height in points of the software keyboard overlapping the bottom of this window; re-renders on
    /// change. Zero on a Mac, which has no software keyboard.
    pub fn keyboard_inset(&mut self) -> f32 {
        if let Some(v) = self.rendering {
            self.slots[v as usize].reads_insets = true;
        }
        self.this_index().map_or(0.0, |w| self.windows[w].keyboard_inset)
    }

    /// Plays a system haptic tap or notification on iOS (does nothing on macOS).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn haptic(&mut self, kind: crate::style::Haptic) {
        platform::haptic(kind);
    }

    /// The user's Dynamic Type scale on iOS (1.0 at the default size); 1.0 on macOS and web.
    pub fn text_scale(&mut self) -> f32 {
        if let Some(v) = self.rendering {
            self.slots[v as usize].reads_text_scale = true;
        }
        #[cfg(target_arch = "wasm32")]
        let scale = 1.0;
        #[cfg(not(target_arch = "wasm32"))]
        let scale = platform::text_scale();
        scale
    }

    /// Opens the system share sheet for `text` (a message or URL), anchored to `anchor` when given.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn share(&mut self, text: impl std::fmt::Display, anchor: Option<crate::geom::Rect>) {
        #[cfg(target_os = "ios")]
        if crate::platform::host_presents("share") { return; }
        let view = self.this_index().map(|w| self.windows[w].platform.view.id());
        platform::share(&text.to_string(), view, anchor);
    }

    /// Sets window `id`'s title.
    pub fn set_title(&mut self, id: WindowId, title: &str) {
        if let Some(w) = self.windows.get_mut(id.0 as usize) {
            w.platform.set_title(title);
            title.clone_into(&mut w.title);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Cx {
    /// Makes window `sheet`, opened with `.hidden()`, a sheet of window `parent`: attached to it at its top, with `parent` dimmed and out of reach until the sheet closes. It attaches once the
    /// sheet's first frame is drawn, at the end of this turn, and `cx.close_window(sheet)` ends it. Attaching is for a screen: while `parent` is not on screen (a hidden run) AppKit would put
    /// both windows there, so nothing is begun and `sheet_parent` is all that tells the pair.
    pub fn begin_sheet(&mut self, parent: WindowId, sheet: WindowId) {
        #[cfg(target_os = "ios")]
        if crate::platform::host_presents("begin_sheet") { return; }
        if let Some(w) = self.windows.get_mut(sheet.0 as usize) {
            w.sheet_parent = Some(parent);
        }
        self.sheets.push((parent, sheet));
    }

    /// The window `sheet` was made a sheet of by `begin_sheet`, while that window is open.
    pub fn sheet_parent(&self, sheet: WindowId) -> Option<WindowId> {
        self.windows.get(sheet.0 as usize)?.sheet_parent.filter(|p| self.windows.get(p.0 as usize).is_some_and(|w| !w.closing))
    }

    fn attach_sheet(&mut self, parent: WindowId, sheet: WindowId) {
        if !self.windows.get(parent.0 as usize).is_some_and(|w| w.platform.is_visible()) {
            return;
        }
        let (parent, sheet) = (self.ns_window(parent), self.ns_window(sheet));
        if parent.is_null() || sheet.is_null() {
            return;
        }
        // SAFETY: `beginSheet:completionHandler:` takes the sheet window and a block that may be nil, on two live NSWindows; the sheet's content view is live; on the main thread.
        unsafe {
            crate::sys::objc::send::<_, ()>(parent as crate::sys::objc::Id, crate::sel!("beginSheet:completionHandler:"), (sheet as crate::sys::objc::Id, crate::sys::objc::NIL));
            platform::native::restore_default_buttons(crate::sys::objc::send(sheet as crate::sys::objc::Id, crate::sel!("contentView"), ()));
        }
    }

    /// Brings window `id` to the front and makes it key, with the app active. A window opened
    /// `.hidden()` comes on screen this way. Asked for from inside a press in a window of its tab
    /// group, it waits for the button to come up: AppKit leaves both windows on screen otherwise.
    /// In a test run (`run_test`) nothing comes on screen: the window only becomes the key window, so `key_window()` and `is_key_window()` report it and the window that was key loses it; closing it gives key back to the window that had it before.
    pub fn activate_window(&mut self, id: WindowId) {
        if platform::headless() {
            return self.bring_forward(id.0 as usize);
        }
        let windows = &self.windows;
        match self.activation.ask(id.0 as usize, platform::buttons_down(), |a, b| in_one_tab_group(windows, a, b)) {
            Some(window) => self.bring_forward(window),
            None => self.wait_for_release(),
        }
    }

    fn flush_activation(&mut self) {
        let windows = &self.windows;
        match self.activation.due(platform::buttons_down(), |a, b| in_one_tab_group(windows, a, b)) {
            Some(window) => self.bring_forward(window),
            None => self.wait_for_release(),
        }
    }

    fn wait_for_release(&mut self) {
        if self.activation.poll() {
            crate::sys::run_loop_after(1.0 / 60.0, || {
                crate::task::on_main(|cx| {
                    cx.activation.polled();
                    cx.flush_activation();
                })
            });
        }
    }

    fn bring_forward(&mut self, window: usize) {
        if let Some(w) = self.windows.get(window) {
            w.platform.activate();
        }
    }
}

impl Cx {
    /// Device pixels per point of `this_window`, or of the main screen with none open. A view that
    /// reads it while rendering re-renders when it changes.
    pub fn scale_factor(&mut self) -> f32 {
        if let Some(v) = self.rendering {
            self.slots[v as usize].reads_size = true;
        }
        #[cfg(target_arch = "wasm32")]
        let main_scale = || crate::text::build_scale() as f64;
        #[cfg(not(target_arch = "wasm32"))]
        let main_scale = platform::main_screen_scale;
        self.this_index().map_or_else(main_scale, |w| self.windows[w].scale) as f32
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Cx {
    /// Sets window `id`'s corner radius in points: the window server reshapes its corners, clip and
    /// shadow at once, so setting it every frame animates it. `None` goes back to the system's.
    /// Uses AppKit's private `_setCornerRadius:`, and does nothing on a macOS without it.
    pub fn set_corner_radius(&mut self, id: WindowId, radius: Option<f32>) {
        let Some(w) = self.windows.get_mut(id.0 as usize) else { return };
        let wanted = radius.filter(|r| *r > 0.0);
        if w.corner_radius == wanted {
            return;
        }
        if w.corner_radius.is_none() {
            w.system_radius = w.platform.corner_radius().unwrap_or_default() as f32;
        }
        if w.platform.set_corner_radius(wanted.unwrap_or(0.0) as f64) {
            w.corner_radius = wanted;
        }
    }

    /// Window `id`'s corner radius in points now: what `set_corner_radius` set, or the system's.
    pub fn corner_radius(&self, id: WindowId) -> f32 {
        self.windows.get(id.0 as usize).map_or(0.0, |w| w.corner_radius.unwrap_or_else(|| self.system_corner_radius(id)))
    }

    /// The corner radius macOS gives window `id` on its own, whatever `set_corner_radius` set: what
    /// to animate back to. 0 where macOS doesn't say.
    pub fn system_corner_radius(&self, id: WindowId) -> f32 {
        self.windows.get(id.0 as usize).map_or(0.0, |w| match w.corner_radius {
            Some(_) => w.system_radius,
            None => w.platform.corner_radius().unwrap_or_default() as f32,
        })
    }

    /// Window `id`'s frame, titlebar included: `x`, `y` is its top-left in points from the main
    /// screen's top-left, as in `Window::position`. Empty once it has closed.
    pub fn window_frame(&self, id: WindowId) -> crate::geom::Rect {
        self.windows.get(id.0 as usize).map_or(crate::geom::Rect::default(), |w| w.platform.frame())
    }

    /// Moves and sizes window `id`, in the terms `window_frame` reads. `window_size` sees the new
    /// size right away.
    pub fn set_window_frame(&mut self, id: WindowId, frame: crate::geom::Rect) {
        let Some(w) = self.windows.get(id.0 as usize) else { return };
        w.platform.set_frame(frame);
        let (size, scale) = w.platform.size_and_scale();
        self.on_window_event(id.0 as usize, PlatformEvent::Resize { size, scale });
    }

    /// Moves and sizes window `id` as `set_window_frame` does, over `seconds`, eased by AppKit. The
    /// window is laid out and drawn at every step, so `window_size` reads the size it has reached.
    /// An unknown id does nothing.
    pub fn animate_window_frame(&mut self, id: WindowId, frame: crate::geom::Rect, seconds: f32) {
        let Some(w) = self.windows.get(id.0 as usize) else { return };
        w.platform.animate_frame(frame, seconds);
    }
}

impl Cx {
    /// Runs `f(&mut T, to_open, cx)` once AppKit has finished launching, or at once if it has. `to_open` is whether the system started the app to open documents (a double-clicked
    /// file, `open -a App file`): `on_open_urls` is about to run, so an app that opens an untitled window at start should not.
    pub fn on_launched<T: 'static>(&mut self, entity: &Entity<T>, f: impl FnOnce(&mut T, bool, &mut Cx) + 'static) {
        let entity = *entity;
        self.when_launched(entity.id, move |cx, to_open| {
            if entity.is_alive(cx) {
                entity.update(cx, |t, cx| f(t, to_open, cx));
            }
        });
    }

    /// Runs `run` once AppKit has finished launching, or at once if it has; it goes with entity `owner` if that is released first.
    pub(crate) fn when_launched(&mut self, owner: u32, run: impl FnOnce(&mut Cx, bool) + 'static) {
        match self.launched {
            Some(to_open) => run(self, to_open),
            None => self.on_launch.push((owner, Box::new(run))),
        }
    }

    pub(crate) fn finished_launching(&mut self, to_open: bool) {
        self.launched = Some(to_open);
        for (_, f) in std::mem::take(&mut self.on_launch) {
            f(self, to_open);
        }
    }
}

#[cfg(target_os = "macos")]
type QuitCondition = std::rc::Rc<dyn Fn(&mut Cx) -> bool>;

#[cfg(target_os = "macos")]
fn queue_quit(still: Option<QuitCondition>) {
    thread_local! {
        static QUEUED: std::cell::RefCell<Option<Option<QuitCondition>>> = const { std::cell::RefCell::new(None) };
    }
    let schedule = QUEUED.with_borrow_mut(|queued| {
        if queued.is_some() {
            if still.is_none() { *queued = Some(None); }
            return false;
        }
        *queued = Some(still);
        true
    });
    if !schedule { return; }
    crate::sys::run_loop_soon(|| {
        let Some(still) = QUEUED.with_borrow_mut(Option::take) else { return; };
        let approved = match &still {
            Some(check) => crate::task::try_with_cx(|cx| check(cx)),
            None => Some(true),
        };
        match approved {
            Some(true) => platform::ask_to_quit(),
            Some(false) => {},
            None => queue_quit(still),
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
impl Cx {
    /// Keeps the app running after its last window closes, instead of quitting.
    pub fn stay_open_without_windows(&mut self) {
        platform::stay_open_without_windows();
    }

    /// Asks to quit on a clean run-loop turn, honoring quit handlers and any veto (macOS only).
    pub fn quit(&mut self) {
        #[cfg(target_os = "macos")]
        queue_quit(None);
    }

    /// Asks to quit on a clean turn only if `still` permits it then; user quits are unaffected.
    pub fn quit_if(&mut self, still: impl Fn(&mut Cx) -> bool + 'static) {
        #[cfg(target_os = "macos")]
        queue_quit(Some(std::rc::Rc::new(still)));
        #[cfg(not(target_os = "macos"))]
        let _ = still;
    }

    /// Quitting orders every window out first, which plays its close animation, and exits `delay`
    /// later (0.25 s covers AppKit's). Without it the app exits at once and the windows vanish.
    /// `on_quit` handlers run as it exits.
    pub fn quit_after(&mut self, delay: std::time::Duration) {
        platform::quit_after(delay.as_secs_f64());
    }

    /// Runs `f(&mut T, urls, cx)` when the system asks the app to open URLs or files (`file://`
    /// URLs), such as a double-clicked document. The ones that launched the app arrive after setup.
    pub fn on_open_urls<T: 'static>(&mut self, entity: &Entity<T>, f: impl Fn(&mut T, &[String], &mut Cx) + 'static) {
        let entity = *entity;
        self.open_urls.push((
            entity.id,
            std::rc::Rc::new(move |cx: &mut Cx, urls: &[String]| {
                if entity.is_alive(cx) {
                    entity.update(cx, |t, cx| f(t, urls, cx));
                }
            }),
        ));
    }

    /// Runs `f(&mut T, cx)` when the user asks for the running app with no window on screen, by
    /// clicking its Dock icon, say.
    pub fn on_reopen<T: 'static>(&mut self, entity: &Entity<T>, f: impl Fn(&mut T, &mut Cx) + 'static) {
        let entry = bound(entity, f);
        self.reopen.push(entry);
    }

    /// Runs `f(&mut T, cx)` as the app quits, with its windows still open. It must finish before
    /// it returns: the process ends right after.
    pub fn on_quit<T: 'static>(&mut self, entity: &Entity<T>, f: impl Fn(&mut T, &mut Cx) + 'static) {
        let entry = bound(entity, f);
        self.quit.push(entry);
    }

    /// Runs `f(&mut T, cx)` when the app is asked to quit (Cmd-Q, the Dock, logging out, `coffee quit`),
    /// before anything closes, and returns what to do: `true` or `Quit::Yes` quits, `false` or
    /// `Quit::No` keeps the app running, and `Quit::Later` holds the quit while a sheet asks, to be
    /// answered with `cx.reply_to_quit(..)`. One per app; a later call replaces it. `on_quit` runs
    /// after a quit this allows.
    pub fn on_should_quit<T: 'static, R: Into<Quit>>(&mut self, entity: &Entity<T>, f: impl Fn(&mut T, &mut Cx) -> R + 'static) {
        let entity = *entity;
        let ask = move |cx: &mut Cx| {
            if entity.is_alive(cx) { entity.update(cx, |t, cx| f(t, cx)).into() } else { Quit::Yes }
        };
        self.should_quit = Some((entity.id, std::rc::Rc::new(ask)));
    }

    /// Answers a quit whose `on_should_quit` returned `Quit::Later`: `true` quits, `false` keeps the
    /// app running. Called inside that handler it is its answer. Panics if no quit is waiting.
    #[track_caller]
    pub fn reply_to_quit(&mut self, quit: bool) {
        platform::reply_to_quit(quit);
    }

    /// Whether the app opens at login, asked of the system on every call, since the user can change
    /// it in System Settings.
    pub fn login_item(&self) -> LoginItem {
        platform::login_item()
    }

    /// Adds the app to the login items (`true`) or takes it out, unless it is so already, and
    /// returns where that leaves it, or the system's error.
    pub fn set_login_item(&mut self, on: bool) -> Result<LoginItem, String> {
        platform::set_login_item(on)
    }

    /// Whether the system opened the app as a login item. Known once the app has launched: read it
    /// in `on_launched` or later. Panics before that.
    #[track_caller]
    pub fn opened_at_login(&self) -> bool {
        #[cfg(target_os = "macos")]
        assert!(
            self.launched.is_some(),
            "cx.opened_at_login() was read before the app finished launching, when the system has not yet said\n  help: read it in cx.on_launched(&entity, |this, _, cx| ..)"
        );
        platform::opened_at_login()
    }

    /// Whether the app has a Dock icon, and with it an app-switcher entry and a menu bar.
    pub fn dock_icon(&self) -> bool {
        platform::dock_icon()
    }

    /// Shows or hides the Dock icon while the app runs. An app whose Info.plist has `LSUIElement`
    /// starts without one. Hiding takes effect on the next turn of the main loop, so it can be
    /// called as a window closes.
    pub fn set_dock_icon(&mut self, shown: bool) {
        platform::set_dock_icon(shown);
    }

    /// What the app answers to being asked to quit: `Quit::Yes` without an `on_should_quit`. Only a
    /// Mac asks: an iOS app is closed by a swipe from the system, which takes no answer.
    #[cfg(target_os = "macos")]
    pub(crate) fn should_quit(&mut self) -> Quit {
        match self.should_quit.clone() {
            Some((_, ask)) => ask(self),
            None => Quit::Yes,
        }
    }

    pub(crate) fn urls_opened(&mut self, urls: &[String]) {
        for (_, f) in self.open_urls.clone() {
            f(self, urls);
        }
    }

    /// The app was clicked in the Dock with no window on screen (`on_reopen`), which iOS has none of.
    #[cfg(target_os = "macos")]
    pub(crate) fn reopened(&mut self) {
        for (_, f) in self.reopen.clone() {
            f(self);
        }
    }

    /// The app is quitting (`on_quit`), which only AppKit announces.
    #[cfg(target_os = "macos")]
    pub(crate) fn quitting(&mut self) {
        crate::status_item::remove_all(self);
        for (_, f) in self.quit.clone() {
            f(self);
        }
    }
}

impl Cx {
    /// Whether `this_window` is the key window. A view that reads it while rendering re-renders
    /// when that changes.
    pub fn is_key_window(&mut self) -> bool {
        if let Some(v) = self.rendering {
            self.slots[v as usize].reads_focus = true;
        }
        self.this_index().is_some_and(|w| self.windows[w].platform.is_key())
    }

    /// Whether `this_window` draws in a dark appearance (the system's, or one the app set on
    /// NSApp or the window). A view that reads it while rendering re-renders when that changes.
    pub fn is_dark(&mut self) -> bool {
        if let Some(v) = self.rendering {
            self.slots[v as usize].reads_appearance = true;
        }
        self.this_index().is_some_and(|w| self.windows[w].platform.is_dark())
    }

    /// The system's accent colour in `this_window`'s appearance, for selected rows and highlights.
    /// A view that reads it while rendering re-renders when the appearance changes.
    pub fn accent_color(&mut self) -> crate::style::Color {
        if let Some(v) = self.rendering {
            self.slots[v as usize].reads_appearance = true;
        }
        let c = self.this_index().map_or([10.0 / 255.0, 132.0 / 255.0, 1.0], |w| self.windows[w].platform.accent_color());
        crate::style::Color { r: c[0], g: c[1], b: c[2], a: 1.0 }
    }

    /// Where the node with `.key(key)` in this view's own render was laid out last frame, in window
    /// points before any scroll or `cx.slide` moves it: `None` until it has been, or once it's gone. A view that
    /// reads it while rendering re-renders when it changes, for something sized by what another node
    /// measured, such as a fold opening to its body's height. A key is only watched once a render has
    /// asked for it, so that first render gets `None` (nothing is laid out yet) and the next has the rect,
    /// and a handler gets `None` for a key no render has asked for: `cx.anchor(key)` is the painted
    /// rect, there from any handler.
    pub fn rect(&mut self, key: &str) -> Option<crate::geom::Rect> {
        let key = node::key_hash(key);
        let (view, _) = self.running?;
        let rendering = self.rendering == Some(view);
        let frames = &mut self.slots[view as usize].frames;
        match frames.iter_mut().find(|f| f.key == key) {
            Some(f) => {
                f.read |= rendering;
                f.rect
            }
            None => {
                if rendering {
                    frames.push(Watched { key, rect: None, found: None, read: true });
                }
                None
            }
        }
    }

    /// Whether the node with `.key(key)` has keyboard focus in `this_window`. A view that reads it
    /// while rendering re-renders when focus moves.
    pub fn is_focused(&mut self, key: &str) -> bool {
        if let Some(v) = self.rendering {
            self.slots[v as usize].reads_focus = true;
        }
        self.this_index().is_some_and(|w| self.windows[w].input.focus == Some(node::key_hash(key)))
    }

    /// Whether a drag is on in `this_window`: a press held on an `on_drag` node, moved or not, or a
    /// drag from outside over it. With `pressed_at` none, it's from outside. A view that reads it
    /// while rendering re-renders when it changes.
    pub fn dragging(&mut self) -> bool {
        if let Some(v) = self.rendering {
            self.slots[v as usize].reads_focus = true;
        }
        self.this_index().is_some_and(|w| {
            let input = &self.windows[w].input;
            input.dragging.is_some() || input.drag_entered
        })
    }

    /// Re-renders the views that asked whether something has focus, or whether a drag is on.
    pub(crate) fn focus_changed(&mut self, window: usize) {
        self.walk.active = false;
        for i in 0..self.windows[window].views.len() {
            let v = self.windows[window].views[i] as usize;
            if self.slots[v].reads_focus {
                self.slots[v].dirty = true;
                self.request_frame(window);
            }
        }
    }

    /// Puts the keyboard away from a Coffee `input`/`editor`: a scroll drag that starts over one
    /// takes the screen back, as `UIScrollView.keyboardDismissMode = .onDrag` does on iOS. The field
    /// keeps its text and caret; it only stops showing focus and the keyboard.
    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(target_os = "macos", allow(dead_code, reason = "only iOS drags dismiss the keyboard"))]
    pub(crate) fn blur_focused_input(&mut self, window: usize) {
        let Some(w) = self.windows.get(window) else { return };
        let Some(id) = w.input.focus else { return };
        let Some(fi) = w.input.find(id) else { return };
        let n = w.input.nodes[fi as usize];
        let editing = self.tree_of(window, &n).is_some_and(|t| matches!(t.nodes[n.idx() as usize].kind(t), node::Kind::Input { .. }));
        if editing {
            self.set_focus(window, None);
        }
    }

    /// The modifier keys held right now. A view that reads it while rendering re-renders when they
    /// change.
    pub fn mods(&mut self) -> crate::event::Mods {
        if let Some(v) = self.rendering {
            self.slots[v as usize].reads_mods = true;
        }
        self.mods
    }

    /// Notes the modifiers an event carried, re-rendering the views that asked if they changed.
    pub(crate) fn set_mods(&mut self, mods: crate::event::Mods) {
        if self.mods == mods {
            return;
        }
        self.mods = mods;
        for v in 0..self.slots.len() {
            if self.slots[v].reads_mods {
                self.mark_dirty(v as u32);
            }
        }
    }

    /// Re-renders every view of every open window, for something Coffee can't see change (an icon
    /// cache, a thumbnail, a setting). Calls before the next frame are one re-render per window.
    #[track_caller]
    pub fn refresh_windows(&mut self) {
        for window in 0..self.windows.slots() {
            self.refresh_window(WindowId(window as u32));
        }
    }

    /// Re-renders every view of one window, as `refresh_windows` does for all of them.
    #[track_caller]
    pub fn refresh_window(&mut self, id: WindowId) {
        self.walk.active = false;
        let window = id.0 as usize;
        let Some(w) = self.windows.get(window) else { return };
        for &v in &w.views {
            self.slots[v as usize].dirty = true;
        }
        self.request_frame(window);
    }

    /// The size in points of `this_window`. A view that reads it while rendering re-renders when
    /// the window resizes.
    pub fn window_size(&mut self) -> crate::geom::Size {
        if let Some(v) = self.rendering {
            self.slots[v as usize].reads_size = true;
        }
        self.this_index().map_or(crate::geom::Size::default(), |w| {
            let w = &self.windows[w];
            crate::geom::Size { w: w.size.width as f32, h: w.size.height as f32 }
        })
    }

    /// How many frames have been drawn since launch, for an fps readout. Coffee draws only when
    /// something changed, so a still window adds nothing.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Runs `f(&mut T, cx)` each time a window becomes key: at launch, and whenever the user
    /// comes back to the app or clicks into the window.
    pub fn on_activate<T: 'static>(&mut self, entity: &Entity<T>, f: impl Fn(&mut T, &mut Cx) + 'static) {
        let entry = bound(entity, f);
        self.activate.push(entry);
    }

    /// Runs `f(&mut T, cx)` each time a window stops being key: whenever the user leaves the app
    /// or clicks into another window.
    pub fn on_deactivate<T: 'static>(&mut self, entity: &Entity<T>, f: impl Fn(&mut T, &mut Cx) + 'static) {
        let entry = bound(entity, f);
        self.deactivate.push(entry);
    }

    /// Opens a window showing `root`, from setup or any handler, at any time.
    #[track_caller]
    pub fn window<T: View>(&mut self, window: Window, root: Entity<T>) -> WindowId {
        self.walk.active = false;
        assert!(root.is_alive(self), "cx.window got an entity that was released\n  help: make a new one with cx.new(..)");
        let slot = &mut self.slots[root.id as usize];
        slot.render = Some(node::render_fn::<T>());
        if slot.tree.is_none() {
            slot.tree = Some(Box::default());
            slot.leaf = true;
        }
        let index = self.windows.slots();
        slot.windows.push(index as u32);
        let handler: crate::platform::Handler = Box::new(move |event| crate::task::with_cx(move |cx| cx.on_window_event(index, event)));
        self.open_window(window.opts, root.id, index, handler);
        WindowId(index as u32)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn open_window(&mut self, options: WindowOptions, root: u32, index: usize, handler: platform::Handler) {
        #[cfg(target_os = "macos")]
        let adopted = self.hot.incoming.pop_front();
        #[cfg(target_os = "macos")]
        let pw = match &adopted {
            Some(snap) => PlatformWindow::adopt(snap.ns_window as crate::sys::objc::Id, &options, self.gpu.borrow().device.id(), index, handler),
            None => PlatformWindow::open(&options, self.gpu.borrow().device.id(), index, handler),
        };
        #[cfg(target_os = "ios")]
        let pw = PlatformWindow::open(&options, self.gpu.borrow().device.id(), index, handler);
        let (size, scale) = pw.size_and_scale();
        let three_drawables = cfg!(target_os = "ios") && pw.refresh_hz() > 60.0;
        crate::text::set_scale(scale as f32);
        self.windows.0.push(Some(Box::new(WindowState {
            platform: pw,
            root,
            title: options.title,
            size,
            scale,
            input: InputState::default(),
            #[cfg(all(feature = "preheat", target_os = "macos"))]
            preload: None,
            native: Default::default(),
            live_resize: false,
            #[cfg(target_os = "macos")]
            last_live_draw: f64::NEG_INFINITY,
            present_now: false,
            three_drawables,
            native_wrote: false,
            queue: Default::default(),
            drawn: crate::scene::Scene::default(),
            drawn_upper: crate::scene::Scene::default(),
            drawn_at: None,
            spins: [false; 2],
            #[cfg(not(target_arch = "wasm32"))]
            breaths: [f64::INFINITY; 2],
            #[cfg(not(target_arch = "wasm32"))]
            breath_timer: None,
            upper_spins: false,
            slides: Vec::new(),
            pacing: Default::default(),
            uncommitted: 0,
            last_flush: f64::NEG_INFINITY,
            key: options.activate && !options.hidden && !options.borderless && !options.show_after_launch,
            closing: false,
            appkit_closing: false,
            sheet_parent: None,
            on_closed: Vec::new(),
            should_close: None,
            system_radius: 0.0,
            corner_radius: None,
            frame_requested: false,
            asleep: false,
            panel_room: None,
            needs_layout: true,
            layout: Default::default(),
            moved: false,
            frames: 0,
            views: vec![root],
            item_trees: KeyMap::default(),
            scrollers: KeyMap::default(),
            ever_indicators: false,
            #[cfg(not(target_arch = "wasm32"))]
            bar_wake: Default::default(),
            has_scroll_listeners: false,
            scroll_pending: KeyMap::default(),
            fields: KeyMap::default(),
            active_field: None,
            #[cfg(target_os = "macos")]
            native_caret_spec: None,
            #[cfg(target_os = "macos")]
            caret_timer: None,
            select_on_focus: None,
            waiting: false,
            tips: Vec::new(),
            safe_area: crate::geom::Insets::ZERO,
            keyboard_inset: 0.0,
            culled: false,
            big_kids: Vec::new(),
            #[cfg(target_os = "macos")]
            splice: None,
            #[cfg(not(target_arch = "wasm32"))]
            view_tapes: Vec::new(),
            hot_morph: None,
        })));
        self.request_frame(index);
        self.opened.push(index);
        #[cfg(target_os = "macos")]
        if let Some(snap) = adopted {
            crate::hot::restore_window(self, index, snap);
        }
    }

    /// Closes a window, as its red button does. From its own handler it finishes when the handler
    /// returns. Its root and the views only it shows are released; a closed `id` does nothing.
    pub fn close_window(&mut self, id: WindowId) {
        self.begin_close(id.0 as usize, false);
    }

    /// Runs `f` on `entity` when window `id` closes, by the red button or by code, before its root
    /// and views are released. Does nothing if the window has already closed.
    pub fn on_window_closed<T: 'static>(&mut self, id: WindowId, entity: &Entity<T>, f: impl FnOnce(&mut T, &mut Cx) + 'static) {
        let entity = *entity;
        if let Some(w) = self.windows.get_mut(id.0 as usize) {
            w.on_closed.push(Box::new(move |cx| {
                if entity.is_alive(cx) {
                    entity.update(cx, f);
                }
            }));
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Cx {
    /// Runs `f(&mut T, cx)` when AppKit asks whether window `id` may close, by its red button, Cmd-W
    /// or Close in the Window menu. `false` keeps the window open; the app can ask the user first
    /// with `cx.alert(..)` and then close it with `cx.close_window(id)`, which doesn't ask again.
    /// Inside `f`, `cx.this_window()` is that window. One per window; a later call replaces it.
    pub fn on_should_close<T: 'static>(&mut self, id: WindowId, entity: &Entity<T>, f: impl Fn(&mut T, &mut Cx) -> bool + 'static) {
        let entity = *entity;
        let Some(w) = self.windows.get_mut(id.0 as usize) else { return };
        w.should_close = Some(std::rc::Rc::new(move |cx: &mut Cx| !entity.is_alive(cx) || entity.update(cx, |t, cx| f(t, cx))));
        w.platform.ask_before_closing();
    }

    /// Whether window `window` may close: its `on_should_close` doesn't object. Asked by AppKit's
    /// close button and ⌘W; iOS closes a window only when the app says so.
    #[cfg(target_os = "macos")]
    pub(crate) fn allows_close(&mut self, window: usize) -> bool {
        let Some(ask) = self.windows.get(window).and_then(|w| w.should_close.clone()) else { return true };
        let prev = self.current_window.replace(window);
        let allowed = ask(self);
        self.current_window = prev;
        allowed
    }

    /// Closes `window` unless its `on_should_close` objects: AppKit asked from inside a handler, where
    /// the answer had to wait for a clean turn.
    #[cfg(target_os = "macos")]
    pub(crate) fn close_if_allowed(&mut self, window: usize) {
        if self.windows.get(window).is_some_and(|w| !w.closing) && self.allows_close(window) {
            self.begin_close(window, false);
        }
    }

    /// Sets the file window `id` stands for, shown as the icon in its title bar, and whether it has
    /// unsaved changes, shown as the dot in its close button. `None` and `false` clear them.
    pub fn set_document(&mut self, id: WindowId, path: Option<&std::path::Path>, edited: bool) {
        if let Some(w) = self.windows.get(id.0 as usize) {
            w.platform.set_document(path.map(|p| p.to_string_lossy()).as_deref(), edited);
        }
    }

    /// Enters full screen, or leaves it, for window `id`, as the green button does.
    pub fn toggle_full_screen(&mut self, id: WindowId) {
        if let Some(w) = self.windows.get(id.0 as usize) {
            w.platform.toggle_full_screen();
        }
    }

    /// Whether `this_window` is in full screen or entering it. A view that reads it while rendering
    /// re-renders when the window resizes, which entering and leaving do.
    pub fn is_full_screen(&mut self) -> bool {
        if let Some(v) = self.rendering {
            self.slots[v as usize].reads_size = true;
        }
        self.this_index().is_some_and(|w| self.windows[w].platform.is_full_screen())
    }
}

impl Cx {
    fn begin_close(&mut self, window: usize, _appkit_closing: bool) {
        let Some(w) = self.windows.get_mut(window).filter(|w| !w.closing) else { return };
        w.closing = true;
        #[cfg(not(target_arch = "wasm32"))]
        {
            w.appkit_closing = _appkit_closing;
        }
        #[cfg(target_os = "macos")]
        {
            w.platform.set_frames_paused(true);
            self.sync_native_caret(window);
        }
        self.closing.push(window);
    }

    /// Runs when the main thread's current turn ends and nothing is lent out, not even a handler's
    /// own view: finishes the windows that closed during it and draws the ones that opened, so a
    /// window can close itself from its own handler and a new one reaches the screen with content.
    pub(crate) fn end_turn(&mut self) {
        let mut announced = false;
        loop {
            if !self.closing.is_empty() {
                let window = self.closing.remove(0);
                self.finish_close(window);
            } else if let Some(window) = self.drag_left.pop() {
                if self.windows.open().any(|w| w == window) {
                    self.drag_targets(window, None);
                }
            } else {
                #[cfg(not(target_arch = "wasm32"))]
                if !self.opened.is_empty() {
                    let window = self.opened.remove(0);
                    self.on_window_event(window, PlatformEvent::Frame { now: crate::sys::media_time() });
                    continue;
                } else if !self.sheets.is_empty() {
                    let (parent, sheet) = self.sheets.remove(0);
                    self.attach_sheet(parent, sheet);
                    continue;
                }
                if std::mem::replace(&mut announced, true) {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        self.refresh_toolbars();
                        crate::popover::sync(self);
                        crate::status_item::sync(self);
                    }
                    return;
                }
                for window in 0..self.windows.slots() {
                    if self.windows.get(window).is_some_and(|w| !w.closing && w.input.focus != w.input.told_focus) {
                        self.announce_focus(window);
                    }
                }
            }
        }
    }

    /// Frees everything a closing window holds, and the views only it shows.
    fn finish_close(&mut self, window: usize) {
        #[cfg(all(feature = "preheat", target_os = "macos"))]
        self.cancel_preloads(window);
        self.deactivate_field(window);
        if let Some(id) = self.windows[window].input.focus {
            self.commit_field(window, id, false);
        }
        self.held_keys.retain(|h| h.window != window);
        let prev = self.current_window.replace(window);
        for f in std::mem::take(&mut self.windows[window].on_closed) {
            f(self);
        }
        self.current_window = prev;
        for other in self.windows.open().collect::<Vec<_>>() {
            self.render_window(other);
        }
        let w = self.windows.0[window].take().expect("a window closes once");
        for &v in &w.views {
            self.slots[v as usize].windows.retain(|&x| x != window as u32);
        }
        for &v in &w.views {
            if self.slots[v as usize].windows.is_empty() {
                self.release_slot(v);
            }
        }
        #[cfg(target_arch = "wasm32")]
        self.close_canvas(w.scale as f32);
        #[cfg(not(target_arch = "wasm32"))]
        {
            w.native.clear();
            crate::a11y::window_closed(window);
        }
        crate::text::window_closed(window);
        #[cfg(not(target_arch = "wasm32"))]
        {
            #[cfg(target_os = "macos")]
            self.gpu.get_mut().drop_window(w.platform.layer);
            let WindowState { platform, appkit_closing, .. } = *w;
            platform.destroy(appkit_closing);
            for upper in [false, true] {
                self.gpu.get_mut().free_pictures(Some((window, upper)));
            }
        }
    }

    /// Scrolls the container around the focused field so the software keyboard doesn't cover it: the
    /// field's bottom comes up to the top of the keyboard, eased like any other `scroll_to`.
    fn reveal_field(&mut self, window: usize) {
        let w = &self.windows[window];
        let Some(id) = w.active_field.or(w.input.focus) else { return };
        let Some(at) = w.input.find(id) else { return };
        let node = w.input.nodes[at as usize];
        let visible = w.size.height as f32 - w.keyboard_inset;
        let hidden = node.rect.y + node.rect.h - visible;
        if hidden <= 0.0 {
            return;
        }
        let mut above = w.input.nodes.parent_at(at);
        let mut container = None;
        while above != crate::node::NONE {
            let n = w.input.nodes[above as usize];
            let scrolls = self.tree_of(window, &n).and_then(|t| crate::scrolling::scroll_axes(t.nodes[n.idx() as usize].style.overflow));
            if scrolls == Some((false, true)) {
                container = Some(n.id);
                break;
            }
            above = w.input.nodes.parent_at(above);
        }
        let Some(container) = container else { return };
        let now = crate::sys::media_time();
        let Some(scroller) = self.windows[window].scrollers.get_mut(&container) else { return };
        let mut offset = scroller.state.offset();
        offset.y += hidden;
        scroller.state.scroll_to(offset, true, now);
        self.request_frame(window);
    }

    pub(crate) fn on_window_event(&mut self, window: usize, event: PlatformEvent) {
        if self.windows.get(window).is_none_or(|w| w.closing) {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(r) = &mut self.recorder {
            r.record(window, &event);
        }
        let prev = self.current_window.replace(window);
        #[cfg(not(target_arch = "wasm32"))]
        crate::text::set_scale(self.windows[window].scale as f32);
        #[cfg(not(target_arch = "wasm32"))]
        let input = match &event {
            PlatformEvent::Frame { .. } | PlatformEvent::Resize { .. } | PlatformEvent::Close | PlatformEvent::LiveResize(_)
            | PlatformEvent::Focus(_) | PlatformEvent::Appearance | PlatformEvent::Insets { .. } => None,
            PlatformEvent::TextEdit { text: Some(_), .. } => Some(InputFrame::Edit),
            PlatformEvent::MouseUp { .. } => Some(InputFrame::Release),
            _ => Some(InputFrame::Other),
        };
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(event, PlatformEvent::Resize { .. } | PlatformEvent::LiveResize(_) | PlatformEvent::Appearance | PlatformEvent::Insets { .. }) {
            self.windows[window].drawn_at = None;
        }
        match event {
            #[cfg(target_arch = "wasm32")]
            PlatformEvent::Frame { now } => self.frame(window, now),
            #[cfg(target_arch = "wasm32")]
            PlatformEvent::Resize { size, scale } => self.resize_canvas(window, size, scale),
            #[cfg(not(target_arch = "wasm32"))]
            PlatformEvent::Frame { .. } if !self.windows[window].frame_requested || self.held(window) => {}
            #[cfg(not(target_arch = "wasm32"))]
            PlatformEvent::Frame { now, .. } => {
                crate::probe::frame_begin();
                let step = crate::probe::step(now);
                if let crate::probe::Step::Scroll { id, y, first, rerender } = step {
                    if first {
                        self.perf.reset();
                    }
                    self.windows[window].scroll_pending.insert(id, (crate::geom::Point { x: 0.0, y }, false));
                    if rerender {
                        let root = self.windows[window].root;
                        self.walk.active = false;
                        self.slots[root as usize].dirty = true;
                    }
                }
                self.frame(window, now);
                match step {
                    crate::probe::Step::Off => {}
                    crate::probe::Step::Finish => crate::probe::finish(&self.perf.report(self.refresh_hz(window))),
                    _ => self.request_frame(window),
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            PlatformEvent::Resize { size, scale } => {
                self.walk.active = false;
                let w = &mut self.windows[window];
                if w.size != size || w.scale != scale {
                    w.queue.resized();
                    if w.scale != scale {
                        crate::layout::measures_changed();
                        self.images.get_mut().forget_symbol_metrics();
                    }
                    w.size = size;
                    w.scale = scale;
                    w.needs_layout = true;
                    crate::toolbar::stop_waiting(Some(w.platform.window.id()));
                    for &v in &w.views {
                        let s = &mut self.slots[v as usize];
                        s.dirty |= s.reads_size;
                    }
                    let live = w.live_resize;
                    self.request_frame(window);
                    if live {
                        self.draw_input_frame(window, InputFrame::LiveResize);
                    } else {
                        self.draw_now(WindowId(window as u32));
                    }
                }
            }
            PlatformEvent::Close => self.begin_close(window, true),
            PlatformEvent::MouseMove { pos, mods, dragging } => self.on_mouse_move(window, pos, mods, dragging),
            PlatformEvent::MouseExit => self.on_mouse_exit(window),
            PlatformEvent::MouseDown { pos, button: MouseButton::Middle, mods, .. } => self.on_middle_down(window, pos, mods),
            PlatformEvent::MouseUp { pos, button: MouseButton::Middle, mods } => self.on_middle_up(window, pos, mods),
            PlatformEvent::MouseDown { pos, button, clicks, mods } => {
                #[cfg(not(target_arch = "wasm32"))]
                self.activation.press(window);
                self.on_mouse_down(window, pos, button, clicks, mods);
                #[cfg(not(target_arch = "wasm32"))]
                self.activation.handled();
                #[cfg(not(target_arch = "wasm32"))]
                self.flush_activation();
            }
            PlatformEvent::MouseUp { pos, button, mods } => {
                self.on_mouse_up(window, pos, button, mods);
                #[cfg(not(target_arch = "wasm32"))]
                self.activation.release();
                #[cfg(not(target_arch = "wasm32"))]
                self.flush_activation();
            }
            PlatformEvent::Key { down: true, key, text, mods, repeat } => {
                #[cfg(all(feature = "preheat", target_os = "macos"))]
                self.preload_key(window, &key, &text, mods, repeat);
                #[cfg(not(all(feature = "preheat", target_os = "macos")))]
                self.on_key(window, &key, &text, mods, repeat);
            }
            PlatformEvent::Key { down: false, key, text, mods, .. } => {
                self.on_key_up(window, &key, &text, mods);
            }
            PlatformEvent::ModsChanged(mods) => self.set_mods(mods),
            PlatformEvent::Drop { pos, paths, mods } => self.on_drop(window, pos, &paths, mods),
            PlatformEvent::Magnify { pos, delta, phase, .. } => self.on_pinch(window, pos, delta, phase, 1),
            PlatformEvent::SmartMagnify { pos } => self.on_pinch(window, pos, 0.0, Phase::None, 2),
            PlatformEvent::Scroll { pos, delta, precise, phase, momentum, mods, time, velocity } => {
                self.set_mods(mods);
                #[cfg(target_os = "ios")]
                if phase == Phase::Began
                    && momentum == Phase::None
                    && let Some(view) = self.windows.get(window).map(|w| w.platform.view.id())
                {
                    crate::platform::resign_keyboard(view);
                    self.blur_focused_input(window);
                }
                self.on_scroll(window, pos, delta, precise, phase, momentum, mods, time, velocity)
            }
            #[cfg(not(target_arch = "wasm32"))]
            PlatformEvent::Native { id, value, text, phase } => self.on_native(window, id, value, &text, phase),
            PlatformEvent::DragEntered { pos, paths, mods } => self.on_drag_entered(window, pos, paths, mods),
            PlatformEvent::DragOver { pos, mods } => self.on_drag_moved(window, pos, mods),
            PlatformEvent::DragExited => self.on_drag_exited(window),
            PlatformEvent::Focus(key) => {
                #[cfg(not(target_arch = "wasm32"))]
                if !platform::headless() {
                    self.set_mods(platform::current_mods());
                }
                #[cfg(target_arch = "wasm32")]
                if !key {
                    self.set_mods(Default::default());
                }
                self.windows[window].key = key;
                #[cfg(all(feature = "preheat", target_os = "macos"))]
                if key && self.windows[window].preload.is_some() { self.preload_power(window); }
                if !key {
                    #[cfg(target_os = "macos")]
                    self.sync_native_caret(window);
                    self.release_held_keys(window);
                }
                self.focus_changed(window);
                #[cfg(target_os = "macos")]
                let repaint = self.windows[window].active_field.is_some() || self.windows[window].drawn_at.is_none();
                #[cfg(not(target_os = "macos"))]
                let repaint = true;
                if repaint {
                    #[cfg(not(target_arch = "wasm32"))]
                    { self.windows[window].drawn_at = None; }
                    self.request_repaint(window);
                }
                if key {
                    for (_, f) in self.activate.clone() {
                        f(self);
                    }
                } else {
                    for (_, f) in self.deactivate.clone() {
                        f(self);
                    }
                }
            }
            PlatformEvent::Appearance => {
                self.walk.active = false;
                #[cfg(not(target_arch = "wasm32"))]
                crate::platform::forget_system_colors();
                for i in 0..self.windows[window].views.len() {
                    let v = self.windows[window].views[i] as usize;
                    if self.slots[v].reads_appearance {
                        self.slots[v].dirty = true;
                        self.request_frame(window);
                    }
                }
            }
            PlatformEvent::Insets { safe_area, keyboard } => {
                self.walk.active = false;
                let (changed, grew) = {
                    let w = &mut self.windows[window];
                    let changed = w.safe_area != safe_area || w.keyboard_inset != keyboard;
                    let grew = keyboard > w.keyboard_inset;
                    if changed {
                        w.safe_area = safe_area;
                        w.keyboard_inset = keyboard;
                    }
                    (changed, grew)
                };
                if changed {
                    for i in 0..self.windows[window].views.len() {
                        let v = self.windows[window].views[i] as usize;
                        if self.slots[v].reads_insets {
                            self.slots[v].dirty = true;
                            self.request_frame(window);
                        }
                    }
                    if grew {
                        self.reveal_field(window);
                    }
                    self.request_repaint(window);
                }
            }
            #[cfg(target_os = "macos")]
            PlatformEvent::TextEdit { input: crate::platform::textclient::CLIENT_INPUT, .. } => {
                let view = self.windows[window].platform.view.id();
                crate::platform::textclient::changed(self, view);
            }
            PlatformEvent::TextEdit { input, text } => {
                self.on_text_edit(window, input, text);
                #[cfg(not(target_arch = "wasm32"))]
                crate::a11y::value_changed(self, window, input);
            }
            #[cfg(not(target_arch = "wasm32"))]
            PlatformEvent::LiveResize(on) => {
                let w = &mut self.windows[window];
                #[cfg(target_os = "macos")]
                if w.live_resize != on {
                    w.last_live_draw = f64::NEG_INFINITY;
                }
                #[cfg(target_os = "macos")]
                let started = on && !w.live_resize;
                #[cfg(target_os = "macos")]
                let ended = !on && w.live_resize;
                #[cfg(target_os = "macos")]
                let (screen, layer) = (started.then(|| w.platform.screen_pixels()), w.platform.layer);
                w.live_resize = on;
                #[cfg(target_os = "macos")]
                if let Some(screen) = screen {
                    self.gpu.get_mut().resize_screen = screen;
                }
                #[cfg(target_os = "macos")]
                if ended {
                    self.finish_resize();
                    if self.gpu.get_mut().end_live_resize(layer) {
                        self.request_frame(window);
                    }
                }
            }
            #[cfg(target_arch = "wasm32")]
            _ => unreachable!("the browser cannot send a native control or live resize event"),
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(input) = input {
            self.draw_input_frame(window, input);
        }
        self.current_window = prev;
    }
}

#[cfg(not(target_arch = "wasm32"))]
enum InputFrame {
    LiveResize,
    Edit,
    Release,
    Other,
}

#[cfg(not(target_arch = "wasm32"))]
impl Cx {
    /// Draws the frame an input event dirtied inside that event, if `Pacing` says to. What that
    /// frame asked of a child window, such as a panel's new content, lands with it.
    fn draw_input_frame(&mut self, window: usize, input: InputFrame) {
        if cfg!(target_os = "ios") && !crate::platform::headless() && !self.windows.get(window).is_some_and(|w| w.present_now) {
            return;
        }
        let now = crate::sys::media_time();
        if !self.take_input_frame(window, now, input) || self.held(window) {
            return;
        }
        self.frame(window, now);
        for child in 0..self.windows.slots() {
            let waiting = child != window
                && self.windows.get(child).is_some_and(|w| {
                    w.frame_requested
                        && !w.pacing.moving
                        && self.windows.get(window).is_some_and(|parent| w.platform.is_shown_child_of(&parent.platform))
                        && w.views.iter().all(|&v| self.slots[v as usize].value.is_some())
                });
            if waiting && self.take_input_frame(child, now, InputFrame::Other) && !self.held(child) {
                self.frame(child, now);
            }
        }
    }

    /// Whether `window`'s next frame sits this refresh out, so its queue of presented frames empties
    /// (`queue.rs`). What it's waiting for stays requested, so the next tick draws it once that's over,
    /// with no further input. Something that must reach the screen now doesn't wait. iOS presents
    /// each frame as the refresh begins and has no window server queue to drain, so it never waits.
    fn held(&self, window: usize) -> bool {
        !cfg!(target_os = "ios") && self.windows.get(window).is_some_and(|w| !w.use_tiles() && !w.present_now && !w.live_resize && w.queue.holding(crate::sys::media_time()))
    }

    /// True if `window` has a frame waiting that input at `now` should draw.
    fn take_input_frame(&mut self, window: usize, now: f64, input: InputFrame) -> bool {
        let Some(w) = self.windows.get_mut(window).filter(|w| w.frame_requested && !w.closing) else { return false };
        let period = w.platform.refresh_period();
        let began = w.platform.refresh_began(now, period);
        match input {
            #[cfg(target_os = "macos")]
            InputFrame::LiveResize if w.use_tiles() && w.drawn_upper.primitives.is_empty() => {
                if w.uncommitted >= 2 || self.running.is_some() || self.rendering.is_some()
                    || now - w.last_live_draw < period / 2.0
                {
                    return false;
                }
                w.last_live_draw = now;
                w.pacing.input_drawing(now, began, period);
                true
            }
            #[cfg(target_os = "macos")]
            InputFrame::Edit if !w.live_resize && !w.present_now && !w.pacing.moving
                && w.use_tiles() && w.drawn_upper.primitives.is_empty() => w.pacing.edit(now, began, period),
            InputFrame::Release => w.pacing.release(now, began, period),
            _ => w.pacing.input(now, began, period),
        }
    }

    /// `window`'s display link ticked for the refresh that began at `now`.
    pub(crate) fn ticked(&mut self, window: usize, now: f64) {
        if self.windows.get(window).is_some_and(|w| w.uncommitted > 0) {
            self.turned(window);
        }
        let Some(w) = self.windows.get_mut(window).filter(|w| w.frame_requested) else { return };
        if cfg!(target_os = "ios") {
            self.on_window_event(window, PlatformEvent::Frame { now });
            return;
        }
        let period = w.platform.refresh_period();
        if w.pacing.tick_draws(now, period) {
            self.on_window_event(window, PlatformEvent::Frame { now });
        } else if w.pacing.overdue.is_none()
            && let Some(at) = w.pacing.overdue_at(now, period)
        {
            let timer = crate::sys::main_timer(at - crate::sys::media_time(), move || crate::task::with_cx(move |cx| cx.overdue(window)));
            w.pacing.overdue = Some(timer);
        }
    }

    /// The event a tick stood aside for hasn't come by the time `Pacing` named.
    fn overdue(&mut self, window: usize) {
        if self.windows.get(window).is_some_and(|w| w.uncommitted > 0) {
            self.turned(window);
        }
        let now = crate::sys::media_time();
        let Some(w) = self.windows.get_mut(window) else { return };
        w.pacing.overdue = None;
        let period = w.platform.refresh_period();
        if w.frame_requested && !w.closing && w.pacing.overdue_draws(now, w.platform.refresh_began(now, period), period) {
            self.on_window_event(window, PlatformEvent::Frame { now });
        }
    }

    /// The run loop turned since `window` presented. Nothing a caller opened is
    /// still open, so this commits what's pending, which also gives back the drawables it holds.
    pub(crate) fn turned(&mut self, window: usize) {
        platform::flush();
        if let Some(w) = self.windows.get_mut(window) {
            w.uncommitted = 0;
        }
    }

    #[cold]
    #[inline(never)]
    fn force_perf_frame(&mut self, window: usize, root: u32) {
        self.perf_force -= 1;
        let w = &mut self.windows[window];
        w.drawn_at = None;
        match self.perf_scroll {
            Some(id) => {
                let at = w.scrollers.get(&id).map(|s| s.state.offset()).unwrap_or_default();
                w.scroll_pending.insert(id, (crate::geom::Point { x: at.x, y: at.y + 8.0 }, false));
            }
            None => {
                self.walk.active = false;
                self.slots[root as usize].dirty = true;
            }
        }
        self.request_frame(window);
    }

    /// A blink changes only the host layer, even in an otherwise completely idle window.
    #[cfg(target_os = "macos")]
    fn sync_native_caret(&mut self, window: usize) {
        let Some(w) = self.windows.get_mut(window) else { return };
        let Some((rect, rgba)) = w.native_caret_spec.filter(|_| w.key && !w.closing) else {
            w.caret_timer = None;
            w.platform.set_caret(None);
            return;
        };
        let now = crate::sys::media_time();
        let (shown, next_in) = crate::editing::native_caret_at((now - self.blink_from).max(0.0));
        w.platform.set_caret(Some(platform::NativeCaret { rect, rgba, shown }));
        let edge = now + next_in;
        if w.caret_timer.as_ref().is_some_and(|(_, at)| *at > now && (*at - edge).abs() <= 1e-6) {
            return;
        }
        let timer = crate::sys::main_timer(next_in.max(0.01), move || {
            crate::task::with_cx(move |cx| cx.tick_native_caret(window));
        });
        w.caret_timer = Some((timer, edge));
    }

    #[cfg(target_os = "macos")]
    fn tick_native_caret(&mut self, window: usize) {
        let Some(w) = self.windows.get_mut(window) else { return };
        w.caret_timer = None;
        self.sync_native_caret(window);
    }

    /// Sets one timer for the next step of the breaths Coffee draws itself in `window`, which asks for the frame that draws it.
    fn arm_breath(&mut self, window: usize) {
        let w = &mut self.windows[window];
        let at = w.breaths[0].min(w.breaths[1]);
        if at == f64::INFINITY {
            w.breath_timer = None;
            return;
        }
        let now = crate::sys::media_time();
        if w.breath_timer.as_ref().is_some_and(|(_, armed)| *armed > now && (*armed - at).abs() <= 1e-6) {
            return;
        }
        let timer = crate::sys::main_timer((at - now).max(0.0) + 0.001, move || {
            crate::task::with_cx(move |cx| cx.breath_stepped(window));
        });
        w.breath_timer = Some((timer, at));
    }

    fn breath_stepped(&mut self, window: usize) {
        let Some(w) = self.windows.get_mut(window) else { return };
        w.breath_timer = None;
        self.request_frame(window);
    }

    /// Retire the previous tile while the drawable still has the size it was drawn for.
    #[cfg(target_os = "macos")]
    pub(crate) fn finish_before_resize(&mut self, window: usize) {
        if self.windows.get(window).is_some_and(|w| w.live_resize && !w.closing) {
            self.finish_resize();
        }
    }

    /// A queued completion or the next resize, draw or trim can be first to retire a live resize.
    #[cfg(target_os = "macos")]
    pub(crate) fn finish_resize(&mut self) {
        if let Some((window, host)) = self.gpu.get_mut().finish_resize()
            && let Some(w) = self.windows.get_mut(window)
            && !w.closing && w.platform.layer as usize == host
        {
            w.drawn_at = None;
            self.request_frame(window);
        }
    }

    /// Fast idle settle (~125 ms after drawing stops): finish any deferred live resize and free a
    /// lone change's spare surface, without evicting warm GPU slabs, frame buffers, or shaped text
    /// between keystrokes.
    #[cfg(target_os = "macos")]
    pub(crate) fn settle_idle_window(&mut self, window: usize) {
        self.finish_resize();
        let Some(w) = self.windows.get(window).filter(|w| !w.frame_requested && !w.closing) else { return };
        self.gpu.get_mut().settle_window(w.platform.layer);
    }

    /// The display link stayed idle: release staging storage, and shared text caches if all did.
    #[cfg(target_os = "macos")]
    pub(crate) fn trim_idle_window(&mut self, window: usize) {
        self.finish_resize();
        let Some(w) = self.windows.get(window).filter(|w| !w.frame_requested && !w.closing) else { return };
        self.gpu.get_mut().trim_window(w.platform.layer);
        if !self.windows.open().any(|i| self.windows[i].frame_requested && !self.windows[i].asleep) {
            crate::text::trim_idle();
        }
    }

    #[cfg(target_os = "macos")]
    #[inline]
    fn static_paint(&self, w: &WindowState) -> Option<StaticPaint> {
        if self.windows.slots() != 1 || w.views.as_slice() != [w.root] || self.paint_effects || self.paint_skipped
            || self.rendering.is_some() || self.running.is_some() || self.anims.active() || w.moved
            || w.pacing.moving || w.layout.fresh_transitions || w.hot_morph.is_some() || !w.slides.is_empty()
            || w.waiting || w.live_resize || w.present_now || w.native_wrote || !w.native.is_empty()
            || !w.fields.is_empty() || w.active_field.is_some() || w.select_on_focus.is_some()
            || w.has_scroll_listeners || w.ever_indicators || w.spins != [false; 2] || w.breaths != [f64::INFINITY; 2]
        { return None; }
        StaticPaint::capture(self.paint_pass, &self.slots[w.root as usize], &w.input, &w.scrollers,
            !w.scroll_pending.is_empty(), w.needs_layout, self.perf_force)
    }

    /// Draws `window` now. Only its own requests and layout are spent; other windows' stay theirs.
    pub(crate) fn frame(&mut self, window: usize, now: f64) {
        let started = crate::sys::media_time();
        let Some(w) = self.windows.get_mut(window).filter(|w| !w.closing) else { return };
        if w.asleep {
            w.frame_requested = true;
            return;
        }
        if w.uncommitted >= 2 {
            self.request_frame(window);
            return;
        }
        #[cfg(target_os = "macos")]
        if self.last_static.is_some()
            && w.drawn_at == Some((w.size, w.scale, crate::image::epoch()))
            && self.static_paint(&self.windows[window]) == self.last_static
            && !(self.images.get_mut().take_news() | crate::text::take_outdated())
        {
            let w = &mut self.windows[window];
            self.frame_now = w.pacing.drew(now);
            w.pacing.blank = true;
            w.frame_requested = false;
            w.platform.set_frame_wanted(false);
            w.frames += 1;
            self.frames += 1;
            crate::text::set_scale(w.scale as f32);
            crate::probe::frame_starts(window);
            crate::probe::skipped(window);
            let stats = self.gpu.get_mut().stats();
            let total = (crate::sys::media_time() - started) * 1000.0;
            let time = crate::perf::FrameTime {
                render: total, total, gpu: stats.gpu_ms, instances: stats.instances, ..Default::default()
            };
            self.finish_frame(window, time);
            return;
        }
        let w = &mut self.windows[window];
        let back_to_back = w.pacing.back_to_back(now, w.platform.refresh_period());
        #[cfg(target_os = "ios")]
        if !w.three_drawables && (w.uncommitted > 0 || back_to_back) {
            w.enable_third_drawable();
        }
        let now = w.pacing.drew(now);
        let root = w.root;
        w.frame_requested = false;
        #[cfg(target_os = "macos")]
        w.platform.set_frame_wanted(false);
        crate::probe::frame_starts(window);
        w.frames += 1;
        self.frames += 1;
        let prev_window = self.current_window.replace(window);
        crate::text::set_scale(w.scale as f32);
        if self.perf_force > 0 && self.perf_window == window {
            self.force_perf_frame(window, root);
        }
        let t0 = crate::sys::media_time();
        let (scrolling, moving) = self.update_frame(window, now);
        let morphing = self.windows[window].hot_morph.is_some() && self.tick_hot_morph(window, now);
        if moving || morphing {
            self.request_frame(window);
        }
        self.windows[window].pacing.moving = scrolling || moving || morphing;
        let tl = crate::sys::media_time();
        let layout = self.windows[window].needs_layout;
        if layout { self.layout_if_needed(window); }
        #[cfg(target_os = "macos")]
        let layout = self.fit_panel(window) || layout;
        let t1 = crate::sys::media_time();
        let mut scene = take_scene(&mut self.scene);
        let mut upper = take_scene(&mut self.scene_upper);
        self.images.get_mut().begin_frame();
        #[cfg(target_os = "macos")]
        let spliced = if !layout && !moving && !morphing && self.windows[window].splice.is_some() {
            self.paint_spliced(window, &mut scene, &mut upper)
        } else { None };
        #[cfg(target_os = "ios")]
        let spliced: Option<bool> = None;
        #[cfg(target_os = "macos")]
        let previous_lower = {
            self.windows[window].native_caret_spec = None;
            std::mem::replace(&mut self.painting_lower, std::ptr::from_ref(&scene))
        };
        if spliced.is_none() { self.paint_window(window, &mut scene, &mut upper); }
        #[cfg(target_os = "macos")]
        {
            self.painting_lower = previous_lower;
            self.sync_native_caret(window);
            self.last_static = self.static_paint(&self.windows[window]);
        }
        let input = &self.windows[window].input;
        if input.focus != input.told_focus {
            self.announce_focus(window);
        }
        let t2 = crate::sys::media_time();
        #[cfg(target_os = "macos")]
        self.finish_resize();
        let w = &mut self.windows[window];
        let present_now = std::mem::take(&mut w.present_now);
        let at = (w.size, w.scale, crate::image::epoch());
        let redraw = present_now || (cfg!(target_os = "macos") && w.native_wrote) || w.drawn_at != Some(at);
        let upper_spins = upper.effects.iter().any(|e| e.motion != crate::style::Motion::NONE);
        let upper_spins_changed = std::mem::replace(&mut w.upper_spins, upper_spins) != upper_spins;
        let stepped = w.breaths.map(|at| t2 >= at);
        let lower_differs = redraw || w.spins[0] || stepped[0] || spliced == Some(true) || scene != w.drawn || upper_spins_changed;
        let no_upper = upper.clips.len() == 1 && w.drawn_upper.clips.len() == 1;
        debug_assert!(!no_upper || upper == w.drawn_upper);
        let upper_differs = redraw || w.spins[1] || stepped[1] || (!no_upper && upper != w.drawn_upper);
        let use_tiles = w.use_tiles();
        #[cfg(target_os = "macos")]
        let live_tile = w.live_resize && use_tiles && upper.primitives.is_empty() && w.drawn_upper.primitives.is_empty();
        #[cfg(target_os = "macos")]
        let flush = present_now || w.native_wrote || (lower_differs && upper_differs && !live_tile);
        #[cfg(target_os = "ios")]
        let flush = present_now;
        #[cfg(target_os = "macos")]
        let full_rate = w.pacing.moving || (back_to_back && w.frames > 2);
        let again = flush && now - w.last_flush < 0.1;
        let needs_drawable = cfg!(target_os = "macos") && (!w.native.is_empty() || w.uncommitted > 0 || back_to_back);
        if !use_tiles && !w.three_drawables && (needs_drawable || (flush && w.pacing.stream) || again) {
            w.enable_third_drawable();
        }
        let (layer, scale, in_transaction) = (w.platform.layer, w.scale as f32, flush || w.live_resize);
        let gpu = self.gpu.get_mut();
        gpu.spin_time = crate::sys::media_time();
        #[cfg(target_os = "macos")]
        {
            gpu.hold_spins = upper_spins;
        }
        let same = !in_transaction && !lower_differs;
        if same {
            crate::probe::skipped(window);
        }
        let upper_same = !in_transaction && !upper_differs;
        w.pacing.blank = same && upper_same;
        let (mut upper_drawn, mut upper_complete) = (false, true);
        #[cfg(target_os = "macos")]
        let mut upper_transaction = false;
        #[cfg(not(target_os = "macos"))]
        let upper_transaction = true;
        if !upper_same {
            if upper.primitives.is_empty() {
                w.platform.hide_upper();
                gpu.free_pictures(Some((window, true)));
                (w.spins[1], w.breaths[1]) = (false, f64::INFINITY);
            } else {
                let rasterize: Rasterize = &mut |k| crate::text::rasterize_for_frame(k, scale);
                #[cfg(target_os = "macos")]
                {
                    upper_drawn = gpu.draw_layer(layer, Some((window, true)), &upper, scale, in_transaction, rasterize, Some(&mut |width| {
                        let (layer, changed) = w.platform.show_upper(width);
                        upper_transaction = changed;
                        (layer, changed)
                    }));
                }
                #[cfg(target_os = "ios")]
                {
                    upper_drawn = gpu.draw(w.platform.show_upper(), Some((window, true)), &upper, scale, in_transaction, rasterize);
                }
                upper_complete = gpu.last_complete();
                if upper_drawn { (w.spins[1], w.breaths[1]) = (gpu.turning, gpu.next_step); }
            }
        }
        let asking = (!use_tiles).then(crate::sys::media_time);
        #[cfg(target_os = "macos")]
        let drawn = !same && {
            let opaque = !w.platform.is_transparent();
            let rasterize: Rasterize = &mut |k| crate::text::rasterize_for_frame(k, scale);
            if live_tile && !flush {
                gpu.draw_window_inner(layer, Some((window, false)), opaque, full_rate, use_tiles, &scene, scale, in_transaction, rasterize, Some(window))
            } else {
                gpu.draw_window(layer, Some((window, false)), opaque, full_rate, use_tiles, &scene, scale, in_transaction, rasterize)
            }
        };
        #[cfg(target_os = "macos")]
        let flush = flush || upper_transaction || (live_tile && lower_differs && upper_differs && !gpu.resize_pending());
        #[cfg(target_os = "ios")]
        let drawn = !same && gpu.draw(layer, Some((window, false)), &scene, scale, in_transaction, &mut |k| crate::text::rasterize_for_frame(k, scale));
        #[cfg(target_os = "macos")]
        if let Some(s) = &mut w.splice { s.presented = drawn && gpu.last_complete(); }
        if drawn { (w.spins[0], w.breaths[0]) = (gpu.turning, gpu.next_step); }
        if !same {
            if drawn && gpu.last_complete() {
                std::mem::swap(&mut scene, &mut w.drawn);
                w.drawn_at = Some(at);
            } else {
                w.drawn_at = None;
            }
        }
        if !upper_same {
            if upper.primitives.is_empty() || (upper_drawn && upper_complete) {
                std::mem::swap(&mut upper, &mut w.drawn_upper);
            } else {
                w.drawn_at = None;
            }
        }
        if drawn && let Some(asking) = asking {
            let (drawable, wait) = (gpu.stats().drawable_id, gpu.stats().drawable_wait_ms);
            let period = w.platform.refresh_period();
            let ended = crate::sys::media_time();
            let refreshes = (w.platform.refresh_began(started, period), w.platform.refresh_began(asking, period), w.platform.refresh_began(ended + period / 16.0, period));
            if in_transaction {
                w.queue.in_transaction(drawable);
            } else if cfg!(target_os = "macos")
                && let (Some(began), Some(asked_in), Some(landed)) = refreshes
            {
                if w.queue.plain(drawable, wait, asking - asked_in >= crate::queue::RELEASED, ended) {
                    w.queue.hold(landed + 2.0 * period);
                } else if landed > began + period / 2.0 {
                    w.queue.hold(landed + period);
                }
            }
        }
        #[cfg(target_os = "macos")]
        let pending_resize = gpu.resize_pending();
        #[cfg(not(target_os = "macos"))]
        let pending_resize = false;
        if (in_transaction && drawn && !pending_resize) || (upper_transaction && upper_drawn && same) {
            w.uncommitted += 1;
            w.platform.notify_next_turn();
        }
        if flush {
            w.last_flush = now;
            platform::flush();
        }
        self.images.get_mut().end_frame(&mut |id| gpu.free_image(id));
        crate::text::end_frame();
        let unloaded = crate::text::file_faces().1;
        if unloaded != std::mem::replace(&mut self.faces_unloaded, unloaded) {
            crate::layout::measures_changed();
        }
        crate::text::freed_fonts(&mut |ids| gpu.forget_glyphs(ids));
        let t3 = crate::sys::media_time();
        self.scene = scene;
        self.scene_upper = upper;
        self.wake_waiting(Some(window));
        #[cfg(all(feature = "preheat", target_os = "macos"))]
        self.refresh_preloads(window);
        let input = &self.windows[window].input;
        if input.pointer.is_some() || input.dragging.is_some() || !input.hovered.is_empty() || input.cursor != crate::style::Cursor::Arrow {
            self.update_hover(window);
        }
        if !self.windows[window].input.drag_over.is_empty() {
            self.request_frame(window);
        }
        if self.windows[window].spins != [false; 2] {
            self.request_frame(window);
        }
        self.arm_breath(window);
        let ms = |a: f64, b: f64| (b - a) * 1000.0;
        let stats = self.gpu.get_mut().stats();
        let time = crate::perf::FrameTime {
            render: ms(t0, tl),
            layout: ms(tl, t1),
            paint: ms(t1, t2),
            encode: ms(t2, t3),
            gpu: stats.gpu_ms,
            total: ms(t0, t3),
            instances: stats.instances,
        };
        self.wait_for_fade(window);
        self.finish_frame(window, time);
        self.current_window = prev_window;
    }

    fn finish_frame(&mut self, window: usize, time: crate::perf::FrameTime) {
        crate::probe::frame_time(&time);
        self.perf.record(time);
        let w = &mut self.windows[window];
        let dragging = cfg!(target_os = "ios") && w.scrollers.values().any(|s| s.state.dragging());
        if !w.frame_requested && !dragging {
            #[cfg(target_os = "ios")]
            w.platform.set_frames_paused(true);
            #[cfg(target_os = "macos")]
            {
                w.platform.set_frame_wanted(false);
                if w.three_drawables && !w.use_tiles() && w.native.is_empty() {
                    w.three_drawables = false;
                    w.platform.set_drawables(2);
                }
            }
        }
        #[cfg(target_os = "macos")]
        w.platform.frame_finished();
    }
}

impl Cx {
    /// Advances scroll physics, renders dirty views and applies their transitions. Returns whether
    /// scrolls and style animations respectively still need frames.
    fn update_frame(&mut self, window: usize, now: f64) -> (bool, bool) {
        self.frame_now = now;
        let has_scrolls = !self.windows[window].scrollers.is_empty();
        let scrolling = has_scrolls && self.tick_scrolls(window, now);
        if scrolling {
            self.request_frame(window);
        }
        let asked = self.windows[window].frame_requested;
        if has_scrolls {
            self.fire_scrolled(window);
        }
        self.render_window(window);
        let w = &mut self.windows[window];
        if !asked && w.frame_requested {
            w.frame_requested = if self.walk.active {
                self.walk.dirty.groups != 0 || self.slots[w.root as usize].dirty
            } else {
                w.views.iter().any(|&v| self.slots[v as usize].dirty)
            };
        }
        let (changed, moving) = self.animate(window, now);
        if changed {
            self.windows[window].needs_layout = true;
        }
        (scrolling, moving)
    }

    /// Writes every transitioning node's current style into the trees of the views `window` just
    /// walked. A view that re-rendered states new targets; the others keep animating toward their
    /// last ones. Returns (layout required, something in this window is still moving).
    #[inline(never)]
    pub(crate) fn animate(&mut self, window: usize, now: f64) -> (bool, bool) {
        let w = &mut self.windows[window];
        let idle = !self.anims.end_frame(now) && !w.moved;
        let fresh = std::mem::take(&mut w.layout.fresh_transitions);
        if idle && !fresh {
            return (false, false);
        }
        let (mut changed, mut moving) = (false, false);
        for &view in &w.views {
            let slot = &mut self.slots[view as usize];
            if !self.walk.active && slot.walked != self.walk_pass {
                continue;
            }
            if idle && !slot.fresh {
                continue;
            }
            let fresh = std::mem::take(&mut slot.fresh);
            let Some(tree) = slot.tree.as_deref_mut() else { continue };
            let scan = self.anims.take_seeded(view) || fresh;
            if scan {
                self.anims.track(view, tree, &mut slot.transition_nodes);
                slot.local_ticks = tree.nodes.iter().all(|n| matches!(n.kind(tree), node::Kind::Box | node::Kind::Text(_)));
            }
            let mut local = !scan && slot.local_ticks && tree.has_transitions && view == w.root
                && slot.windows.len() == 1 && slot.frames.is_empty() && tree.laid != 0 && !w.needs_layout
                && tree.layout_epoch == crate::layout::measure_epoch() && !self.anims.has_morphs_for(view);
            let mut edited = false;
            for &(i, id) in &slot.transition_nodes {
                let (i, id) = (i as usize, (view, id));
                let n = &tree.nodes[i];
                let next = if fresh {
                    let s = self.anims.observe(id, &n.style, now);
                    moving |= self.anims.animating(id);
                    s
                } else if let Some(s) = self.anims.current(id, now) {
                    moving = true;
                    s
                } else if let Some(t) = self.anims.target(id) {
                    *t
                } else {
                    continue;
                };
                if n.style != next {
                    edited = true;
                    local = local && crate::anim::patch_tick(tree, i, &next, w.scale as f32);
                    tree.set_style(i, next);
                }
            }
            if edited && !local {
                tree.laid = 0;
                changed = true;
            }
        }
        w.moved = moving;
        (changed, moving)
    }

    /// A status item's panel is as big as its root laid out: gives it that size and lays out in it, so the frame being drawn is the first at the new size.
    /// Returns whether it changed.
    #[cfg(target_os = "macos")]
    fn fit_panel(&mut self, window: usize) -> bool {
        if self.windows[window].panel_room.is_none() {
            return false;
        }
        let mut changed = false;
        for _ in 0..2 {
            let w = &mut self.windows[window];
            let Some(root) = self.slots[w.root as usize].tree.as_deref().and_then(|t| t.rects.get(t.root as usize)) else { return changed };
            let size = CGSize { width: (root.w as f64 * w.scale).round() / w.scale, height: (root.h as f64 * w.scale).round() / w.scale };
            if size == w.size || size.width <= 0.0 || size.height <= 0.0 {
                return changed;
            }
            changed = true;
            w.size = size;
            w.queue.resized();
            w.drawn_at = None;
            w.needs_layout = true;
            w.present_now = true;
            for i in 0..w.views.len() {
                let v = self.windows[window].views[i];
                if self.slots[v as usize].reads_size {
                    self.mark_dirty(v);
                }
            }
            crate::status_item::content_sized(WindowId(window as u32), size);
            self.layout_if_needed(window);
        }
        changed
    }

    /// Puts a status item's panel to sleep once it is off screen, or wakes it to draw what it was asked to meanwhile. Sleeping frees the window's drawables, and waking restores them and asks for a frame.
    #[cfg(target_os = "macos")]
    pub(crate) fn set_asleep(&mut self, window: usize, asleep: bool) {
        let Some(w) = self.windows.get_mut(window) else { return };
        if w.asleep != asleep {
            if asleep {
                let gpu = self.gpu.get_mut();
                gpu.drop_window(w.platform.layer);
                for upper in [false, true] {
                    gpu.free_pictures(Some((window, upper)));
                }
                w.platform.free_drawables();
            } else {
                w.platform.restore_drawables();
                w.drawn_at = None;
                w.frame_requested = true;
            }
        }
        w.asleep = asleep;
        w.platform.set_frames_paused(asleep || !w.frame_requested);
    }

    /// Lays out `window` if a view it shows re-rendered or it resized since its last layout.
    pub(crate) fn layout_if_needed(&mut self, window: usize) {
        let w = &mut self.windows[window];
        if !w.needs_layout {
            return;
        }
        w.needs_layout = false;
        let size = crate::geom::Size { w: w.size.width as f32, h: w.size.height as f32 };
        let (root, scale) = (w.root, w.scale as f32);
        let slots = &mut self.slots;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(room) = w.panel_room
            && let Some(tree) = slots[root as usize].tree.as_deref_mut()
        {
            tree.limit_root(room);
        }
        let mut first_tracked: Option<usize> = None;
        #[cfg(target_os = "macos")]
        if self.frames == 1 {
            crate::image::ImageCache::prime_symbol_metrics(w.views.iter().filter_map(|&v| slots[v as usize].tree.as_deref()));
        }
        crate::text::prepare_nodes(&mut |add| {
            if self.walk.active && !self.walk.tracked {
                while self.walk.prepare.groups != 0 {
                    let i = self.walk.prepare.take_from(0);
                    let slot = &mut slots[w.views[i as usize] as usize];
                    slot.unshaped = false;
                    if let Some(t) = &slot.tree { leaf_texts(t, add); }
                }
                return;
            }
            for (i, &v) in w.views.iter().enumerate() {
                let slot = &mut slots[v as usize];
                if first_tracked.is_none() && !slot.frames.is_empty() {
                    first_tracked = Some(i);
                }
                if !slot.unshaped {
                    continue;
                }
                slot.unshaped = false;
                if let Some(t) = &slot.tree {
                    leaf_texts(t, add);
                }
            }
        });
        let images = self.images.get_mut();
        crate::layout::layout_window_for(Some(window), slots, root, size, &mut w.layout, &mut |t, i, w| {
            measure_leaf(t, i, w, scale, images)
        });
        let Some(first_tracked) = first_tracked else { return };
        for i in first_tracked..self.windows[window].views.len() {
            let v = self.windows[window].views[i];
            let slot = &mut self.slots[v as usize];
            if slot.frames.is_empty() {
                continue;
            }
            let Some(tree) = slot.tree.as_deref() else { continue };
            if find_frames(tree, &mut slot.frames) {
                self.mark_dirty(v);
            }
        }
    }

    /// Descend only the paths to dirty views. Each recursive call returns the
    /// next mark beyond its subtree. The stack keeps the ordinary walk's exact
    /// continuation in case a render replaces an edge or starts a nested draw.
    fn render_marked(&mut self, window: usize, parent: u32, pass: u64, mut at: u16) -> u16 {
        while at < self.slots[parent as usize].end {
            let p = &self.slots[parent as usize];
            let tree = p.tree.as_ref().unwrap();
            let previous = (p.generation, tree.serial);
            let edges = &tree.embedded;
            let ordinal = if edges.len() == (p.end - p.order - 1) as usize {
                (at - p.order - 1) as usize
            } else {
                edges.partition_point(|&(_, v, ..)| self.slots[v as usize].order <= at) - 1
            };
            let (pos, id, ..) = edges[ordinal];
            let child = &self.slots[id as usize];
            let end = child.end;
            if at == child.order {
                let descend = self.render_one(window, id);
                let slot = &self.slots[id as usize];
                if self.walk.active && self.walk_pass == pass && slot.value.is_some() && ViewWalk::same_children(&self.slots, slot) {
                    if slot.unshaped { self.walk.prepare.mark(at); }
                    self.walk.tracked |= !slot.frames.is_empty();
                    at = self.walk.dirty.take_from(at + 1);
                } else {
                    self.walk.active = false;
                    if self.walk_pass == pass {
                        for &v in &self.windows[window].views {
                            let slot = &mut self.slots[v as usize];
                            if slot.order < at { slot.walked = pass; }
                        }
                    }
                    if descend { self.render_children(window, id, None, 0, 0); }
                }
            }
            if self.walk.active && at < end {
                at = self.render_marked(window, id, pass, at);
            }
            if !self.walk.active {
                self.render_children(window, parent, Some(previous), pos as usize + 1, ordinal + 1);
                return u16::MAX;
            }
        }
        at
    }

    /// Walks the views `window` shows now, rendering the dirty ones, and notes which those are:
    /// a view it stopped showing no longer asks it for frames.
    pub(crate) fn render_window(&mut self, window: usize) {
        self.walk_pass += 1;
        let pass = self.walk_pass;
        self.walk_count = Some(0);
        let w = &self.windows[window];
        let root = w.root;
        if self.walk.active && self.rendering.is_none() && w.item_trees.is_empty()
            && !self.slots[root as usize].dirty && self.slots[root as usize].tree.is_some()
        {
            self.walk_count = None;
            if self.walk.dirty.groups == 0 { return; }
            let at = self.walk.dirty.take_from(0);
            self.render_marked(window, root, pass, at);
            if self.walk.active { return; }
        } else {
            self.walk.active = false;
            if !self.slots[root as usize].stamp_clean_leaf(window, pass, &mut self.walk_count) {
                self.render_view(window, root);
            }
        }
        if !self.windows[window].item_trees.is_empty() {
            self.render_item_views(window);
        }
        let views = &self.windows[window].views;
        let count = self.walk_count.take();
        if pass == self.walk_pass && count == Some(views.len()) {
            if (3..=4096).contains(&views.len()) && !cfg!(target_arch = "wasm32") && self.windows.slots() == 1
                && self.rendering.is_none() && self.windows[window].item_trees.is_empty() && !self.slots[root as usize].dirty
            {
                self.walk.dirty.reset(views.len());
                self.walk.prepare.reset(views.len());
                self.walk.tracked = false;
                self.walk.active = self.walk.index(&mut self.slots, views, root, 0) == Some(views.len() as u16);
            }
            return;
        }
        for &v in views {
            let s = &mut self.slots[v as usize];
            if s.walked != self.walk_pass {
                s.windows.retain(|&x| x != window as u32);
            }
        }
    }

    /// Views embedded in a list's built items are shown too.
    fn render_item_views(&mut self, window: usize) {
        let w = &self.windows[window];
        let mut embedded = std::mem::take(&mut self.embedded_scratch);
        for set in w.item_trees.values() {
            if !set.may_embed { continue; }
            for (_, tree) in set.items.iter().filter(|(_, t)| t.embeds) {
                embedded.extend(tree.embedded.iter().map(|&(_, entity, generation, render)| (entity, generation, render)));
            }
        }
        for (entity, generation, render) in embedded.drain(..) {
            self.render_embedded(window, entity, generation, render);
        }
        if embedded.capacity() >= self.embedded_scratch.capacity() {
            self.embedded_scratch = embedded;
        }
    }

    /// Renders `id` if it's dirty, then the views it embeds.
    fn render_view(&mut self, window: usize, id: u32) {
        if self.render_one(window, id) {
            self.render_children(window, id, None, 0, 0);
        }
    }

    /// Visit a single view, returning whether the walk must descend into it.
    fn render_one(&mut self, window: usize, id: u32) -> bool {
        let slot = &mut self.slots[id as usize];
        let attached = slot.windows.contains(&(window as u32));
        if attached
            && slot.walked != self.walk_pass
            && let Some(count) = &mut self.walk_count
        {
            *count += 1;
        }
        slot.walked = self.walk_pass;
        if !attached {
            self.walk_count = None;
            slot.windows.push(window as u32);
            let views = &mut self.windows[window].views;
            if !views.contains(&id) {
                views.push(id);
            }
        }
        if slot.windows.len() > 1 {
            self.windows[window].needs_layout = true;
        }
        if slot.dirty && slot.value.is_some() {
            let generation = slot.generation;
            let render = slot.render.expect("render_view on an entity that isn't a view");
            let mut value = slot.value.take().expect("checked just above");
            let mut tree = slot.tree.take().unwrap_or_default();
            slot.dirty = false;
            let read_before = (slot.reads_size, slot.reads_focus, slot.reads_mods, slot.reads_appearance, slot.reads_insets, slot.reads_text_scale);
            slot.reads_size = false;
            slot.reads_focus = false;
            slot.reads_mods = false;
            slot.reads_appearance = false;
            slot.reads_insets = false;
            slot.reads_text_scale = false;
            for f in &mut slot.frames {
                f.read = false;
            }
            let prev = self.rendering.replace(id);
            let prev_running = self.running.replace((id, generation));
            let host = self.windows[window].native.clone();
            let root = platform::native::building(host, (id, generation), || build_into(&mut tree, || render(value.as_mut(), self)));
            let kept = root.is_keep();
            if !kept {
                tree.root = root.idx;
            }
            self.rendering = prev;
            self.running = prev_running;
            for e in self.reads.borrow_mut().drain(..) {
                let readers = &mut self.slots[e as usize].readers;
                if !readers.contains(&id) {
                    readers.push(id);
                }
            }
            let slot = &mut self.slots[id as usize];
            if slot.generation != generation {
                return false;
            }
            slot.value = Some(value);
            slot.leaf = tree.embedded.is_empty();
            slot.tree = Some(tree);
            if kept {
                slot.reads_size |= read_before.0;
                slot.reads_focus |= read_before.1;
                slot.reads_mods |= read_before.2;
                slot.reads_appearance |= read_before.3;
                slot.reads_insets |= read_before.4;
                slot.reads_text_scale |= read_before.5;
                for f in &mut slot.frames {
                    f.read = true;
                }
            } else {
                slot.frames.retain(|f| f.read);
                let tree = slot.tree.as_deref().expect("just installed");
                slot.fresh = tree.has_transitions || self.anims.has_targets();
                if !slot.fresh {
                    slot.transition_nodes.clear();
                }
                if !tree.layout_reused || slot.fresh || slot.windows.len() > 1 || !slot.frames.is_empty() {
                    slot.unshaped = true;
                    for &w in &slot.windows {
                        if let Some(w) = self.windows.get_mut(w as usize) {
                            w.layout.fresh_transitions |= slot.fresh;
                            w.needs_layout = true;
                        }
                    }
                }
            }
        }
        !self.slots[id as usize].leaf
    }

    fn render_children(&mut self, window: usize, id: u32, mut previous: Option<(u32, u32)>, mut next_node: usize, mut ordinal: usize) {
        loop {
            let (left, tail) = self.slots.split_at_mut(id as usize);
            let Some((parent, right)) = tail.split_first_mut() else { return };
            let Some(tree) = parent.tree.as_deref() else { return };
            let current = (parent.generation, tree.serial);
            if previous.is_some_and(|old| old != current) {
                ordinal = tree.embedded.partition_point(|&(pos, ..)| (pos as usize) < next_node);
            }
            let mut edges = tree.embedded[ordinal..].iter();
            let &(pos, entity, generation, render) = loop {
                let Some(edge) = edges.next() else { return };
                let &(_, child, generation, _) = edge;
                let slot = match child.cmp(&id) {
                    std::cmp::Ordering::Less => &mut left[child as usize],
                    std::cmp::Ordering::Greater => &mut right[(child - id - 1) as usize],
                    std::cmp::Ordering::Equal => break edge,
                };
                if slot.generation == generation && slot.stamp_clean_leaf(window, self.walk_pass, &mut self.walk_count) {
                    ordinal += 1;
                } else {
                    break edge;
                }
            };
            self.render_embedded(window, entity, generation, render);
            previous = Some(current);
            next_node = pos as usize + 1;
            ordinal += 1;
        }
    }

    /// Renders an embedded view, binding its render function the first time it's seen. One that's
    /// been released draws nothing.
    pub(crate) fn render_embedded(&mut self, window: usize, child: u32, generation: u32, render: RenderFn) {
        self.walk.active = false;
        let slot = &mut self.slots[child as usize];
        if slot.generation != generation {
            crate::paint::warn_once(
                (child as u64) << 32 | generation as u64,
                "a render embeds a view that was released, so it draws nothing\n  = help: stop calling `view(&entity)` once you call `cx.release(entity)`, or check `entity.is_alive(cx)`",
            );
            return;
        }
        if slot.stamp_clean_leaf(window, self.walk_pass, &mut self.walk_count) {
            return;
        }
        if slot.render.is_none() {
            slot.render = Some(render);
            slot.dirty = true;
        }
        self.render_view(window, child);
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Cx {
    /// `coffee tree [--depth N]`: the node tree of one window, or every window's, as indented text.
    pub(crate) fn inspect_tree(&mut self, only: Option<usize>, args: &[&str]) -> String {
        let depth = args
            .windows(2)
            .find(|w| w[0] == "--depth")
            .and_then(|w| w[1].parse::<usize>().ok())
            .unwrap_or(usize::MAX);
        let mut out = String::new();
        for window in only.map_or_else(|| self.windows.open().collect(), |w| vec![w]) {
            let w = &self.windows[window];
            if w.views.iter().any(|&v| self.slots[v as usize].windows.len() > 1) {
                self.windows[window].needs_layout = true;
                self.layout_if_needed(window);
            }
            let w = &self.windows[window];
            let _ = write!(out, "window \"{}\" #{window} {}×{} @{}x", w.title, w.size.width, w.size.height, w.scale);
            if let Some(f) = self.perf.last() {
                let _ = write!(out,
                    "   frame {:.1}ms (render {:.1}, layout {:.1}, paint {:.1}, gpu {:.1})",
                    f.total + f.gpu,
                    f.render,
                    f.layout,
                    f.paint + f.encode,
                    f.gpu
                );
            }
            out.push('\n');
            self.dump_view(window, w.root, "", depth, &mut out);
        }
        out
    }

    /// Paints `window` without drawing it: its frame nodes (where everything is) and scene.
    #[cfg(target_os = "macos")]
    pub(crate) fn paint_only(&mut self, window: usize) {
        let mut scene = take_scene(&mut self.scene);
        let mut upper = take_scene(&mut self.scene_upper);
        self.paint_window(window, &mut scene, &mut upper);
        self.scene = scene;
        self.scene_upper = upper;
    }

    pub(crate) fn refresh_hz(&self, window: usize) -> f64 {
        self.windows.get(window).map_or(60.0, |w| w.platform.refresh_hz())
    }

    /// Assistive tech is about to read `window`'s nodes: this one paint skips no subtree, so the whole
    /// tree is there, and if the window's last paint skipped some it paints again. The flag lasts
    /// this paint only, so later frames cull as usual.
    pub(crate) fn paint_for_a11y(&mut self, window: usize) {
        if self.windows.get(window).is_some_and(|w| w.culled) {
            let mut scene = take_scene(&mut self.scene);
            let mut upper = take_scene(&mut self.scene_upper);
            self.a11y_paint = true;
            self.paint_window(window, &mut scene, &mut upper);
            self.a11y_paint = false;
            self.scene = scene;
            self.scene_upper = upper;
        }
    }

    /// `window` as the GPU draws it now, at backing scale: width and height in pixels, and BGRA8
    /// premultiplied rows top to bottom. Its hosted AppKit views aren't in it; what `.above_native()`
    /// draws is, over everything else, as it lies over the hosted views on screen.
    pub(crate) fn shot_pixels(&mut self, window: usize) -> Option<(u32, u32, Vec<u8>)> {
        let ShotLayers { width, height, mut pixels, upper } = self.shot_layers(window)?;
        if let Some(upper) = upper {
            over(&mut pixels, &upper);
        }
        Some((width, height, pixels))
    }

    /// `shot_pixels` before the upper layer is laid over: the Metal view's pixels, and the layer
    /// over the hosted views' if something draws in it.
    pub(crate) fn shot_layers(&mut self, window: usize) -> Option<ShotLayers> {
        self.shot_with(window, Gpu::render_pixels)
    }

    /// The Metal view's pixels of a `wide_gamut()` window as its float16 layer holds them, `None` for any other.
    pub(crate) fn shot_wide(&mut self, window: usize) -> Option<(u32, u32, Vec<[f32; 4]>)> {
        let layer = crate::sys::metal::Layer::retain(self.windows.get(window)?.platform.layer);
        if layer.pixel_format() != crate::sys::metal::RGBA16_FLOAT {
            return None;
        }
        let ShotLayers { width, height, pixels, .. } = self.shot_with(window, Gpu::render_pixels_wide)?;
        Some((width, height, pixels))
    }

    fn shot_with<T>(&mut self, window: usize, render: impl Fn(&mut Gpu, &crate::scene::Scene, u32, u32, f32, Rasterize) -> Vec<T>) -> Option<ShotLayers<T>> {
        self.windows.get(window)?;
        self.render_window(window);
        self.layout_if_needed(window);
        let mut scene = take_scene(&mut self.scene);
        let mut upper = take_scene(&mut self.scene_upper);
        self.shooting = true;
        self.paint_window(window, &mut scene, &mut upper);
        self.shooting = false;
        let w = &self.windows[window];
        let scale = w.scale as f32;
        let (pw, ph) = ((w.size.width * w.scale).round() as u32, (w.size.height * w.scale).round() as u32);
        let gpu = self.gpu.get_mut();
        let pixels = render(gpu, &scene, pw, ph, scale, &mut |k| crate::text::rasterize(k, scale).into());
        let above = (!upper.primitives.is_empty()).then(|| render(gpu, &upper, pw, ph, scale, &mut |k| crate::text::rasterize(k, scale).into()));
        gpu.free_pictures(None);
        self.scene = scene;
        self.scene_upper = upper;
        Some(ShotLayers { width: pw, height: ph, pixels, upper: above })
    }

    pub(crate) fn inspect_shot(&mut self, window: usize, path: &str) -> String {
        let Some(w) = self.windows.get(window) else { return "error: no window\n".into() };
        let (drawn_w, drawn_h) = ((w.size.width * w.scale).round(), (w.size.height * w.scale).round());
        if drawn_w < 1.0 || drawn_h < 1.0 {
            return format!("error: the window is {}×{}, so there is nothing to draw\n", w.size.width, w.size.height);
        }
        let Some(ShotLayers { width: pw, height: ph, pixels, upper }) = self.shot_layers(window) else {
            return "error: no window\n".into();
        };
        let scale = self.windows[window].scale as f32;
        let png = crate::sys::objc::autoreleasepool(|| {
            let Some(bitmap) = crate::sys::cg::Bitmap::bgra_from(pixels, pw as usize, ph as usize) else { return Vec::new() };
            let shots = self.windows[window].native.snapshots();
            let s = scale as f64;
            let at = |f: crate::sys::CGRect| crate::sys::CGRect::new(f.origin.x * s, f.origin.y * s, f.size.width * s, f.size.height * s);
            for shot in shots.iter().rev().filter(|s| s.below) {
                bitmap.composite(shot.image as _, at(shot.frame), shot.alpha, true);
            }
            for shot in shots.iter().filter(|s| !s.below) {
                bitmap.composite(shot.image as _, at(shot.frame), shot.alpha, false);
            }
            let mut pixels = bitmap.into_pixels();
            if let Some(upper) = &upper {
                over(&mut pixels, upper);
            }
            crate::sys::png::encode_png(pw as usize, ph as usize, &pixels)
        });
        match std::fs::write(path, &png) {
            Ok(()) => format!("wrote {path} ({pw}×{ph} px)\n"),
            Err(e) => format!("error: can't write {path}: {e}\n"),
        }
    }

    /// `coffee hit X Y`: the painted nodes under a point, innermost first, with their handlers.
    pub(crate) fn inspect_hit(&self, window: usize, p: crate::geom::Point) -> String {
        let Some(w) = self.windows.get(window) else { return "error: no window\n".into() };
        let path: Vec<u32> = w.input.hit(p).collect();
        if path.is_empty() {
            return format!("nothing at ({}, {})\n", p.x, p.y);
        }
        let mut out = String::new();
        for i in path {
            let n = &w.input.nodes[i as usize];
            let Some(tree) = self.tree_of(window, n) else { continue };
            out.push_str(&node::describe(tree, n.idx()));
            write_frame(&mut out, &n.rect);
            out.push('\n');
        }
        out
    }

    fn dump_view(&self, window: usize, view: u32, indent: &str, depth: usize, out: &mut String) {
        let Some(tree) = self.slots[view as usize].tree.as_deref() else { return };
        if tree.root == node::NONE || tree.root as usize >= tree.nodes.len() {
            return;
        }
        self.dump_node(window, tree, tree.root, indent, true, depth, out);
    }

    #[allow(clippy::too_many_arguments)]
    fn dump_node(&self, window: usize, tree: &Tree, idx: u32, indent: &str, last: bool, depth: usize, out: &mut String) {
        let n = &tree.nodes[idx as usize];
        out.push_str(indent);
        out.push_str(if last { "└ " } else { "├ " });
        match n.kind(tree) {
            node::Kind::View { entity, .. } => {
                out.push_str("view ");
                out.push_str(&node::short_type(self.slots[entity as usize].type_name));
            }
            _ => out.push_str(&node::describe(tree, idx)),
        }
        if let Some(r) = tree.rects.get(idx as usize) {
            write_frame(out, r);
        }
        if n.extra(tree).key != 0 {
            let w = &self.windows[window];
            if let Some(set) = w.item_trees.get(&n.extra(tree).key) {
                let _ = write!(out, ", {} built", set.items.len());
            }
            if let (Some(sc), Some(r)) = (w.scrollers.get(&n.extra(tree).key), tree.rects.get(idx as usize)) {
                let o = sc.state.offset();
                let content = tree.scroll_size.get(idx as usize).copied().unwrap_or_default();
                let view = crate::scrolling::viewport(*r, n.style.border);
                let (pos, max) = if sc.axes.1 { (o.y, content.h - view.h) } else { (o.x, content.w - view.w) };
                let _ = write!(out, ", scroll {:.0}/{:.0}", pos, max.max(0.0));
            }
        }
        out.push('\n');
        if depth == 0 {
            return;
        }
        let child_indent = format!("{indent}{}", if last { "  " } else { "│ " });
        if let node::Kind::View { entity, generation, .. } = n.kind(tree) {
            if self.slots[entity as usize].generation == generation {
                self.dump_view(window, entity, &child_indent, depth - 1, out);
            }
            return;
        }
        let mut children = tree.children(idx).peekable();
        if children.peek().is_none()
            && n.extra(tree).key != 0
            && let Some(set) = self.windows[window].item_trees.get(&n.extra(tree).key)
        {
            for (i, (index, item)) in set.items.iter().enumerate() {
                let last = i + 1 == set.items.len();
                let indent = format!("{child_indent}{}", if last { "  " } else { "│ " });
                let _ = writeln!(out, "{child_indent}{} item {index} of {} built", if last { "└" } else { "├" }, set.items.len());
                self.dump_node(window, item, item.root, &indent, true, depth - 1, out);
            }
        }
        while let Some(c) = children.next() {
            self.dump_node(window, tree, c, &child_indent, children.peek().is_none(), depth - 1, out);
        }
    }
}

impl<T> Entity<T> {
    /// True until the entity is released, by `cx.release` or with the window that showed it.
    pub fn is_alive(&self, cx: &Cx) -> bool {
        cx.slots.get(self.id as usize).is_some_and(|s| s.generation == self.generation)
    }
}

impl<T: 'static> Entity<T> {
    /// Borrows the value. A view that reads an entity while rendering re-renders when it changes.
    pub fn read<'a>(&self, cx: &'a Cx) -> &'a T {
        let slot = cx.slot(self.id, self.generation);
        if cx.rendering.is_some() {
            cx.reads.borrow_mut().push(self.id);
        }
        let value = slot.value.as_ref().unwrap_or_else(|| {
            panic!(
                "can't read `{}` while it's being rendered or updated; inside its own render or handler, use `self`/`this`",
                node::short_type(slot.type_name)
            )
        });
        value.downcast_ref::<T>().expect("entity type mismatch")
    }

    /// Changes the value. Views that read it re-render, but not a view doing this from its own
    /// render, handing a child new state.
    #[track_caller]
    pub fn update<R>(&self, cx: &mut Cx, f: impl FnOnce(&mut T, &mut Cx) -> R) -> R {
        let (r, alive) = self.lend(cx, f);
        if alive {
            cx.mark_readers_dirty(self.id);
        }
        r
    }

    /// `update` for when `f` may change nothing: it returns whether it did, and only then do the
    /// views that read the value (and the value itself, if it's a view) re-render. Returns that.
    #[track_caller]
    pub fn update_if(&self, cx: &mut Cx, f: impl FnOnce(&mut T, &mut Cx) -> bool) -> bool {
        let (changed, alive) = self.lend(cx, f);
        if changed && alive {
            cx.mark_readers_dirty(self.id);
        }
        changed
    }

    /// Runs `f` on the value moved out of its slot, then puts it back unless `f` released it.
    /// Returns what `f` did and whether the entity is still alive.
    fn lend<R>(&self, cx: &mut Cx, f: impl FnOnce(&mut T, &mut Cx) -> R) -> (R, bool) {
        let type_name = cx.slot(self.id, self.generation).type_name;
        let mut value = cx.slots[self.id as usize].value.take().unwrap_or_else(|| {
            let type_name = node::short_type(type_name);
            panic!("can't update `{type_name}` while it's being rendered or updated; use `self`/`this` there")
        });
        let prev = cx.running.replace((self.id, self.generation));
        let prev_window = cx.enter_view(self.id);
        let r = f(value.downcast_mut::<T>().expect("entity type mismatch"), cx);
        cx.running = prev;
        cx.current_window = prev_window;
        let alive = cx.slots[self.id as usize].generation == self.generation;
        if alive {
            cx.slots[self.id as usize].value = Some(value);
        }
        (r, alive)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn in_one_tab_group(windows: &Windows, a: usize, b: usize) -> bool {
    windows.get(a).zip(windows.get(b)).is_some_and(|(a, b)| a.platform.in_tab_group_with(&b.platform))
}

/// A handler that runs `f` on `entity` while it's alive, remembered under its slot.
fn bound<T: 'static>(entity: &Entity<T>, f: impl Fn(&mut T, &mut Cx) + 'static) -> ActivateFn {
    let entity = *entity;
    (
        entity.id,
        std::rc::Rc::new(move |cx: &mut Cx| {
            if entity.is_alive(cx) {
                entity.update(cx, |t, cx| f(t, cx));
            }
        }),
    )
}

/// The look of a translucent window's backdrop, as AppKit names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Material {
    Sidebar = 7,
    HeaderView = 10,
    Sheet = 11,
    WindowBackground = 12,
    Hud = 13,
    Popover = 6,
    Menu = 5,
    UnderWindow = 21,
}

/// A window's options, built with chained methods.
pub struct Window {
    opts: WindowOptions,
}

impl Window {
    /// A new window titled `title`, 800×600 points.
    pub fn new(title: &str) -> Window {
        Window {
            opts: WindowOptions {
                title: title.to_string(),
                size: CGSize { width: 800.0, height: 600.0 },
                position: None,
                activate: true,
                force_activate: false,
                min_size: None,
                transparent_titlebar: false,
                vibrancy: None,
                traffic_lights: None,
                panel: false,
                floating: false,
                borderless: false,
                transparent: false,
                wide_gamut: false,
                tabbing: None,
                tab_bar: true,
                resizable: true,
                minimizable: true,
                closable: true,
                own_keys: false,
                own_chords: Vec::new(),
                hidden: false,
                ns_class: None,
                will_resize: None,
                show_after_launch: false,
            },
        }
    }

    /// Initial content size in points.
    pub fn size(mut self, w: impl node::Points, h: impl node::Points) -> Window {
        self.opts.size = CGSize { width: w.points() as f64, height: h.points() as f64 };
        self
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Window {
    /// Makes the window translucent: the desktop shows through, blurred, under anything you don't
    /// paint opaquely. Paint panels with alpha (e.g. `rgba(0x1e1e21b8)`) to frost them.
    pub fn vibrancy(mut self, material: Material) -> Window {
        self.opts.vibrancy = Some(material as i32);
        self
    }

    /// Positions the close button's top-left at (x, y) points from the window's top-left; they stay there when the title or the document mark changes.
    pub fn traffic_lights(mut self, x: impl node::Points, y: impl node::Points) -> Window {
        self.opts.traffic_lights = Some(crate::sys::CGPoint { x: x.points() as f64, y: y.points() as f64 });
        self
    }

    /// Opens with its top-left corner `x`, `y` points from the main screen's top-left, instead of
    /// centered.
    pub fn position(mut self, x: impl node::Points, y: impl node::Points) -> Window {
        self.opts.position = Some(crate::sys::CGPoint { x: x.points() as f64, y: y.points() as f64 });
        self
    }

    /// Whether it takes key as it opens and, at launch, brings the app to the front. Unsaid, it
    /// does, unless the user is busy in another app. `true` takes the front regardless, launched
    /// from a terminal too. `false` opens it in front of its app's windows with key where it was,
    /// for a panel beside a document, and leaves the app behind the frontmost one at launch, for
    /// taking screenshots.
    pub fn activate(mut self, activate: bool) -> Window {
        self.opts.activate = activate;
        self.opts.force_activate = activate;
        self
    }

    /// Smallest content size the user can resize to.
    pub fn min_size(mut self, w: impl node::Points, h: impl node::Points) -> Window {
        self.opts.min_size = Some(CGSize { width: w.points() as f64, height: h.points() as f64 });
        self
    }

    /// Content runs under the titlebar and the traffic lights float over it.
    pub fn transparent_titlebar(mut self) -> Window {
        self.opts.transparent_titlebar = true;
        self
    }

    /// An NSPanel rather than an NSWindow: it hides while the app is in the background.
    pub fn panel(mut self) -> Window {
        self.opts.panel = true;
        self
    }

    /// Stays above normal windows. With `.panel()`, that's a utility window like Finder's Inspector.
    pub fn floating(mut self) -> Window {
        self.opts.floating = true;
        self
    }

    /// A panel with no chrome: transparent, no shadow, and clicking it doesn't activate the app.
    /// It opens in front without taking key.
    pub fn borderless(mut self) -> Window {
        self.opts.borderless = true;
        self
    }

    /// A clear window and Metal layer with no material of its own: what's behind it shows through
    /// wherever you don't paint, such as a backdrop view you put behind `cx.ns_view(id)`.
    pub fn transparent(mut self) -> Window {
        self.opts.transparent = true;
        self
    }

    /// Draws this window in a wide-gamut layer: float16 pixels tagged extended sRGB, so `Pixels::p3` shows
    /// colours outside sRGB as they are on a Display-P3 screen (a P3 red is more saturated than sRGB's) instead
    /// of clipped to sRGB, while every colour Coffee draws from sRGB numbers is exactly what it was. It costs
    /// twice the memory per drawable (8 bytes a pixel, not 4: 17 MB more per drawable for 1280 × 820 points at 2x)
    /// and `coffee shot` of it is still sRGB. Off unsaid.
    pub fn wide_gamut(mut self) -> Window {
        self.opts.wide_gamut = true;
        self
    }

    /// Lets it join AppKit's window tabs, with the other windows of this identifier. Without it a
    /// window never merges into a tab, even under "Prefer tabs: Always".
    pub fn tabbing(mut self, id: &str) -> Window {
        self.opts.tabbing = Some(id.to_string());
        self
    }

    /// Whether AppKit's tab bar shows in the titlebar when the window is in a tab group (default true). With `false` it still joins
    /// groups and switches tabs, and its titlebar never gets the bar: the app's own list is the tab UI. Not with `ns_class`.
    pub fn tab_bar(mut self, shown: bool) -> Window {
        self.opts.tab_bar = shown;
        self
    }

    /// Whether the user can resize it (default true).
    pub fn resizable(mut self, on: bool) -> Window {
        self.opts.resizable = on;
        self
    }

    /// Keys without ⌘ go to this window's own views only, never to the menu bar's rows bound to them (Return, Escape, a letter): a dialog's default and cancel keys. ⌘ keys still reach the menu bar.
    pub fn own_keys(mut self) -> Window {
        self.opts.own_keys = true;
        self
    }

    /// This one key ("z", "shift-z", "cmd-p") goes to this window's own views only, never to the menu bar's row bound to it; the row stays enabled and shows its key. For a view that needs the key's release too, such as a tool held while a key is down, or a floating bar that binds ⌘ keys the menu bar also has.
    pub fn own_key(mut self, chord: &str) -> Window {
        self.opts.own_chords.push(chord.to_string());
        self
    }

    /// Whether the user can minimize it (default true).
    pub fn minimizable(mut self, on: bool) -> Window {
        self.opts.minimizable = on;
        self
    }

    /// Whether the user can close it with the close button or Cmd-W (default true). With `false`
    /// the close button is disabled and Cmd-W does nothing; `cx.close_window` still closes it.
    pub fn closable(mut self, on: bool) -> Window {
        self.opts.closable = on;
        self
    }

    /// Opens without coming on screen. It still draws its first frame; show it with
    /// `cx.activate_window(id)`, or through `cx.ns_window(id)` to begin a sheet.
    pub fn hidden(mut self) -> Window {
        self.opts.hidden = true;
        self
    }

    /// Opened during launch, it comes on screen once AppKit has finished launching, with its first
    /// frame already drawn, so AppKit plays its open animation; a window shown during launch (the
    /// default, which gets it on screen sooner) skips it. Opened later, it shows as usual.
    pub fn show_after_launch(mut self) -> Window {
        self.opts.show_after_launch = true;
        self
    }

    /// Asks `f` about every size a live resize proposes, with the window's frame size (titlebar
    /// included), and takes the size it returns: for a minimum the window pulls against rather
    /// than stops at, or sizes that snap. It runs inside AppKit's resize, without a `Cx`; capture
    /// what it needs. It can also move the window itself through `cx.ns_window`.
    pub fn will_resize(mut self, f: impl Fn(crate::geom::Size) -> crate::geom::Size + 'static) -> Window {
        self.opts.will_resize = Some(std::rc::Rc::new(f));
        self
    }

    /// Opens as this NSWindow subclass, for an app adding methods of its own. Setting a class over a
    /// window already open breaks AppKit's observers when it deallocates.
    pub fn ns_class(mut self, class: *const std::ffi::c_void) -> Window {
        self.opts.ns_class = Some(class as usize);
        self
    }
}

/// "166×112.6 at (406, 56)": a frame for the inspector, to a tenth of a point.
#[cfg(target_os = "macos")]
pub(crate) fn frame_text(r: &crate::geom::Rect) -> String {
    let p = |v: f32| (v * 10.0).round() / 10.0;
    format!("{}×{} at ({}, {})", p(r.w), p(r.h), p(r.x), p(r.y))
}

/// [`frame_text`] after two spaces, on the end of an inspector line.
#[cfg(not(target_arch = "wasm32"))]
fn write_frame(out: &mut String, r: &crate::geom::Rect) {
    let p = |v: f32| (v * 10.0).round() / 10.0;
    let _ = write!(out, "  {}×{} at ({}, {})", p(r.w), p(r.h), p(r.x), p(r.y));
}

/// A panic can't unwind through AppKit's frames: print it, then exit like a failed test instead
/// of aborting into a crash report. Each build of the app has its own hook, a hot update's too.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn exit_on_panic() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        report(info);
        std::process::exit(101);
    }));
}

/// Makes the app's `Cx` around `gpu` and lets callbacks reach it: at launch, and in a hot update's
/// new build. It lives as long as the process, unless a hot update frees it (`task::retire_cx`).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn start_cx(gpu: Gpu) -> &'static mut Cx {
    crate::text::set_waker(text_landed);
    let cx = Box::leak(Box::new(Cx::create(gpu)));
    crate::task::set_cx(cx);
    crate::menu::install_default();
    cx
}

/// Runs the app. `setup` runs once at launch; create entities and open windows there.
#[cfg(not(target_arch = "wasm32"))]
pub fn run(setup: impl FnOnce(&mut Cx) + 'static) -> ! {
    crate::probe::mark("run");
    exit_on_panic();
    let gpu = Gpu::start();
    crate::text::warm_up();
    platform::run(crate::image::prewarm_symbols, Box::new(move || {
        crate::probe::start();
        crate::probe::mark("will_finish_launching");
        let gpu = gpu.wait();
        crate::probe::mark("gpu_ready");
        let cx = start_cx(gpu);
        crate::inspect::start();
        crate::task::busy(|| {
            setup(cx);
            crate::task::drain_waiting(cx);
            crate::probe::mark("setup_done");
            cx.end_turn();
        });
        platform::flush();
        crate::probe::mark("flushed");
    }))
}

/// Declares your app's entry point: `coffee::app!(|cx| { ... });`. With
/// `coffee::app!(before: || { ... }, |cx| { ... })`, `before` runs first thing in `main`, while
/// AppKit hasn't started, so threads it starts load what the first frame shows meanwhile.
#[macro_export]
macro_rules! app {
    (before: $before:expr, $setup:expr $(,)?) => {
        fn __coffee_before() {
            let before: fn() = $before;
            before()
        }

        fn __coffee_setup(cx: &mut $crate::Cx) {
            let setup: fn(&mut $crate::Cx) = $setup;
            setup(cx)
        }

        /// Starts the app in this canvas's Wasm instance, returning to the browser's event loop.
        #[cfg(target_arch = "wasm32")]
        #[unsafe(no_mangle)]
        pub extern "C" fn coffee_start() {
            __coffee_before();
            $crate::run(__coffee_setup)
        }

        #[cfg(not(target_arch = "wasm32"))]
        #[allow(dead_code)]
        fn main() {
            __coffee_before();
            $crate::run(__coffee_setup)
        }

        /// Where `coffee dev`'s host enters the app after loading it as a dylib: a Mac's way of
        /// running an app, since iOS has no dynamic code.
        #[cfg(all(debug_assertions, target_os = "macos"))]
        #[unsafe(no_mangle)]
        pub fn coffee_dev_main() {
            __coffee_before();
            $crate::run(__coffee_setup)
        }

        /// A hot update loading this build into a running app calls this first, on a background
        /// queue: the GPU and the text system get ready while the old build keeps drawing.
        #[cfg(target_os = "macos")]
        #[unsafe(no_mangle)]
        pub extern "C" fn coffee_hot_prewarm() -> *mut ::std::ffi::c_void {
            $crate::hot::prewarm()
        }

        /// Then this, on the main thread: this build takes the app over from the running one, its
        /// windows, state and pixels included. A null `handoff` asks only which handoff it reads.
        ///
        /// # Safety
        /// `handoff` is null or a running build's live handoff; `prewarmed_gpu` is null or what this
        /// build's `coffee_hot_prewarm` returned, used once.
        #[cfg(target_os = "macos")]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn coffee_hot_adopt(handoff: *mut $crate::hot::HotHandoff, prewarmed_gpu: *mut ::std::ffi::c_void) -> i32 {
            // SAFETY: the caller is a hot update handing over its handoff and this build's GPU.
            unsafe { $crate::hot::adopt(handoff, prewarmed_gpu, __coffee_before, __coffee_setup) }
        }
    };
    ($setup:expr $(,)?) => {
        $crate::app!(before: || {}, $setup);
    };
}

/// Hands `add` the text and style every text leaf of `tree` is measured with in `measure_leaf`,
/// for `text::prepare_nodes`, text nodes with their `text_memo` entries.
pub(crate) fn leaf_texts(tree: &Tree, add: crate::text::AddNodeText) {
    let mut visit = |i: usize| {
        let n = &tree.nodes[i];
        match n.kind(tree) {
            node::Kind::Text(s) => add(tree.str(s), &n.style, n.text_memo(tree)),
            node::Kind::Input { line_style: 1.., .. } => {}
            node::Kind::Input { value, placeholder, multiline, .. } => {
                let shown = tree.str(if !multiline && value.len == 0 { placeholder } else { value });
                add(if shown.is_empty() { " " } else { shown }, &n.style, None);
            }
            _ => {}
        }
    };
    if let Some((_, dirty, _)) = tree.pending_layout() && tree.layout_epoch == crate::layout::measure_epoch() {
        for (j, &i) in dirty.iter().enumerate() {
            if !tree.same_mono_natural(j) { visit(i as usize); }
        }
    } else {
        for i in 0..tree.nodes.len() { visit(i); }
    }
}

/// The natural size of a leaf node at most `max_w` wide, at backing `scale`.
pub(crate) fn measure_leaf(
    tree: &Tree,
    idx: u32,
    max_w: f32,
    scale: f32,
    images: &mut crate::image::ImageCache,
) -> crate::geom::Size {
    use crate::geom::Size;
    let n = &tree.nodes[idx as usize];
    let st = &n.style;
    match n.kind(tree) {
        node::Kind::Text(s) => {
            let size = crate::text::measure_node(n.text_memo(tree), tree.str(s), st, Some(max_w), scale);
            if crate::style::lengths_round() { Size { w: size.w.ceil(), h: size.h } } else { size }
        }
        node::Kind::Input { value, placeholder, multiline: false, .. } => {
            let shown = if value.len > 0 { tree.str(value) } else { tree.str(placeholder) };
            let shown = if shown.is_empty() { " " } else { shown };
            let one_line = crate::style::Style { lines: 1, ..*st };
            let m = crate::text::measure_input(shown, &one_line, None, scale);
            Size { w: m.w.min(max_w), h: m.h }
        }
        node::Kind::Input { value, line_style, .. } => {
            let v = tree.str(value);
            crate::text::measure_editor(if v.is_empty() { " " } else { v }, st, line_style, Some(max_w), scale)
        }
        node::Kind::Image(node::ImageSrc::Symbol(name)) => match images.symbol_metrics(tree.str(name), st.font_size, st.weight) {
            Some(m) => Size { w: m.align.w, h: m.align.h },
            None => Size { w: st.font_size, h: st.font_size },
        },
        node::Kind::Image(node::ImageSrc::Pixels(i)) => {
            let p = &tree.pixels[i as usize];
            let (w, h) = (p.width() as f32 / p.scale(), p.height() as f32 / p.scale());
            if w <= max_w { Size { w, h } } else { Size { w: max_w, h: h * max_w / w } }
        }
        node::Kind::Image(src) => match images.measure(crate::paint::image_source(tree, src)) {
            Some((w, h)) => {
                let (w, h) = (w as f32, h as f32);
                if w <= max_w { Size { w, h } } else { Size { w: max_w, h: h * max_w / w } }
            }
            None => Size::default(),
        },
        node::Kind::Native(c) => {
            let s = crate::platform::native::fitting_size(c, tree);
            Size { w: s.width as f32, h: s.height as f32 }
        }
        _ => Size::default(),
    }
}

/// The text system's waker: file fonts or glyphs finished on a background thread. Text in a font
/// that just loaded was laid out as the system font and not drawn, so lay everything out again;
/// glyphs that just rasterized only need drawing.
#[cfg(not(target_arch = "wasm32"))]
fn text_landed() {
    crate::task::with_cx(|cx| {
        let landed = crate::text::poll();
        if landed.fonts {
            cx.relayout();
        } else if landed.glyphs {
            cx.request_all_frames();
        }
        cx.wake_waiting(None);
    });
}

fn images_landed() {
    crate::task::with_cx(Cx::images_landed);
}

/// A window drawn offscreen in its two layers: the Metal view's pixels, and the layer over the
/// hosted views' if something draws in it. Premultiplied BGRA rows top to bottom.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct ShotLayers<T = u8> {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<T>,
    pub upper: Option<Vec<T>>,
}

/// Lays premultiplied BGRA `top` over `bottom`, pixel by pixel (source over).
#[cfg(not(target_arch = "wasm32"))]
fn over(bottom: &mut [u8], top: &[u8]) {
    let (bottom, _) = bottom.as_chunks_mut::<4>();
    let (top, _) = top.as_chunks::<4>();
    for (b, t) in bottom.iter_mut().zip(top) {
        let keep = 255 - t[3] as u32;
        for c in 0..4 {
            b[c] = (t[c] as u32 + (b[c] as u32 * keep + 127) / 255).min(255) as u8;
        }
    }
}
