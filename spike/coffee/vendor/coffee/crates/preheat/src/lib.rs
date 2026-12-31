//! Says which target is likely to be clicked next, early enough to load it first.
//!
//! The caller passes in pointer samples, target boxes and the time, and each call returns the
//! loads to start and cancel. Mark only targets whose load just reads: never play, buy, delete,
//! mark as read, sign out, or any request with an effect.

mod predict;

use predict::Trail;

const ACTIVE: usize = 8;
const RECENT: usize = 64;
const MINUTE_MS: f64 = 60_000.0;
const FOCUS_CONFIDENCE: f64 = 0.5;

/// A target's box, as much of it as is visible, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    /// The caller's name for it, unique among the targets.
    pub id: u64,
    /// The left edge.
    pub x: f64,
    /// The top edge.
    pub y: f64,
    /// The width.
    pub w: f64,
    /// The height.
    pub h: f64,
}

impl Target {
    fn holds(&self, x: f64, y: f64) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    fn is_finite(&self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.w.is_finite() && self.h.is_finite()
    }
}

/// A load for the caller to start or stop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    /// Start loading a target.
    Start {
        /// The target to load.
        id: u64,
        /// How likely it is: its share of the prediction, 0.5 for focus, 1 for a press.
        confidence: f64,
    },
    /// Stop a load that hasn't finished.
    Cancel {
        /// The target to stop loading.
        id: u64,
    },
}

/// What the caller knows about the device right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Conditions {
    /// The user asked to save data, so nothing starts loading.
    pub save_data: bool,
    /// Low power, or a metered or slow network: starting takes more confidence, one at a time.
    pub constrained: bool,
}

/// The constants of the prediction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    /// How far back velocity is fitted, and the gap between samples that starts a new movement.
    pub window_ms: f64,
    /// How far ahead a movement is expected to end, as time at its present speed.
    pub tau_base_ms: f64,
    /// How much further ahead, as time, while it is still at its peak speed.
    pub tau_speed_ms: f64,
    /// The spread along the direction of travel at rest, in points.
    pub along_base: f64,
    /// How much the spread along grows with each point of reach.
    pub along_reach: f64,
    /// The spread across the direction of travel at rest, in points.
    pub across_base: f64,
    /// How much the spread across grows with each point of reach.
    pub across_reach: f64,
    /// Mass of the wide tail when braking to a stop; zero disables the tail.
    pub tail: f64,
    /// The share a target needs to start loading.
    pub start_at: f64,
    /// The share under which a predicted load is cancelled.
    pub cancel_at: f64,
    /// The share a target needs to start loading when constrained.
    pub constrained_start_at: f64,
    /// How long after targets last moved before anything predicted starts.
    pub settle_ms: f64,
    /// How long focus rests on a target before it starts loading.
    pub focus_ms: f64,
    /// Loads at once, from 1 to 8; a press may go over it, up to 8.
    pub at_once: usize,
    /// Predicted and focus starts allowed in any minute, at most 64.
    pub per_minute: usize,
    /// How long after a finished load started before the same target starts again.
    pub again_after_ms: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self::at_waste(3.0)
    }
}

impl Config {
    /// Constants aimed at about this many wrong loads per click; a guide, not a bound.
    #[doc(hidden)]
    pub fn at_waste(wrong_per_click: f64) -> Config {
        let points = if wrong_per_click < 0.75 {
            94.0
        } else if wrong_per_click < 1.5 {
            80.0
        } else if wrong_per_click < 2.5 {
            52.0
        } else {
            44.0
        };
        Config {
            window_ms: 80.0,
            tau_base_ms: 72.0,
            tau_speed_ms: 75.0,
            along_base: 12.0,
            along_reach: 0.4,
            across_base: 10.0,
            across_reach: 0.15,
            tail: 0.25,
            start_at: points / 128.0,
            cancel_at: 9.0 / 128.0,
            constrained_start_at: points.max(74.0) / 128.0,
            settle_ms: 120.0,
            focus_ms: 150.0,
            at_once: 2,
            per_minute: 48,
            again_after_ms: 5000.0,
        }
    }
}

/// Where the movement is expected to end, as a normal spread.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aimed {
    /// The centre.
    pub x: f64,
    /// The centre.
    pub y: f64,
    /// The unit direction of travel.
    pub ux: f64,
    /// The unit direction of travel.
    pub uy: f64,
    /// The standard deviation along the direction of travel.
    pub along: f64,
    /// The standard deviation across it.
    pub across: f64,
}

