//! Scroll indicators: the overlay scroll bars of AppKit, for a container that asks with
//! `.indicators()`. A bar appears while its container scrolls, holds a moment, fades out, shows
//! its track and thickens while the pointer is over its strip, and its knob can be dragged; a click
//! in the track pages. Where the system asks for "Show scroll bars: Always" (legacy scrollers) the
//! bars stay on screen, track and all. The geometry and timing are plain functions below; `Cx` paints
//! them and feeds them the pointer.

use crate::app::Cx;
use crate::geom::{Point, Rect, Size, Zoom};
use crate::scene::{self, ClipId, Scene};
use crate::style::{rgba, Color, Curve};

/// The width of a bar's strip, where the pointer finds it: AppKit's overlay scroller is 17 points wide.
/// iOS has no strip of its own to hit (you scroll by dragging the content), so the strip there is only
/// as wide as a comfortable target for the knob, and the knob inside it is the 3 points iOS draws.
#[cfg(not(target_os = "ios"))]
const STRIP: f32 = 17.0;
#[cfg(target_os = "ios")]
const STRIP: f32 = 14.0;
/// The knob's thickness at rest and while the pointer is over the strip (when the track shows too), and its
/// distance from the container's edge and from each end of the slot it travels in.
#[cfg(not(target_os = "ios"))]
const KNOB: f32 = 6.0;
#[cfg(target_os = "ios")]
const KNOB: f32 = 3.0;
#[cfg(not(target_os = "ios"))]
const KNOB_OVER: f32 = 11.0;
/// iOS's scroll indicator never widens: not while the content scrolls and not under an iPad's pointer
/// either, which only shows the same 3-point bar. So the "over" thickness is the resting one.
#[cfg(target_os = "ios")]
const KNOB_OVER: f32 = KNOB;
#[cfg(not(target_os = "ios"))]
const INSET: f32 = 3.0;
#[cfg(target_os = "ios")]
const INSET: f32 = 2.0;
/// With the pointer over it the knob gives up this much at each end, within its track.
#[cfg(not(target_os = "ios"))]
const OVER_TRIM: f32 = 0.75;
#[cfg(target_os = "ios")]
const OVER_TRIM: f32 = 0.0;
/// The shortest a knob gets, however much there is to scroll: iOS keeps a 36-point thumb grabbable by
/// finger, where AppKit's mouse-sized one stops at 26.
#[cfg(not(target_os = "ios"))]
const MIN_KNOB: f32 = 26.0;
#[cfg(target_os = "ios")]
const MIN_KNOB: f32 = 36.0;
/// After its container last moved a bar holds for `HOLD` seconds, then fades out over `FADE`. iOS keeps
/// its indicator up longer, as UIScrollView does.
#[cfg(not(target_os = "ios"))]
const HOLD: f64 = 0.50;
#[cfg(target_os = "ios")]
const HOLD: f64 = 0.60;
const FADE: f64 = 0.2;

/// One bar of a container (vertical or horizontal), as last painted: where its strip is, where its
/// knob is, and how far the content scrolls. Window points, before any effect, so the pointer can be tested against it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bar {
    pub strip: Rect,
    pub knob: Rect,
    /// The content's offset when the knob is at the end of the strip.
    pub range: f32,
}

/// Vertical comes first both in paint order and for hits where the strips cross.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    Vertical,
    Horizontal,
}

use Axis::{Horizontal, Vertical};

/// The state a container keeps for its bars.
#[derive(Default)]
pub(crate) struct Indicators {
    /// The offset the last paint saw (none before the first), and when it last changed.
    seen: Option<Point>,
    /// When each bar (vertical, horizontal) was last in use: its axis scrolling, the pointer on it or a drag.
    active_at: [f64; 2],
    /// The bar the pointer is over.
    over: Option<Axis>,
    /// A knob being dragged: its bar, and how far into the knob the pointer took it.
    drag: Option<(Axis, f32)>,
    /// Both bars as last painted, and the clip they were painted in.
    bars: [Option<Bar>; 2],
    clip: Rect,
    /// Where the rotated or scaled nodes the container is in put both of those in the window.
    zoom: Zoom,
}

