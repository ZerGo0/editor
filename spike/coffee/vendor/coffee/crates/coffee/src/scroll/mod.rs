//! Scrolling and pinch physics that match AppKit's NSScrollView frame for frame. Pure logic: the
//! platform feeds trackpad events and display ticks, paint reads the offset.
//!
//! On a touch screen the coast is UIScrollView's instead (`Deceleration::Ios`), whose normal
//! deceleration rate is 0.998 a millisecond: a flick coasts v0/2.002 seconds' worth of points, about
//! 2.5x what AppKit's cubic gives at 2000 pt/s, which is what a finger on glass expects. The rubber
//! band, the bounce and the stop threshold are UIScrollView's too; a Mac keeps AppKit's curve,
//! rubber band and spring exactly.

use crate::event::Phase;
use crate::geom::{Point, Size};

/// Only iOS scrollers select UIScrollView's curve, so a desktop app doesn't carry the phone's bounce
/// and coast.
const IOS_PHYSICS: bool = cfg!(target_os = "ios");

/// Release velocity is an exponential moving average of per-event velocity with this weight.
const VELOCITY_WEIGHT: f64 = 0.8;
/// AppKit coasts on its own curve after the fingers lift: v(t) = (v0^(1/3) - COAST_K t)^3.
const COAST_K: f64 = 15.87;
/// UIScrollView's normal deceleration: the velocity is multiplied by this every millisecond
/// (`UIScrollViewDecelerationRateNormal`).
pub(crate) const IOS_DECELERATION_NORMAL: f64 = 0.998;
/// UIScrollView stops a coast once it is this slow, in points per second: the exponential tail
/// below it is under a point long before it reaches zero.
const IOS_COAST_STOP: f64 = 10.0;
/// UIScrollView's overscroll settles on a first-order decay of the stretch at 0.99 a millisecond;
/// `-1000 ln(0.99)` is that rate per second, the unit everything here is timed in.
const IOS_BOUNCE_DECAY: f64 = 10.050_335_853_5;
/// Where a bounce rests: `|offset - edge| < 0.5 pt` and slower than the coast's stop.
const IOS_BOUNCE_REST: f64 = 0.5;
/// The coast's clock starts this much before the tick that sees the lift-off.
const COAST_LEAD: f64 = 0.0003;
/// Rubber band spring: stretch(t) = (s0 + BOUNCE_GAIN v t) e^(-SPRING_RATE t).
const SPRING_RATE: f64 = 12.4;
const BOUNCE_GAIN: f64 = 0.30;
/// Velocity fed into a bounce is clamped to this, in points per second.
const BOUNCE_MAX_VELOCITY: f64 = 20_000.0;
/// The sanity clamp on a phone's bounce velocity, which UIScrollView has no cap on at all: only a
/// number that isn't finite could get past it.
const IOS_MAX_VELOCITY: f64 = 40_000.0;
/// Rubber band while dragging: stretch = c F / (1 + c F / d), F = finger travel past the edge,
/// d = the viewport's extent on that axis.
const ELASTIC_SLOPE: f64 = 0.075;
/// Pushing back toward the content while stretched only counts this much against F.
const ELASTIC_RETURN: f64 = 0.63;
/// UIScrollView's rubber band coefficient for a plain scroll view.
const IOS_ELASTIC_SLOPE: f64 = 0.55;
/// Pushing back toward the content counts in full on a phone: the band gives up its stretch over
/// exactly the travel it took, so the content crosses the edge where the finger does.
const IOS_ELASTIC_RETURN: f64 = 1.0;
/// A phone locks a gesture's axis once its travel dominates the other's by this much.
const LOCK_RATIO: f64 = 1.5;
/// A lift this soon after a touch stopped a coast is a second flick at the same list, and keeps the
/// speed of the coast it caught if it is fast and goes the same way.
const CATCH_WINDOW: f64 = 0.30;
const CATCH_BOOST: f64 = 0.65;
const CATCH_MIN_NEW: f64 = 350.0;
const CATCH_MIN_CAUGHT: f64 = 300.0;
/// Points per line for mouse wheels without precise deltas (NSScrollView's default line scroll).
const LINE: f64 = 10.0;
/// scroll_to and zoom animations: Core Animation's default curve over this many seconds.
const EASE_DURATION: f64 = 0.25;

