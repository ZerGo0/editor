//! Scroll containers in the app: which container a gesture belongs to, its physics state
//! (scroll/, matched to AppKit), keeping that state in step with layout, and the public
//! `cx.scroll_to` / `cx.scroll_offset`.

use crate::app::{Cx, KeyMap};
use crate::event::{Event, Mods, Phase};
use crate::geom::{Point, Size};
use crate::input::FrameNode;
use crate::node::{HandlerKind, NodeData, Tree};
use crate::scroll::{Deceleration, ScrollState};
use crate::style::Overflow;

/// One scroll container's physics plus the sizes it was last given.
pub(crate) struct Scroller {
    pub state: ScrollState,
    /// Which axes the container scrolls (x, y). Deltas on the others are dropped.
    pub axes: (bool, bool),
    pub viewport: Size,
    pub content: Size,
    /// The paint pass that last drew it and how many more of its nodes that pass has drawn, for
    /// containers that share a key.
    painted: u64,
    repeats: u32,
    /// `scroll_to` on an existing container, applied only after the next layout.
    pub(crate) pending: Option<(Point, bool)>,
    /// One of its nodes has an `on_scroll`.
    listens: bool,
    /// The offset `on_scroll` last heard.
    reported: Point,
    /// Its overlay scroll bars, for a container with `.indicators()`.
    pub ind: crate::scrollbar::Indicators,
}

impl Scroller {
    #[inline]
    fn new(axes: (bool, bool), viewport: Size, content: Size, painted: u64) -> Scroller {
        let mut state = ScrollState::new(viewport, content);
        if cfg!(target_os = "ios") {
            state.set_deceleration(Deceleration::ios());
        }
        Scroller { state, axes, viewport, content, painted, repeats: 0, pending: None, listens: false, reported: Point::default(), ind: Default::default() }
    }

    /// Only first paint or the first gesture over an unkeyed container needs insertion.
    #[cold]
    fn insert(map: &mut KeyMap<Scroller>, id: u64, axes: (bool, bool), view: Size, content: Size, pass: u64) -> &mut Scroller {
        map.entry(id).or_insert_with(|| Scroller::new(axes, view, content, pass))
    }

    /// The position callers see, including an outstanding programmatic move.
    pub(crate) fn offset(&self) -> Point {
        self.pending.map_or_else(|| self.state.offset(), |(to, _)| to)
    }
}

/// Where a scroll container is and how much there is to scroll. The furthest `offset` can go is
/// `content` minus `viewport`; past that, or below 0, is the rubber band.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Scroll {
    /// The content point at its top-left, or where a `scroll_to` that hasn't drawn is taking it.
    pub offset: Point,
    /// The visible area: its box minus borders, as last drawn.
    pub viewport: Size,
    /// The size of what scrolls, as last drawn.
    pub content: Size,
}

/// Which axes an overflow mode scrolls, or None if it doesn't scroll.
pub(crate) fn scroll_axes(o: Overflow) -> Option<(bool, bool)> {
    match o {
        Overflow::ScrollX => Some((true, false)),
        Overflow::ScrollY => Some((false, true)),
        Overflow::Scroll => Some((true, true)),
        _ => None,
    }
}