/// The predictor's state as plain data, for drawing it. Filled by [`Preheat::scene`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    /// The time the scene was taken.
    pub now_ms: f64,
    /// The pointer samples of the latest movement, oldest first, as `(t, x, y)`.
    pub trail: Vec<(f64, f64, f64)>,
    /// Where that movement is expected to end; `None` with no movement.
    pub aim: Option<Aimed>,
    /// The targets, back to front, each with the share last computed for it.
    pub targets: Vec<(Target, f64)>,
}

#[derive(Clone, Copy, PartialEq)]
enum By {
    Pointer,
    Focus,
    Press,
}

#[derive(Clone, Copy)]
struct Load {
    id: u64,
    by: By,
    started: f64,
}

/// Watches the pointer and says which loads to start and cancel.
pub struct Preheat {
    config: Config,
    conditions: Conditions,
    trail: Trail,
    speed: f64,
    targets: Vec<Target>,
    scores: Vec<f64>,
    habit: Vec<(u64, f64)>,
    factors: Vec<f64>,
    active: [Load; ACTIVE],
    loads: usize,
    starts: [f64; RECENT],
    next_start: usize,
    done: [(u64, f64); RECENT],
    next_done: usize,
    settle: Option<f64>,
    focus: Option<u64>,
    focus_due: Option<f64>,
    changes: Vec<Change>,
}

impl Preheat {
    /// Make a predictor with these constants.
    pub fn new(mut config: Config) -> Self {
        config.at_once = config.at_once.clamp(1, ACTIVE);
        config.per_minute = config.per_minute.min(RECENT);
        Preheat {
            config,
            conditions: Conditions::default(),
            trail: Trail::new(),
            speed: 0.0,
            targets: Vec::new(),
            scores: Vec::new(),
            habit: Vec::new(),
            factors: Vec::new(),
            active: [Load { id: 0, by: By::Pointer, started: 0.0 }; ACTIVE],
            loads: 0,
            starts: [f64::NEG_INFINITY; RECENT],
            next_start: 0,
            done: [(0, f64::NEG_INFINITY); RECENT],
            next_done: 0,
            settle: None,
            focus: None,
            focus_due: None,
            changes: Vec::with_capacity(ACTIVE + 1),
        }
    }

    /// Replace the target boxes, listed back to front, after layout or scrolling changed them.
    pub fn set_targets(&mut self, t: f64, targets: &[Target]) -> &[Change] {
        self.changes.clear();
        if t.is_finite() {
            if self.moved(targets) {
                self.settle = Some(t + self.config.settle_ms);
            }
            self.expire(t);
            self.targets.clear();
            self.targets.extend(targets.iter().copied().filter(Target::is_finite));
            self.weigh();
            self.scores.clear();
            self.scores.resize(self.targets.len(), 0.0);
            self.rescore(t);
            self.cancel_fallen();
            self.start_best(t);
        }
        &self.changes
    }

    /// Take a pointer position.
    pub fn pointer(&mut self, t: f64, x: f64, y: f64) -> &[Change] {
        self.changes.clear();
        if self.trail.push(t, x, y, self.config.window_ms) {
            self.expire(t);
            self.rescore(t);
            self.cancel_fallen();
            self.start_best(t);
        }
        &self.changes
    }

    /// Note that the pointer left, which cancels every load but a pressed one.
    pub fn leave(&mut self, t: f64) -> &[Change] {
        self.changes.clear();
        if t.is_finite() {
            self.expire(t);
            self.trail.clear();
            self.speed = 0.0;
            self.scores.fill(0.0);
            let mut i = 0;
            while i < self.loads {
                if self.active[i].by == By::Press {
                    i += 1;
                } else {
                    self.cancel(i);
                }
            }
        }
        &self.changes
    }