impl Indicators {
    /// Even while the content fits, keep the last offset for a scroll on the very
    /// frame the content grows. Never leave a stale strip hittable after a shrink.
    fn observe(&mut self, offset: Point, now: f64, fits: bool) -> bool {
        if let Some(was) = self.seen.replace(offset) {
            if was.y != offset.y {
                self.active_at[Vertical as usize] = now;
            }
            if was.x != offset.x {
                self.active_at[Horizontal as usize] = now;
            }
        }
        if fits {
            self.bars = [None, None];
        }
        !fits
    }

    fn hit(&self, pos: Point) -> Option<(Axis, &Bar)> {
        for axis in [Vertical, Horizontal] {
            if let Some(bar) = &self.bars[axis as usize]
                && bar.strip.contains(pos)
            {
                return self.clip.contains(pos).then_some((axis, bar));
            }
        }
        None
    }
}

/// Window rectangle from coordinates across and along the bar, respectively.
fn oriented(vertical: bool, cross: f32, along: f32, width: f32, len: f32) -> Rect {
    if vertical { Rect::new(cross, along, width, len) } else { Rect::new(along, cross, len, width) }
}

/// The bar of one axis for a container whose box is `rect`, showing `view` of `content`, scrolled
/// to `offset` (which may be past the ends, on the rubber band), if there is anything to scroll.
/// `thick` is the pointer being over the strip. Two bars cross at the corner without leaving it
/// room, as AppKit's overlay scrollers do.
pub(crate) fn bar(vertical: bool, rect: Rect, border: [f32; 4], view: Size, content: Size, offset: f32, thick: bool) -> Option<Bar> {
    let (len, total) = if vertical { (view.h, content.h) } else { (view.w, content.w) };
    if total <= len + 0.5 || len <= 0.0 {
        return None;
    }
    let (left, top) = (rect.x + border[3], rect.y + border[0]);
    let (cross, along) = if vertical { (left + view.w - STRIP, top) } else { (top + view.h - STRIP, left) };
    let strip = oriented(vertical, cross, along, STRIP, len);
    let slot = (len - 2.0 * INSET).max(0.0);
    let range = total - len;
    let past = if offset < 0.0 { -offset } else { (offset - range).max(0.0) };
    let knob_len = (slot * len / total - past * slot / total).clamp(MIN_KNOB.min(slot), slot);
    let at = INSET + (offset.clamp(0.0, range) / range) * (slot - knob_len);
    let (width, trim) = if thick { (KNOB_OVER, OVER_TRIM) } else { (KNOB, 0.0) };
    let knob = oriented(vertical, cross + STRIP - INSET - width, along + at + trim, width, knob_len - 2.0 * trim);
    Some(Bar { strip, knob, range })
}

impl Bar {
    /// The content offset that puts the knob where a pointer at `along` (a window coordinate on the bar's axis) holds it, having taken it `grab` points into it.
    pub fn offset_at(&self, vertical: bool, along: f32, grab: f32) -> f32 {
        let (start, track, knob) = if vertical { (self.strip.y, self.strip.h, self.knob.h) } else { (self.strip.x, self.strip.w, self.knob.w) };
        let travel = (track - 2.0 * INSET - knob).max(1e-3);
        ((along - grab - start - INSET) / travel).clamp(0.0, 1.0) * self.range
    }

    /// The track the knob rides in while the pointer is over the strip: 11 points thick along the slot.
    fn track(&self, vertical: bool) -> Rect {
        let r = self.strip;
        let (cross, along, len) = if vertical { (r.x, r.y, r.h) } else { (r.y, r.x, r.w) };
        oriented(vertical, cross + STRIP - INSET - KNOB_OVER, along + INSET, KNOB_OVER, (len - 2.0 * INSET).max(0.0))
    }