/// How a coast slows down after the fingers lift: AppKit's cubic curve on a Mac, UIScrollView's
/// exponential one on a phone, so a flick on glass coasts the distance a finger expects.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Deceleration {
    /// AppKit's curve: v(t) = (v0^(1/3) - K t)^3.
    AppKit,
    /// UIScrollView's curve: v(t) = v0 * rate^(1000 t), where `rate` is its deceleration rate.
    Ios { rate: f64 },
}

impl Deceleration {
    /// The curve UIScrollView's normal rate gives: the velocity decays by `0.998` a millisecond.
    pub(crate) const fn ios() -> Deceleration {
        Deceleration::Ios { rate: IOS_DECELERATION_NORMAL }
    }

    /// How fast the exponential decays, `k` in v = v0 e^(-k t), or None for AppKit's cubic.
    fn decay(self) -> Option<f64> {
        match self {
            Deceleration::Ios { rate } if IOS_PHYSICS && rate > 0.0 && rate < 1.0 => Some(-1000.0 * rate.ln()),
            Deceleration::Ios { .. } | Deceleration::AppKit => None,
        }
    }
}

/// Scroll position of one scrollable container, in points, driven by trackpad and wheel events.
#[derive(Clone, Debug)]
pub(crate) struct ScrollState {
    axes: [Axis; 2],
    /// Content scale set by pinching; the offset is in scaled (on-screen) points.
    zoom: f64,
    /// Content size before zoom.
    content: [f64; 2],
    /// Timestamp of the last gesture event, for velocity.
    last_time: f64,
    /// New input to drain or motion that outlived the last tick. An idle
    /// panel needs only this flag checked, not both axes' state and deltas.
    needs_tick: bool,
    /// A lift-off arrived since the last tick.
    released: bool,
    /// The OS ended its momentum since the last tick; AppKit stops coasting right there.
    momentum_ended: bool,
    /// The OS started momentum after the last lift-off (it judged the release a fling).
    momentum_began: bool,
    /// A pinch is in progress: the offset may leave the content until it ends.
    pinching: bool,
    /// The finger travel each axis has taken since the gesture began, for the phone's axis lock.
    travel: [f64; 2],
    /// The axis a phone gesture locked to (0 = x, 1 = y), until it ends.
    lock: Option<u8>,
    /// The exit velocity a phone measured at the lift, in points per second and the same sign as a
    /// delta's: the axis coasts on this instead of the per-event average when it's there.
    release_velocity: Option<[f64; 2]>,
    /// When the lift happened, on the same clock as the ticks.
    released_at: f64,
    /// The velocity of the coast a touch stopped, and when: a second flick right after it keeps it.
    caught: Option<(f64, [f64; 2])>,
}

#[derive(Clone, Copy, Debug)]
struct Axis {
    pos: f64,
    max: f64,
    viewport: f64,
    /// Finger travel past the edge during a drag, signed like the offset (0 when not stretched).
    force: f64,
    /// Drag deltas that arrived since the last tick; AppKit applies them once per display cycle.
    pending: f64,
    velocity: f64,
    sampled: bool,
    motion: Motion,
    /// OS momentum kept arriving while this axis bounced off the edge with this sign.
    bounced: f64,
    /// The next drag delta is the gesture's first.
    first: bool,
    /// The curve this axis coasts on.
    decel: Deceleration,
    /// When `advance` last evaluated this axis: what a coast's velocity is read at, when a touch
    /// stops it.
    last_at: f64,
}

#[derive(Clone, Copy, Debug)]
enum Motion {
    Idle,
    Drag,
    /// Coasting from `from`, crossing an edge `edge_at` seconds after `start`
    /// (infinite if it stops first).
    Coast { start: f64, from: f64, curve: Coast, edge_at: f64 },
    /// Returning to `edge` from stretch `s0` with initial outward speed term `a`.
    Spring { start: f64, edge: f64, s0: f64, a: f64 },
    /// UIScrollView's overscroll: returning to `edge` from stretch `s0` at `v0` points/s, the
    /// stretch decaying at `IOS_BOUNCE_DECAY` while the coast's own rate bleeds the velocity in.
    Bounce { start: f64, edge: f64, s0: f64, v0: f64 },
    /// Eased move from `from` to `to`.
    Ease { start: f64, from: f64, to: f64 },
}

impl Motion {
    #[inline]
    fn animating(&self) -> bool {
        matches!(self, Motion::Coast { .. } | Motion::Spring { .. } | Motion::Bounce { .. } | Motion::Ease { .. })
    }
}