    /// Take a press, which starts the target under it at once if it isn't loaded and data may be used.
    pub fn press(&mut self, t: f64, x: f64, y: f64) -> &[Change] {
        self.changes.clear();
        if !self.trail.push(t, x, y, self.config.window_ms) {
            return &self.changes;
        }
        self.expire(t);
        let Some(id) = self.targets.iter().rev().find(|b| b.holds(x, y)).map(|b| b.id) else {
            return &self.changes;
        };
        if let Some(load) = self.active[..self.loads].iter_mut().find(|l| l.id == id) {
            load.by = By::Press;
        } else if !self.conditions.save_data && !self.just_loaded(t, id) {
            if self.loads == ACTIVE {
                match self.active.iter().position(|l| l.by != By::Press) {
                    Some(oldest) => self.cancel(oldest),
                    None => return &self.changes,
                }
            }
            self.start(t, id, By::Press, 1.0);
        }
        &self.changes
    }

    /// Say which target has keyboard focus, if any.
    pub fn focus(&mut self, t: f64, id: Option<u64>) -> &[Change] {
        self.changes.clear();
        if !t.is_finite() || id == self.focus {
            return &self.changes;
        }
        self.expire(t);
        self.focus = id;
        self.focus_due = id.map(|_| t + self.config.focus_ms);
        if let Some(i) = self.active[..self.loads].iter().position(|l| l.by == By::Focus) {
            if self.score(self.active[i].id) >= self.config.cancel_at {
                self.active[i].by = By::Pointer;
            } else {
                self.cancel(i);
            }
        }
        &self.changes
    }

    /// Do what has come due by now; call it at the time `wake_at` gives.
    pub fn wake(&mut self, t: f64) -> &[Change] {
        self.changes.clear();
        if !t.is_finite() || !self.wake_at().is_some_and(|due| t >= due) {
            return &self.changes;
        }
        self.expire(t);
        self.rescore(t);
        self.cancel_fallen();
        let focused = self.focus_due.is_some_and(|due| t >= due) && self.start_focus(t);
        if !focused {
            self.start_best(t);
        }
        &self.changes
    }

    /// Say that a load ended, well or not; don't call it for one you were told to cancel.
    pub fn finished(&mut self, _t: f64, id: u64) {
        if let Some(i) = self.active[..self.loads].iter().position(|l| l.id == id) {
            let load = self.remove(i);
            self.done[self.next_done] = (id, load.started);
            self.next_done = (self.next_done + 1) % RECENT;
        }
    }

    /// Say whether to save data or go easy.
    pub fn set_conditions(&mut self, conditions: Conditions) {
        self.conditions = conditions;
    }

    /// Say how much more often than an average target each one is chosen, from what the app has
    /// learned on this device: 1 is average, 4 is four times as often. A target not listed, or
    /// with a weight that isn't finite and above 0, counts as 1. This replaces the last list, and
    /// an empty one turns it off. It takes effect at the next event.
    pub fn set_habit(&mut self, weights: &[(u64, f64)]) {
        self.habit.clear();
        for &(id, weight) in weights {
            if weight.is_finite() && weight > 0.0 {
                self.habit.push((id, weight.sqrt().sqrt()));
            }
        }
        self.weigh();
    }

    /// When to call `wake` if no event comes first; `None` means there is nothing to wait for.
    pub fn wake_at(&self) -> Option<f64> {
        let newest = self.trail.newest();
        let rest = newest.filter(|_| self.speed > 0.0).map(|s| s.t + self.config.window_ms);
        let settle = newest.and(self.settle);
        [rest, settle, self.focus_due].into_iter().flatten().reduce(f64::min)
    }

    /// The share last computed for a target, from 0 to 1.
    pub fn score(&self, id: u64) -> f64 {
        self.index(id).map_or(0.0, |k| self.scores[k])
    }

    /// Copy what the predictor holds at time `t` into `out`, reusing its space. It changes
    /// nothing and scores nothing: the shares are the ones the last event computed.
    pub fn scene(&self, t: f64, out: &mut Scene) {
        out.now_ms = t;
        out.trail.clear();
        out.trail.extend(self.trail.samples().iter().map(|s| (s.t, s.x, s.y)));
        out.aim = self.trail.aim(t, &self.config).map(|a| Aimed {
            x: a.x,
            y: a.y,
            ux: a.ux,
            uy: a.uy,
            along: a.along,
            across: a.across,
        });
        out.targets.clear();
        out.targets.extend(self.targets.iter().copied().zip(self.scores.iter().copied()));
    }

    fn index(&self, id: u64) -> Option<usize> {
        self.targets.iter().rposition(|b| b.id == id)
    }