    /// Where the knob starts along the bar's axis, and how long it is.
    fn knob_span(&self, vertical: bool) -> (f32, f32) {
        if vertical { (self.knob.y, self.knob.h) } else { (self.knob.x, self.knob.w) }
    }
}

/// How far a click in the track scrolls a view of `view` points: the view less a line of 10 points that
/// stays in sight, as an `NSScrollView` does (100 for a view of 110).
fn page(view: f32) -> f32 {
    (view - 10.0).max(view * 0.5)
}

/// How opaque a bar is `since` seconds after its container last moved: whole while it holds, then
/// a linear fade, then gone.
pub(crate) fn fade(since: f64) -> f32 {
    ((HOLD + FADE - since) / FADE).clamp(0.0, 1.0) as f32
}

/// Whether the fade has frames to draw `since` seconds after the last movement. While the bar holds,
/// nothing changes, so nothing is drawn.
pub(crate) fn fading(since: f64) -> bool {
    (HOLD..HOLD + FADE).contains(&since)
}

/// When the hold of a bar that last moved at `active_at` ends, or never if it's over.
fn hold_end(active_at: f64, now: f64) -> f64 {
    if now - active_at < HOLD { active_at + HOLD } else { f64::INFINITY }
}

/// The one wake a window waits for while its bars only hold: `T` is the timer.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Wake<T> {
    /// The earliest end of a hold that the current paint has seen.
    seen: f64,
    /// The same of the last frame.
    due: f64,
    /// The armed timer and when it fires, which can be before `due` if a container moved since.
    timer: Option<(T, f64)>,
}