impl Axis {
    fn new(viewport: f64, content: f64) -> Axis {
        Axis {
            pos: 0.0,
            max: (content - viewport).max(0.0),
            viewport,
            force: 0.0,
            pending: 0.0,
            velocity: 0.0,
            sampled: false,
            motion: Motion::Idle,
            bounced: 0.0,
            first: false,
            decel: Deceleration::AppKit,
            last_at: 0.0,
        }
    }

    /// Whether this axis coasts on UIScrollView's curve, and so drags, bounces and stops as it does.
    fn is_ios(&self) -> bool {
        IOS_PHYSICS && matches!(self.decel, Deceleration::Ios { .. })
    }

    /// Signed distance past the nearest edge, 0 inside the content.
    fn stretch(&self) -> f64 {
        if self.pos < 0.0 {
            self.pos
        } else if self.pos > self.max {
            self.pos - self.max
        } else {
            0.0
        }
    }

    fn edge_of(&self, sign: f64) -> f64 {
        if sign < 0.0 { 0.0 } else { self.max }
    }

    /// Applies finger travel `d`, with AppKit's rubber band past the edges on a Mac and
    /// UIScrollView's (`c = 0.55`, and a return that counts in full) on a phone.
    #[inline(never)]
    fn drag(&mut self, d: f64) {
        debug_assert!(d != 0.0);
        let ios = self.is_ios();
        let (slope, give) = if ios { (IOS_ELASTIC_SLOPE, IOS_ELASTIC_RETURN) } else { (ELASTIC_SLOPE, ELASTIC_RETURN) };
        let first = std::mem::take(&mut self.first);
        let bounced = std::mem::take(&mut self.bounced);
        if !ios && first && self.force == 0.0 && bounced != 0.0 && d.signum() == bounced && self.pos == self.edge_of(bounced) {
            self.pos += d;
            self.force = rebound_signed(d, self.viewport, slope);
            return;
        }
        if self.force == 0.0 {
            let p = self.pos + d;
            if (0.0..=self.max).contains(&p) {
                self.pos = p;
                return;
            }
            let edge = if p < 0.0 { 0.0 } else { self.max };
            self.force = p - edge;
        } else if d.signum() == self.force.signum() {
            self.force += d;
        } else {
            let needed = self.force.abs() / give;
            if d.abs() < needed {
                self.force += d * give;
            } else {
                let edge = self.edge_of(self.force);
                self.force = 0.0;
                self.pos = (edge + d.signum() * (d.abs() - needed)).clamp(0.0, self.max);
                return;
            }
        }
        let stretch = elastic(self.force.abs(), self.viewport, slope) * self.force.signum();
        self.pos = self.edge_of(self.force) + if ios { stretch } else { stretch.ceil() };
    }

    /// Starts what happens after the fingers lift at time `start` moving at `v` points/s.
    #[inline(never)]
    fn release(&mut self, start: f64, v: f64) {
        self.pending = 0.0;
        self.force = 0.0;
        let s = self.stretch();
        if self.is_ios() {
            self.velocity = v;
            self.motion = if s != 0.0 {
                Motion::Bounce { start, edge: self.edge_of(s), s0: s, v0: v.clamp(-IOS_MAX_VELOCITY, IOS_MAX_VELOCITY) }
            } else if v != 0.0 {
                self.coast(start - COAST_LEAD, v)
            } else {
                Motion::Idle
            };
            return;
        }
        self.motion = if s != 0.0 {
            self.velocity = v;
            Motion::Spring { start, edge: self.edge_of(s), s0: s, a: 0.0 }
        } else if v != 0.0 {
            self.coast(start - COAST_LEAD, v)
        } else {
            Motion::Idle
        };
    }

    /// The OS started momentum right after a release while stretched: the spring gets the
    /// release velocity (clamped), from its start. A phone's bounce already has it.
    #[inline(never)]
    fn fling_out(&mut self) {
        if self.is_ios() {
            return;
        }
        if let Motion::Spring { start, edge, s0, a: 0.0 } = self.motion
            && s0 != 0.0
        {
            let v = self.velocity.clamp(-BOUNCE_MAX_VELOCITY, BOUNCE_MAX_VELOCITY);
            self.motion = Motion::Spring { start, edge, s0, a: BOUNCE_GAIN * v };
        }
    }