impl Cx {
    /// A trackpad or wheel event. The `on_wheel` node or scroll container under the pointer when a
    /// gesture begins owns the whole gesture, momentum included, as in AppKit.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn on_scroll(&mut self, window: usize, pos: Point, delta: Point, precise: bool, phase: Phase, momentum: Phase, mods: Mods, time: f64, velocity: Option<Point>) {
        let wheel = phase == Phase::None && momentum == Phase::None;
        if wheel || matches!(phase, Phase::MayBegin | Phase::Began) {
            self.wheel_owner = self.pick_wheel(window, pos).map(|id| (window, id));
        }
        if let Some((_, id)) = self.wheel_owner.filter(|(w, _)| *w == window) {
            if let Some(fi) = self.windows[window].input.find(id) {
                let e = Event { window_pos: pos, delta, precise, phase, momentum, mods, ..Event::default() };
                self.fire(window, fi, HandlerKind::Wheel, "", &e);
            }
            return;
        }
        let owner = self.scroll_owner.filter(|(w, _)| *w == window).map(|(_, id)| id);
        let id = match phase {
            Phase::MayBegin => owner.or_else(|| self.pick_scroller(window, pos, Point::default())),
            Phase::Began => self.pick_scroller(window, pos, delta),
            _ if wheel => self.pick_scroller(window, pos, delta),
            _ => owner,
        };
        let Some(id) = id else { return };
        self.scroll_owner = Some((window, id));
        let s = match self.windows[window].scrollers.get_mut(&id) {
            Some(s) => s,
            None => {
                let Some(s) = self.start_scroller(window, id) else { return };
                s
            }
        };
        let x = s.axes.0 && s.content.w > s.viewport.w;
        let y = s.axes.1 && (s.content.h > s.viewport.h || s.state.is_stretched_y());
        let d = Point { x: if x { delta.x } else { 0.0 }, y: if y { delta.y } else { 0.0 } };
        s.state.scroll_event(time, d, precise, phase, momentum, velocity);
        self.request_repaint(window);
    }

    /// The finger came down at `pos`: stop what is coasting there, as UIScrollView does the instant a
    /// touch lands, and say whether anything was — a lift after it activates nothing, not the row that
    /// slid under the thumb. Bounce springs and `scroll_to` eased moves are
    /// left running: a stopped spring would leave content outside its bounds with nothing pulling it
    /// back. False when nothing is coasting, so a plain tap clicks as usual.
    #[cfg(not(target_arch = "wasm32"))]
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn stop_momentum(&mut self, window: usize, pos: Point) -> bool {
        if self.windows.get(window).is_none() {
            return false;
        }
        let id = self.pick_scroller(window, pos, Point::default()).or_else(|| {
            self.windows[window].scrollers.iter().find(|(_, s)| s.state.coasting()).map(|(&id, _)| id)
        });
        let Some(id) = id else { return false };
        let Some(s) = self.windows[window].scrollers.get_mut(&id) else { return false };
        if !s.state.stop_coast() {
            return false;
        }
        self.scroll_owner = Some((window, id));
        self.request_repaint(window);
        true
    }

    #[inline(never)]
    fn scroll_node(&self, window: usize, n: &FrameNode) -> Option<(&Tree, &NodeData)> {
        let tree = self.tree_of(window, n)?;
        Some((tree, &tree.nodes[n.idx() as usize]))
    }

    /// The innermost node under `pos` with an `on_wheel`, unless a scroll container comes first.
    fn pick_wheel(&self, window: usize, pos: Point) -> Option<u64> {
        let input = &self.windows[window].input;
        for fi in input.hit(pos) {
            let n = input.nodes.node_at(fi);
            let Some((tree, d)) = self.scroll_node(window, &n) else { continue };
            if scroll_axes(d.style.overflow).is_some() {
                return None;
            }
            if tree.has_handler(n.idx(), HandlerKind::Wheel) {
                return Some(n.id);
            }
        }
        None
    }

    /// The innermost scroll container under `pos` that scrolls along the gesture's main axis and
    /// has somewhere to go on it; failing that, the innermost one on that axis. What's over a
    /// scroller and isn't inside it, such as a list's header band, doesn't stop it scrolling.
    fn pick_scroller(&self, window: usize, pos: Point, delta: Point) -> Option<u64> {
        let input = &self.windows[window].input;
        let vertical = delta.y.abs() >= delta.x.abs();
        let mut fallback = None;
        let path = input.hit_scroll(pos).map(|i| (input.nodes.node_at(i), input.placed(i).1));
        let beneath = input.nodes.direct().iter().rev().filter(|n| {
            let r = n.rect;
            ((pos.y >= r.y) & (pos.y < r.y + r.h)) && ((pos.x >= r.x) & (pos.x < r.x + r.w))
                && input.nodes.clip(n).contains(pos)
        }).map(|n| (*n, n.rect));
        let effects = !input.inside.is_empty();
        let shown = (0..if effects { input.nodes.len() as u32 } else { 0 }).rev().filter(|&i| input.over(i, pos))
            .map(|i| (input.nodes.node_at(i), input.placed(i).1));
        for (n, rect) in path.chain(beneath.take(if effects { 0 } else { usize::MAX })).chain(shown) {
            let Some((tree, d)) = self.scroll_node(window, &n) else { continue };
            let Some((ax, ay)) = scroll_axes(d.style.overflow) else { continue };
            let any = delta == Point::default();
            if !(any || (vertical && ay) || (!vertical && ax)) {
                continue;
            }
            let content = tree.scroll_size.get(n.idx() as usize).copied().unwrap_or_default();
            let view = viewport(rect, d.style.border);
            let room = if any { content.w > view.w || content.h > view.h } else if vertical { content.h > view.h } else { content.w > view.w };
            let key = d.extra(tree).key;
            let id = if key != 0 { key } else { n.id };
            if room {
                return Some(id);
            }
            fallback.get_or_insert(id);
        }
        fallback
    }

    /// The physics for scroll container `id`, created from its painted node the first time.
    #[cold]
    fn start_scroller(&mut self, window: usize, id: u64) -> Option<&mut Scroller> {
        let fi = self.windows[window].input.find(id)?;
        let n = self.windows[window].input.nodes.node_at(fi);
        let (tree, d) = self.scroll_node(window, &n)?;
        let axes = scroll_axes(d.style.overflow)?;
        let view = viewport(self.windows[window].input.placed(fi).1, d.style.border);
        let content = tree.scroll_size.get(n.idx() as usize).copied().unwrap_or_default();
        Some(Scroller::insert(&mut self.windows[window].scrollers, id, axes, view, content, 0))
    }

    /// Notes one more paint of the scroll container with `key` this pass: 0 for the first node on
    /// that key, 1 for the next that shares it, and so on.
    pub(crate) fn scroller_repeat(&mut self, window: usize, key: u64) -> u32 {
        let pass = self.paint_pass;
        let Some(s) = self.windows[window].scrollers.get_mut(&key) else { return 0 };
        s.repeats = if s.painted == pass { s.repeats + 1 } else { 0 };
        s.painted = pass;
        s.repeats
    }

    /// Advances `window`'s scroll animations to `now`. True while any still needs frames.
    pub(crate) fn tick_scrolls(&mut self, window: usize, now: f64) -> bool {
        let mut moving = false;
        for s in self.windows[window].scrollers.values_mut() {
            moving |= s.state.tick(now);
        }
        moving
    }

    /// Called by paint for each scroll container it draws: keeps the physics' sizes in step with
    /// layout, applies a pending `scroll_to`, and returns the offset to draw, snapped to pixels.
    /// A keyed container gets its state on first paint, so `cx.scroll` can answer before any scroll.
    /// With several containers on one key, the first painted sets the sizes, so the others can't
    /// clamp or spring it, and all of them draw at its offset.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn scroll_offset_for_paint(&mut self, window: usize, id: u64, keyed: bool, repeat: u32, listens: bool, axes: (bool, bool), view: Size, content: Size, scale: f32) -> Point {
        let now = self.frame_now;
        let pass = self.paint_pass;
        let w = &mut self.windows[window];
        let pending = if w.scroll_pending.is_empty() { None } else { w.scroll_pending.remove(&id) };
        let s = if let Some(s) = w.scrollers.get_mut(&id) {
            s
        } else if keyed || pending.is_some() {
            Scroller::insert(&mut w.scrollers, id, axes, view, content, pass)
        } else {
            return Point::default();
        };
        if repeat == 0 && s.viewport != view {
            s.viewport = view;
            s.state.set_viewport(view);
        }
        let mut again = false;
        if repeat == 0 && s.content != content {
            s.content = content;
            s.state.set_content(content, now);
            again = s.state.animating();
        }
        if let Some((to, animated)) = pending.or(s.pending.take()) {
            s.state.scroll_to(to, animated, now);
            again |= s.state.animating();
        }
        s.listens = if repeat == 0 { listens } else { s.listens || listens };
        if listens {
            w.has_scroll_listeners = true;
        }
        let o = s.state.offset();
        let moving = s.state.is_moving();
        again |= s.listens && o != s.reported;
        if again {
            self.request_frame(window);
        }
        let snap = |v: f32| (v * scale).round() / scale;
        if cfg!(target_os = "ios") && moving {
            return o;
        }
        Point { x: snap(o.x), y: snap(o.y) }
    }

    /// Runs `on_scroll` for each container whose offset changed since it last heard, before the
    /// frame renders. A `scroll_to` counts from now, though it applies at paint: it's where
    /// `cx.scroll` says the container is. Comparing each listener's offset is all this costs, and
    /// nothing runs on an idle window, which draws no frames.
    pub(crate) fn fire_scrolled(&mut self, window: usize) {
        if !self.windows[window].has_scroll_listeners {
            return;
        }
        if self.running.is_some() {
            return;
        }
        let w = &mut self.windows[window];
        let pending = &w.scroll_pending;
        let mut moved = std::mem::take(&mut self.moved_scratch);
        let mut any_listens = false;
        for (&id, s) in &mut w.scrollers {
            if !s.listens {
                continue;
            }
            any_listens = true;
            let at = match pending.get(&id).copied().or(s.pending) {
                Some((to, false)) => to,
                _ => s.state.offset(),
            };
            if at != s.reported {
                s.reported = at;
                moved.push((id, s.repeats));
            }
        }
        w.has_scroll_listeners = any_listens;
        for (id, repeats) in moved.drain(..) {
            for repeat in 0..=repeats {
                if let Some(fi) = self.windows[window].input.find(crate::paint::repeat_id(id, repeat)) {
                    self.fire(window, fi, HandlerKind::Scroll, "", &Event::default());
                }
            }
        }
        if moved.capacity() >= self.moved_scratch.capacity() {
            self.moved_scratch = moved;
        }
    }

    /// Scrolls the container with `.key(key)` in `this_window` so `offset` is at its top-left, e.g.
    /// to keep a selected row in view. Eased like AppKit's when `animated`. Applies at the next frame.
    pub fn scroll_to(&mut self, key: &str, offset: Point, animated: bool) {
        let Some(window) = self.this_index() else { return };
        let w = &mut self.windows[window];
        let id = crate::node::key_hash(key);
        if w.scroll_pending.is_empty() && let Some(s) = w.scrollers.get_mut(&id) {
            s.pending = Some((offset, animated));
        } else {
            w.scroll_pending.insert(id, (offset, animated));
        }
        self.request_frame(window);
    }

    /// Moves the node with `.key(key)` in `this_window`, and everything in it, by `by` points from
    /// where layout put it, from this frame on, without rendering or laying anything out; hit
    /// testing and hover follow it. Stays until slid again; `pt(0, 0)` puts it back. For content an
    /// app moves itself every frame, with renders that return `keep()` while only the slide changed.
    pub fn slide(&mut self, key: &str, by: Point) {
        let Some(window) = self.this_index() else { return };
        let id = crate::node::key_hash(key);
        let slides = &mut self.windows[window].slides;
        let at = slides.iter().position(|&(k, ..)| k == id);
        let was = at.map_or(Point::default(), |i| slides[i].1);
        if was == by {
            return;
        }
        match (at, by == Point::default()) {
            (Some(i), true) => {
                slides.swap_remove(i);
            }
            (Some(i), false) => slides[i].1 = by,
            (None, _) => slides.push((id, by, u64::MAX)),
        }
        self.request_frame(window);
    }

    /// Where the container with `.key(key)` in `this_window` is scrolled to: the content point at
    /// its top-left, or where a `scroll_to` that hasn't drawn yet is taking it.
    pub fn scroll_offset(&self, key: &str) -> Point {
        let Some(window) = self.this_index() else { return Point::default() };
        let id = crate::node::key_hash(key);
        let w = &self.windows[window];
        if let Some(&(to, _)) = w.scroll_pending.get(&id) {
            return to;
        }
        w.scrollers.get(&id).map_or(Point::default(), Scroller::offset)
    }

    /// Where the container with `.key(key)` in `this_window` is scrolled, how big it is, and how
    /// much it holds. Sizes are from its last paint; all zero before its first.
    pub fn scroll(&self, key: &str) -> Scroll {
        let Some(window) = self.this_index() else { return Scroll::default() };
        let id = crate::node::key_hash(key);
        let w = &self.windows[window];
        let mut scroll = w.scrollers.get(&id).map_or_else(Scroll::default, |s| Scroll {
            offset: s.offset(), viewport: s.viewport, content: s.content,
        });
        if let Some(&(to, _)) = w.scroll_pending.get(&id) {
            scroll.offset = to;
        }
        scroll
    }
}

/// A scroll container's viewport: its border box minus borders.
pub(crate) fn viewport(r: crate::geom::Rect, border: [f32; 4]) -> Size {
    Size { w: (r.w - border[1] - border[3]).max(0.0), h: (r.h - border[0] - border[2]).max(0.0) }
}