#[cfg(not(target_arch = "wasm32"))]
impl<T> Default for Wake<T> {
    fn default() -> Wake<T> {
        Wake { seen: f64::INFINITY, due: f64::INFINITY, timer: None }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl<T> Wake<T> {
    pub fn paint_starts(&mut self) {
        self.seen = f64::INFINITY;
    }

    fn holds_until(&mut self, end: f64) {
        self.seen = self.seen.min(end);
    }

    /// A frame is done. If no bar holds any more the wake is dropped. A frame already `requested` paints
    /// the bars again, so it needs none. `arm` makes a timer for a time.
    pub fn frame_done(&mut self, requested: bool, arm: impl FnOnce(f64) -> T) {
        self.due = self.seen;
        if self.due == f64::INFINITY {
            self.timer = None;
        } else if !requested && self.timer.as_ref().is_none_or(|(_, at)| *at > self.due) {
            self.timer = Some((arm(self.due), self.due));
        }
    }

    /// The timer fired at `now`. True if a fade starts, or it's armed again for a hold that a movement
    /// made longer. A frame already `requested` sees to either.
    pub fn fired(&mut self, now: f64, requested: bool, arm: impl FnOnce(f64) -> T) -> bool {
        self.timer = None;
        if requested || self.due == f64::INFINITY {
            return false;
        }
        if now + 1e-4 >= self.due {
            return true;
        }
        self.timer = Some((arm(self.due), self.due));
        false
    }

    /// When the fade starts, if the window waits for that.
    pub fn due(&self) -> Option<f64> {
        self.timer.is_some().then_some(self.due)
    }
}

/// The colours a bar is drawn in: the knob, and the track under it while the pointer is over the strip.
fn colors(dark: bool) -> (Color, Color) {
    if dark { (rgba(0xffffff8c), rgba(0xffffff0c)) } else { (rgba(0x00000080), rgba(0x0000000c)) }
}

fn pill(scene: &mut Scene, bounds: Rect, bg: Color, clip: ClipId) {
    let radius = bounds.w.min(bounds.h) / 2.0;
    scene.quad(scene::Quad { bounds, radii: [radius; 4], curve: Curve::default(), bg, border: [0.0; 4], border_color: Color::TRANSPARENT, gradient: 0, clip });
}

/// Asks for the frame a fade starts with once `at` comes. That frame and the rest run from ticks.
#[cfg(not(target_arch = "wasm32"))]
fn fade_timer(window: usize, at: f64) -> crate::sys::MainTimer {
    crate::sys::main_timer(at - crate::sys::media_time(), move || {
        crate::task::with_cx(move |cx| {
            let Some(w) = cx.windows.get_mut(window) else { return };
            if w.bar_wake.fired(crate::sys::media_time(), w.frame_requested, |at| fade_timer(window, at)) {
                cx.request_frame(window);
            }
        });
    })
}

impl Cx {
    /// Paints the bars of the scroll container `id` over its content: `rect` is its box in window
    /// points, which `zoom` rotates and scales, `view` and `content` its sizes and `offset` where it's scrolled to.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint_indicators(&mut self, window: usize, id: u64, rect: Rect, border: [f32; 4], view: Size, content: Size, offset: Point, axes: (bool, bool), opacity: f32, zoom: Zoom, clip: Rect, clip_id: ClipId, scene: &mut Scene) {
        let now = self.frame_now;
        let w = &mut self.windows[window];
        if w.scrollers.is_empty() {
            return;
        }
        let Some(s) = w.scrollers.get_mut(&id) else { return };
        let ind = &mut s.ind;
        let fits = (!axes.0 || content.w <= view.w + 0.5) && (!axes.1 || content.h <= view.h + 0.5);
        if !ind.observe(offset, now, fits) {
            return;
        }
        if !fits && !w.ever_indicators {
            w.ever_indicators = true;
            w.input.note_indicators();
        }
        (ind.clip, ind.zoom) = (clip, zoom);
        let legacy = crate::sys::legacy_scrollers();
        let (mut keep_fading, mut hold_ends) = (false, f64::INFINITY);
        let mut palette = None;
        for axis in [Vertical, Horizontal] {
            let i = axis as usize;
            let vertical = axis == Vertical;
            let thick = legacy || ind.over == Some(axis);
            let resting = !thick && ind.drag.is_none_or(|(d, _)| d != axis);
            let since = now - ind.active_at[i];
            let alpha = if resting { fade(since) } else { 1.0 };
            let (enabled, offset) = if vertical { (axes.1, offset.y) } else { (axes.0, offset.x) };
            ind.bars[i] = if enabled { bar(vertical, rect, border, view, content, offset, thick) } else { None };
            let Some(b) = &ind.bars[i] else { continue };
            if alpha <= 0.0 {
                continue;
            }
            if resting {
                keep_fading |= fading(since);
                hold_ends = hold_ends.min(hold_end(ind.active_at[i], now));
            }
            let (knob, track) = *palette.get_or_insert_with(|| colors(w.platform.is_dark()));
            let a = alpha * opacity;
            if thick {
                pill(scene, b.track(vertical), track.alpha(a), clip_id);
            }
            pill(scene, b.knob, knob.alpha(a), clip_id);
        }
        #[cfg(target_arch = "wasm32")]
        { keep_fading |= hold_ends < f64::INFINITY; }
        #[cfg(not(target_arch = "wasm32"))]
        w.bar_wake.holds_until(hold_ends);
        if keep_fading {
            self.request_frame(window);
        }
    }

    /// `window`'s frame is done: if its bars only hold, one timer waits for the first fade.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn wait_for_fade(&mut self, window: usize) {
        let w = &mut self.windows[window];
        w.bar_wake.frame_done(w.frame_requested, |at| fade_timer(window, at));
    }

    /// The time to stamp an event with: the last frame's, or the clock while a hold draws none.
    pub(crate) fn event_now(&self) -> f64 {
        #[cfg(not(target_arch = "wasm32"))]
        if !crate::platform::headless() && self.windows.open().any(|w| self.windows[w].bar_wake.due().is_some()) {
            return self.frame_now.max(crate::sys::media_time());
        }
        self.frame_now
    }