    fn coast(&self, start: f64, velocity: f64) -> Motion {
        let curve = Coast::new(self.decel, velocity);
        let room = if velocity > 0.0 { self.max - self.pos } else { self.pos };
        Motion::Coast { start, from: self.pos, curve, edge_at: curve.time_to(room.max(0.0)) }
    }

    /// Stops any animation where it is now.
    fn freeze(&mut self) {
        if self.motion.animating() {
            self.motion = Motion::Idle;
        }
    }

    /// Moves the axis to time `now`. Returns true while it's still animating.
    #[inline(never)]
    fn advance(&mut self, now: f64, momentum_ended: bool) -> bool {
        let ios = self.is_ios();
        self.last_at = now;
        if let Motion::Coast { start, from, curve, edge_at } = self.motion {
            let dir = curve.dir();
            let t = now - start;
            if t >= edge_at {
                let v = curve.velocity(edge_at);
                let edge = self.edge_of(dir);
                self.motion = if ios {
                    Motion::Bounce { start: start + edge_at, edge, s0: 0.0, v0: dir * v.clamp(-IOS_MAX_VELOCITY, IOS_MAX_VELOCITY) }
                } else {
                    Motion::Spring { start: start + edge_at, edge, s0: 0.0, a: BOUNCE_GAIN * v.min(BOUNCE_MAX_VELOCITY) * dir }
                };
            } else if momentum_ended {
                self.motion = Motion::Idle;
                return false;
            } else {
                self.pos = from + dir * curve.distance(t);
                if t >= curve.duration() {
                    self.motion = Motion::Idle;
                }
                return !matches!(self.motion, Motion::Idle);
            }
        }
        match self.motion {
            Motion::Spring { start, edge, s0, a } => {
                let t = (now - start).max(0.0);
                let s = (s0 + a * t) * (-SPRING_RATE * t).exp();
                let back_inside = s0 != 0.0 && s.signum() != s0.signum() || s0 == 0.0 && a != 0.0 && s.signum() != a.signum();
                if s.abs() < 0.1 || back_inside {
                    self.pos = edge;
                    self.motion = Motion::Idle;
                } else {
                    self.pos = edge + s;
                }
            }
            Motion::Bounce { start, edge, s0, v0 } if IOS_PHYSICS => {
                let t = (now - start).max(0.0);
                let beta = self.decel.decay().unwrap_or(IOS_BOUNCE_DECAY);
                let cross = 1.0 + beta * s0 / v0;
                let t_cross = if s0 != 0.0 && v0 != 0.0 { -cross.ln() / beta } else { f64::NEG_INFINITY };
                if t_cross > 0.0 && t >= t_cross {
                    let v = v0 * (-(IOS_BOUNCE_DECAY + beta) * t_cross).exp();
                    self.pos = edge;
                    self.motion = if v.abs() > IOS_COAST_STOP && self.max > 0.0 {
                        self.coast(start + t_cross, v)
                    } else {
                        Motion::Idle
                    };
                } else {
                    let ea = (-IOS_BOUNCE_DECAY * t).exp();
                    let eb = (-beta * t).exp();
                    let s = ea * (s0 + (v0 / beta) * (1.0 - eb));
                    let v = -IOS_BOUNCE_DECAY * s + v0 * ea * eb;
                    if s.abs() < IOS_BOUNCE_REST && v.abs() < IOS_COAST_STOP {
                        self.pos = edge;
                        self.motion = Motion::Idle;
                    } else {
                        self.pos = edge + s;
                    }
                }
            }
            Motion::Ease { start, from, to } => {
                let p = ease((now - start) / EASE_DURATION);
                self.pos = from + (to - from) * p;
                if p >= 1.0 {
                    self.motion = Motion::Idle;
                }
            }
            _ => {}
        }
        self.motion.animating()
    }