    fn moved(&self, new: &[Target]) -> bool {
        let old = &self.targets;
        let mut at = 0;
        new.iter().filter(|b| b.is_finite()).any(|b| {
            let found = (at..old.len()).chain(0..at).find(|&k| old[k].id == b.id);
            found.is_some_and(|k| {
                at = k + 1;
                old[k].x != b.x || old[k].y != b.y
            })
        })
    }

    fn expire(&mut self, t: f64) {
        if self.settle.is_some_and(|end| t >= end) {
            self.settle = None;
        }
    }

    fn weigh(&mut self) {
        self.factors.clear();
        if self.habit.is_empty() {
            return;
        }
        for target in &self.targets {
            let factor = self
                .habit
                .iter()
                .rev()
                .find(|&&(id, _)| id == target.id)
                .map_or(1.0, |&(_, factor)| factor);
            self.factors.push(factor);
        }
    }

    fn rescore(&mut self, t: f64) {
        match self.trail.aim(t, &self.config) {
            Some(aim) => {
                self.speed = aim.speed;
                predict::share(&aim, &self.targets, &mut self.scores);
                if !self.factors.is_empty() {
                    let mut below = 1.0;
                    for (&score, &factor) in self.scores.iter().zip(&self.factors) {
                        below += score * (factor - 1.0);
                    }
                    if below > 0.0 {
                        for (score, &factor) in self.scores.iter_mut().zip(&self.factors) {
                            *score = *score * factor / below;
                        }
                    }
                }
            }
            None => {
                self.speed = 0.0;
                self.scores.fill(0.0);
            }
        }
    }

    fn cancel_fallen(&mut self) {
        let mut i = 0;
        while i < self.loads {
            let load = self.active[i];
            let keep = load.by == By::Press
                || self.index(load.id).is_some_and(|k| {
                    load.by == By::Focus || self.scores[k] >= self.config.cancel_at
                });
            if keep {
                i += 1;
            } else {
                self.cancel(i);
            }
        }
    }

    fn start_best(&mut self, t: f64) {
        let mut best: Option<(u64, f64)> = None;
        for (target, &score) in self.targets.iter().zip(&self.scores) {
            let active = self.active[..self.loads].iter().any(|l| l.id == target.id);
            if !active && best.is_none_or(|(_, most)| score >= most) {
                best = Some((target.id, score));
            }
        }
        let needed = if self.conditions.constrained {
            self.config.constrained_start_at
        } else {
            self.config.start_at
        };
        if let Some((id, score)) = best
            && score >= needed
            && self.settle.is_none()
            && self.within_limits(t, id)
        {
            self.start(t, id, By::Pointer, score);
        }
    }

    fn start_focus(&mut self, t: f64) -> bool {
        self.focus_due = None;
        let Some(id) = self.focus else { return false };
        let unsure =
            self.conditions.constrained && FOCUS_CONFIDENCE < self.config.constrained_start_at;
        let active = self.active[..self.loads].iter().any(|l| l.id == id);
        if unsure || active || self.index(id).is_none() || !self.within_limits(t, id) {
            return false;
        }
        if self.settle.is_some() {
            self.focus_due = self.settle;
            return false;
        }
        self.start(t, id, By::Focus, FOCUS_CONFIDENCE);
        true
    }

    fn just_loaded(&self, t: f64, id: u64) -> bool {
        self.done.iter().any(|&(i, s)| i == id && t - s < self.config.again_after_ms)
    }

    fn within_limits(&self, t: f64, id: u64) -> bool {
        let at_once = if self.conditions.constrained { 1 } else { self.config.at_once };
        let this_minute = self.starts.iter().filter(|&&s| t - s < MINUTE_MS).count();
        !self.conditions.save_data
            && self.loads < at_once
            && this_minute < self.config.per_minute
            && !self.just_loaded(t, id)
    }

    fn start(&mut self, t: f64, id: u64, by: By, confidence: f64) {
        self.active[self.loads] = Load { id, by, started: t };
        self.loads += 1;
        if by != By::Press {
            self.starts[self.next_start] = t;
            self.next_start = (self.next_start + 1) % RECENT;
        }
        self.changes.push(Change::Start { id, confidence });
    }

    fn cancel(&mut self, i: usize) {
        let load = self.remove(i);
        self.changes.push(Change::Cancel { id: load.id });
    }

    fn remove(&mut self, i: usize) -> Load {
        let load = self.active[i];
        self.active.copy_within(i + 1..self.loads, i);
        self.loads -= 1;
        load
    }
}