    /// The pointer moved to `pos` with no button down: the bar whose strip it's over, if any, shows its
    /// track and thickens its knob. True if that changed, so the window repaints.
    pub(crate) fn indicator_hover(&mut self, window: usize, pos: Point) -> bool {
        if !self.windows[window].ever_indicators {
            return false;
        }
        let mut changed = false;
        let now = self.event_now();
        for s in self.windows[window].scrollers.values_mut() {
            let ind = &mut s.ind;
            let pos = ind.zoom.undo(pos);
            let over = ind.hit(pos).map(|(axis, _)| axis);
            if over != ind.over {
                for axis in [ind.over, over].into_iter().flatten() {
                    ind.active_at[axis as usize] = now;
                }
                ind.over = over;
                changed = true;
            }
        }
        if changed {
            self.request_repaint(window);
        }
        changed
    }

    /// The left button went down at `pos`. If it's on a knob, the knob is taken; in a track off its knob,
    /// the container pages toward the pointer. True if a bar took the press, which then goes no further.
    pub(crate) fn indicator_press(&mut self, window: usize, pos: Point) -> bool {
        if !self.windows[window].ever_indicators {
            return false;
        }
        let now = self.event_now();
        for s in self.windows[window].scrollers.values_mut() {
            let ind = &mut s.ind;
            let pos = ind.zoom.undo(pos);
            let Some((axis, b)) = ind.hit(pos) else { continue };
            let i = axis as usize;
            let vertical = axis == Vertical;
            let along = if vertical { pos.y } else { pos.x };
            let (start, len) = b.knob_span(vertical);
            ind.over = Some(axis);
            ind.active_at[i] = now;
            if (start..start + len).contains(&along) {
                ind.drag = Some((axis, along - start));
            } else {
                let at = s.state.offset();
                let view = if vertical { s.viewport.h } else { s.viewport.w };
                let page = page(view) * if along < start { -1.0 } else { 1.0 };
                let to = if vertical { Point { x: at.x, y: at.y + page } } else { Point { x: at.x + page, y: at.y } };
                s.state.scroll_to(to, true, now);
            }
            self.request_repaint(window);
            return true;
        }
        false
    }

    /// The pointer moved to `pos` with the button down. If a knob is held, the container follows it.
    /// True if one was, so the move goes no further.
    pub(crate) fn indicator_drag(&mut self, window: usize, pos: Point) -> bool {
        if !self.windows[window].ever_indicators {
            return false;
        }
        let now = self.event_now();
        for s in self.windows[window].scrollers.values_mut() {
            let ind = &mut s.ind;
            let Some((axis, grab)) = ind.drag else { continue };
            let i = axis as usize;
            let Some(b) = ind.bars[i] else { continue };
            let vertical = axis == Vertical;
            let pos = ind.zoom.undo(pos);
            let to = b.offset_at(vertical, if vertical { pos.y } else { pos.x }, grab);
            let at = s.state.offset();
            s.state.scroll_to(if vertical { Point { x: at.x, y: to } } else { Point { x: to, y: at.y } }, false, now);
            ind.active_at[i] = now;
            self.request_repaint(window);
            return true;
        }
        false
    }

    /// The button came up: a held knob is let go. True if one was.
    pub(crate) fn indicator_release(&mut self, window: usize, pos: Point) -> bool {
        if !self.windows[window].ever_indicators {
            return false;
        }
        let mut released = false;
        for s in self.windows[window].scrollers.values_mut() {
            if s.ind.drag.take().is_some() {
                released = true;
            }
        }
        if released {
            self.indicator_hover(window, pos);
            self.request_repaint(window);
        }
        released
    }

    /// The pointer left the window: no bar has it over its strip.
    pub(crate) fn indicator_leave(&mut self, window: usize) {
        if !self.windows[window].ever_indicators {
            return;
        }
        let mut changed = false;
        for s in self.windows[window].scrollers.values_mut() {
            changed |= s.ind.over.take().is_some();
        }
        if changed {
            self.request_repaint(window);
        }
    }
}