    /// New bounds. A drag keeps its stretch, an idle axis left outside springs back from `now`
    /// (or clamps when there's no `now`), a coast re-aims at the new edge.
    #[inline(never)]
    fn resize(&mut self, viewport: f64, content: f64, now: Option<f64>) {
        self.viewport = viewport;
        self.max = (content - viewport).max(0.0);
        match self.motion {
            Motion::Idle => {
                let s = self.stretch();
                if s == 0.0 { return; }
                match now {
                    Some(now) if self.is_ios() => self.motion = Motion::Bounce { start: now, edge: self.edge_of(s), s0: s, v0: 0.0 },
                    Some(now) => self.motion = Motion::Spring { start: now, edge: self.edge_of(s), s0: s, a: 0.0 },
                    None => self.pos -= s,
                }
            }
            Motion::Drag => {
                let slope = if self.is_ios() { IOS_ELASTIC_SLOPE } else { ELASTIC_SLOPE };
                self.force = rebound_signed(self.stretch(), viewport, slope);
            }
            Motion::Coast { start, curve, from, .. } => {
                let room = if curve.dir() > 0.0 { self.max - from } else { from };
                self.motion = Motion::Coast { start, from, curve, edge_at: curve.time_to(room.max(0.0)) };
            }
            Motion::Bounce { start, s0, v0, .. } if IOS_PHYSICS => {
                self.motion = Motion::Bounce { start, edge: if s0 < 0.0 { 0.0 } else { self.max }, s0, v0 };
            }
            _ => {}
        }
    }
}

impl ScrollState {
    /// A scroll position at the top-left of `content` shown through `viewport`, both in points.
    pub fn new(viewport: Size, content: Size) -> ScrollState {
        ScrollState {
            axes: [Axis::new(viewport.w as f64, content.w as f64), Axis::new(viewport.h as f64, content.h as f64)],
            zoom: 1.0,
            content: [content.w as f64, content.h as f64],
            last_time: 0.0,
            needs_tick: false,
            released: false,
            momentum_ended: false,
            momentum_began: false,
            pinching: false,
            travel: [0.0; 2],
            lock: None,
            release_velocity: None,
            released_at: 0.0,
            caught: None,
        }
    }

    /// Whether this scroll is on a phone's physics, and so on UIScrollView's rubber band, bounce
    /// and stop threshold rather than AppKit's.
    fn is_ios(&self) -> bool {
        self.axes[0].is_ios()
    }

    /// Sets the curve coasts slow down on: AppKit's on a Mac, UIScrollView's on a phone. Only coasts
    /// that start after this use it; one already running keeps the curve it began on.
    pub(crate) fn set_deceleration(&mut self, decel: Deceleration) {
        debug_assert!(IOS_PHYSICS || decel == Deceleration::AppKit);
        for a in &mut self.axes {
            a.decel = decel;
        }
    }

    /// Whether either axis is coasting after a lift-off right now.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn coasting(&self) -> bool {
        self.axes.iter().any(|a| matches!(a.motion, Motion::Coast { .. }))
    }

    /// Stops a coast where it is, as a finger landing on it does, and says whether anything was
    /// coasting. Bounce springs and eased moves are left running: a stopped spring would leave the
    /// content outside its bounds with nothing pulling it back.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn stop_coast(&mut self) -> bool {
        let mut stopped = false;
        let mut caught = [0.0; 2];
        let mut at = f64::NEG_INFINITY;
        for (i, a) in self.axes.iter_mut().enumerate() {
            if let Motion::Coast { start, curve, .. } = a.motion {
                caught[i] = curve.dir() * curve.velocity((a.last_at - start).max(0.0));
                at = at.max(a.last_at);
                a.motion = Motion::Idle;
                a.velocity = 0.0;
                stopped = true;
            }
        }
        if stopped {
            self.caught = Some((at, caught));
            self.released = false;
            self.release_velocity = None;
            self.momentum_began = false;
            self.momentum_ended = false;
        }
        stopped
    }

    /// Whether a finger is dragging either axis right now: a phone keeps its display link running
    /// for the whole gesture, so it isn't paused and resumed once a frame.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn dragging(&self) -> bool {
        self.axes.iter().any(|a| matches!(a.motion, Motion::Drag))
    }

    /// Whether either axis is outside the content right now, past an edge the rubber band shows.
    pub fn is_stretched_y(&self) -> bool {
        self.axes[1].stretch() != 0.0
    }

    /// Whether anything at all is happening to the offset: a finger, a coast, a bounce, an ease.
    /// While it is, paint draws the offset as it is, sub-pixel, instead of rounding it to the screen.
    #[inline]
    pub fn is_moving(&self) -> bool {
        !self.idle() | (self.axes[0].pending != 0.0) | (self.axes[1].pending != 0.0)
    }

    #[inline]
    fn idle(&self) -> bool {
        matches!((&self.axes[0].motion, &self.axes[1].motion), (Motion::Idle, Motion::Idle))
    }

    /// The content's top-left as drawn, in on-screen points: like NSClipView's bounds origin
    /// times the zoom. Grows as you scroll down or right. Snap it to device pixels when drawing.
    #[inline]
    pub fn offset(&self) -> Point {
        Point { x: self.axes[0].pos as f32, y: self.axes[1].pos as f32 }
    }

    /// Updates the bounds without touching the offset: a pinch may leave it outside for now.
    fn update_limits(&mut self) {
        for (i, a) in self.axes.iter_mut().enumerate() {
            a.max = (self.content[i] * self.zoom - a.viewport).max(0.0);
        }
    }

    /// True while momentum, a bounce, or an animation is running and frames should keep coming.
    #[inline]
    pub fn animating(&self) -> bool {
        self.axes[0].motion.animating() | self.axes[1].motion.animating()
    }

    /// The viewport was resized (a live window resize, say): clamps immediately, like NSClipView.
    pub fn set_viewport(&mut self, viewport: Size) {
        let v = [viewport.w as f64, viewport.h as f64];
        for (i, a) in self.axes.iter_mut().enumerate() {
            if self.pinching {
                a.viewport = v[i];
            } else {
                a.resize(v[i], self.content[i] * self.zoom, None);
            }
        }
        if self.pinching {
            self.update_limits();
        }
    }

    /// The content changed size (unzoomed points). If the offset ends up past the new edge, it
    /// springs back from there at `now` instead of jumping.
    pub fn set_content(&mut self, content: Size, now: f64) {
        self.content = [content.w as f64, content.h as f64];
        if self.pinching {
            return self.update_limits();
        }
        for (i, a) in self.axes.iter_mut().enumerate() {
            a.resize(a.viewport, self.content[i] * self.zoom, Some(now));
        }
        self.needs_tick |= self.animating();
    }

    /// A scroll event as AppKit delivers it: scrollingDeltaX/Y in points (lines when not
    /// `precise`), the gesture phase and the momentum phase, stamped with the event's timestamp.
    /// `velocity` is the finger's exit velocity, in points per second and the same sign as `delta`,
    /// when the platform measured one at the lift (a phone does, in UIKit's own window); None
    /// leaves the release to the per-event average, which is all a trackpad gives.
    #[allow(clippy::too_many_arguments)]
    pub fn scroll_event(&mut self, time: f64, delta: Point, precise: bool, phase: Phase, momentum: Phase, velocity: Option<Point>) {
        let (mut dx, mut dy) = (-(delta.x as f64), -(delta.y as f64));
        if !precise || (phase == Phase::None && momentum == Phase::None) {
            let unit = if precise { 1.0 } else { LINE };
            for (a, d) in self.axes.iter_mut().zip([dx, dy]) {
                a.freeze();
                a.pos = (a.pos + d * unit).clamp(0.0, a.max);
            }
            return;
        }
        self.needs_tick = true;
        if self.is_ios() {
            if matches!(phase, Phase::MayBegin | Phase::Began) {
                self.travel = [0.0; 2];
                self.lock = None;
            }
            self.travel[0] += dx.abs();
            self.travel[1] += dy.abs();
            if self.lock.is_none() && self.travel[0] + self.travel[1] > 0.0 && self.travel[0].max(self.travel[1]) >= LOCK_RATIO * self.travel[0].min(self.travel[1]) {
                self.lock = Some(if self.travel[0] >= self.travel[1] { 0 } else { 1 });
            }
            match self.lock {
                Some(0) => dy = 0.0,
                Some(1) => dx = 0.0,
                _ => {}
            }
        } else if dy.abs() >= dx.abs() {
            dx = 0.0;
        } else {
            dy = 0.0;
        }
        match phase {
            Phase::MayBegin => {
                self.cancel_release();
                self.axes.iter_mut().for_each(Axis::freeze)
            }
            Phase::Began => {
                self.cancel_release();
                for a in &mut self.axes {
                    a.motion = Motion::Drag;
                    a.velocity = 0.0;
                    a.sampled = false;
                    a.first = true;
                    a.force = rebound_signed(a.stretch(), a.viewport, if a.is_ios() { IOS_ELASTIC_SLOPE } else { ELASTIC_SLOPE });
                }
                self.last_time = time;
                self.momentum_began = false;
                self.axes[0].pending = dx;
                self.axes[1].pending = dy;
            }
            Phase::Changed => {
                let dt = time - self.last_time;
                for (a, d) in self.axes.iter_mut().zip([dx, dy]) {
                    if !matches!(a.motion, Motion::Drag) {
                        continue;
                    }
                    if dt > 0.0 {
                        let v = d / dt;
                        a.velocity = if a.sampled { VELOCITY_WEIGHT * v + (1.0 - VELOCITY_WEIGHT) * a.velocity } else { v };
                        a.sampled = true;
                    }
                    a.pending += d;
                }
                if dt > 0.0 {
                    self.last_time = time;
                }
            }
            Phase::Ended | Phase::Cancelled => {
                self.released = true;
                self.released_at = time;
                self.release_velocity = velocity.map(|v| {
                    let mut v = [-(v.x as f64), -(v.y as f64)];
                    match self.lock {
                        Some(0) => v[1] = 0.0,
                        Some(1) => v[0] = 0.0,
                        _ => {}
                    }
                    v
                });
                self.lock = None;
            }
            Phase::None => {
                if momentum == Phase::Ended {
                    self.momentum_ended = true;
                }
                if matches!(momentum, Phase::Began | Phase::Changed) {
                    if momentum == Phase::Began {
                        self.momentum_began = true;
                    }
                    for a in &mut self.axes {
                        if momentum == Phase::Began {
                            a.fling_out();
                        }
                        if let Motion::Spring { s0, a: v, .. } = a.motion {
                            a.bounced = if s0 != 0.0 { s0.signum() } else { v.signum() };
                        }
                    }
                }
            }
        }
    }

    /// Advances to the display frame at `now` (the vsync timestamp, CACurrentMediaTime clock).
    /// Returns true while another frame is needed.
    #[inline]
    pub fn tick(&mut self, now: f64) -> bool {
        if !self.needs_tick { return false; }
        self.needs_tick = self.advance(now, now);
        self.needs_tick
    }

    /// Applies what arrived since the last tick at `start` and evaluates animations at `at`.
    /// `at` may lie ahead of `start`, as AppKit at 60 Hz evaluates one 120 Hz frame ahead.
    #[inline(never)]
    fn advance(&mut self, start: f64, at: f64) -> bool {
        if self.released { self.apply_release(start); }
        let momentum_ended = std::mem::take(&mut self.momentum_ended);
        let mut animating = false;
        for a in &mut self.axes {
            match a.motion {
                Motion::Idle => {}
                Motion::Drag => {
                    let d = std::mem::take(&mut a.pending);
                    if d != 0.0 { a.drag(d); }
                }
                _ => animating |= a.advance(at, momentum_ended),
            }
        }
        animating
    }

    #[inline(never)]
    fn apply_release(&mut self, start: f64) {
        self.released = false;
        let measured = self.release_velocity.take();
        let lifted = self.released_at;
        let caught = self.caught.take();
        for (i, a) in self.axes.iter_mut().enumerate() {
            match a.motion {
                Motion::Drag => {
                    let v = match measured {
                        Some(v) => boost(v[i], i, caught, lifted),
                        None if a.sampled => a.velocity,
                        None => 0.0,
                    };
                    let at = if measured.is_some() { lifted } else { start };
                    a.release(at, v);
                    if self.momentum_began {
                        a.fling_out();
                    }
                }
                Motion::Idle if a.stretch() != 0.0 => a.release(start, 0.0),
                _ => {}
            }
        }
    }

    /// A touch landed before the tick that would have applied the last lift: that lift starts no
    /// coast, and its unapplied travel is dropped, as at any lift.
    fn cancel_release(&mut self) {
        if !std::mem::take(&mut self.released) { return; }
        self.release_velocity = None;
        for a in &mut self.axes {
            if matches!(a.motion, Motion::Drag) {
                a.motion = Motion::Idle;
                a.pending = 0.0;
            }
        }
    }

    /// Scrolls so `offset` (on-screen points, clamped to the content) is at the top-left,
    /// easing there over 0.25 s from `now` when `animated`.
    pub fn scroll_to(&mut self, offset: Point, animated: bool, now: f64) {
        for (a, to) in self.axes.iter_mut().zip([offset.x as f64, offset.y as f64]) {
            let to = to.clamp(0.0, a.max);
            if matches!(a.motion, Motion::Idle) && a.pos.to_bits() == to.to_bits() { continue; }
            a.force = 0.0;
            a.pending = 0.0;
            if animated && to != a.pos {
                self.needs_tick = true;
                a.motion = Motion::Ease { start: now, from: a.pos, to };
            } else {
                a.pos = to;
                a.motion = Motion::Idle;
            }
        }
    }
}

/// Rubber band: on-screen stretch for finger travel `force` (>= 0) past the edge.
fn elastic(force: f64, extent: f64, slope: f64) -> f64 {
    let s = slope * force;
    s / (1.0 + s / extent.max(1.0))
}

/// Inverse of `elastic`, signed: the finger travel that produces `stretch`.
#[inline(never)]
fn rebound_signed(stretch: f64, extent: f64, slope: f64) -> f64 {
    let dim = extent.max(1.0);
    let s = stretch.abs().min(dim * 0.99);
    stretch.signum() * s * dim / (slope * (dim - s).max(0.5))
}

/// A flick off a coast it just stopped, going the same way and fast, keeps the speed of the coast
/// it caught: two flicks in a row throw the list further than either alone, as UIScrollView's do.
#[inline(never)]
fn boost(new_v: f64, axis: usize, caught: Option<(f64, [f64; 2])>, at: f64) -> f64 {
    let Some((when, caught)) = caught else { return new_v };
    let caught = caught[axis];
    let same_way = new_v != 0.0 && caught.signum() == new_v.signum();
    if at - when <= CATCH_WINDOW && same_way && new_v.abs() >= CATCH_MIN_NEW && caught.abs() >= CATCH_MIN_CAUGHT {
        new_v + CATCH_BOOST * caught
    } else {
        new_v
    }
}

/// Compile the lift velocity just once, not once per display tick. The signed
/// coefficient is AppKit's cube root of speed, or UIScrollView's speed when
/// `decay` is positive. Keep the same two words as speed and direction.
#[derive(Clone, Copy, Debug)]
struct Coast {
    initial: f64,
    decay: f64,
}

impl Coast {
    fn new(decel: Deceleration, velocity: f64) -> Self {
        match decel.decay() {
            Some(decay) => Self { initial: velocity, decay },
            None => Self { initial: velocity.abs().cbrt().copysign(velocity), decay: 0.0 },
        }
    }

    fn dir(self) -> f64 {
        self.initial.signum()
    }

    /// Distance coasted `t` seconds after lift-off.
    fn distance(self, t: f64) -> f64 {
        let a = self.initial.abs();
        if IOS_PHYSICS && self.decay > 0.0 {
            return a / self.decay * (1.0 - (-self.decay * t.max(0.0)).exp());
        }
        let t = t.clamp(0.0, a / COAST_K);
        let r = a - COAST_K * t;
        (a * a * a * a - r * r * r * r) / (4.0 * COAST_K)
    }

    fn velocity(self, t: f64) -> f64 {
        let a = self.initial.abs();
        if IOS_PHYSICS && self.decay > 0.0 {
            return a * (-self.decay * t.max(0.0)).exp();
        }
        let r = a - COAST_K * t;
        if r > 0.0 { r * r * r } else { 0.0 }
    }

    /// Seconds until the coast has covered `distance`, or infinity if it stops short.
    #[inline(never)]
    fn time_to(self, distance: f64) -> f64 {
        let a = self.initial.abs();
        if IOS_PHYSICS && self.decay > 0.0 {
            let share = distance * self.decay / a;
            return if !(0.0..1.0).contains(&share) { f64::INFINITY } else { -(1.0 - share).ln() / self.decay };
        }
        let rest = a * a * a * a - 4.0 * COAST_K * distance;
        if rest <= 0.0 { f64::INFINITY } else { (a - rest.sqrt().sqrt()) / COAST_K }
    }

    /// Until the cubic reaches zero or the exponential slows to UIScrollView's stop threshold.
    fn duration(self) -> f64 {
        let a = self.initial.abs();
        if IOS_PHYSICS && self.decay > 0.0 {
            return if a <= IOS_COAST_STOP { 0.0 } else { (a / IOS_COAST_STOP).ln() / self.decay };
        }
        a / COAST_K
    }
}

/// Core Animation's default timing curve, cubic-bezier(0.25, 0.1, 0.25, 1.0), at progress `x`.
fn ease(x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let bez = |p1: f64, p2: f64, s: f64| 3.0 * (1.0 - s) * (1.0 - s) * s * p1 + 3.0 * (1.0 - s) * s * s * p2 + s * s * s;
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..32 {
        let s = 0.5 * (lo + hi);
        if bez(0.25, 0.25, s) < x {
            lo = s;
        } else {
            hi = s;
        }
    }
    bez(0.1, 1.0, 0.5 * (lo + hi))
}
