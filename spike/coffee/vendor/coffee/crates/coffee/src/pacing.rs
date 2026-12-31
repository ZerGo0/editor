//! When a window draws: inside input events where it can, and at display ticks otherwise. One frame
//! a refresh, from whichever comes first.
//!
//! A frame reaches the glass two refreshes after the start of the refresh it was drawn in, whenever
//! in that refresh it was drawn, so a frame drawn at the tick waits longest.

/// A window's drawing history, in `CACurrentMediaTime` seconds.
#[derive(Default)]
pub(crate) struct Pacing {
    last_frame: f64,
    /// The start of the refresh that frame took, by the display link's grid. Whole refreshes apart
    /// or equal, so comparing them needs no tolerance for a tick's time sitting a hair off the grid.
    last_refresh: f64,
    /// When input last wanted a frame, drawn or not.
    last_input: f64,
    /// How far apart input is coming: the longer of the last two gaps, since one event can draw twice
    /// and a stall hands over a queue at once. The gap before last counts for a refresh at most, so a
    /// pause doesn't hide the stream that follows it.
    interval: f64,
    /// The last gap on its own.
    gap: f64,
    /// The usual gap: a running mean of a stream's, from its first.
    mean: f64,
    /// The stream's last 32 arrivals, a ring. Its span over 31 gaps tells a 120 Hz wheel from a
    /// 125 Hz one through burst jitter that a running mean or a shorter window can't.
    times: [f64; 32],
    /// Where the next arrival goes.
    times_at: u8,
    /// How many arrivals the ring holds, up to 32.
    times_len: u8,
    /// Timer/channel requests are independent of the display clock. Count their gaps once per
    /// request, not once per tick while the request waits for its phase.
    #[cfg(target_os = "macos")]
    last_request: f64,
    #[cfg(target_os = "macos")]
    request_gap: f64,
    #[cfg(target_os = "macos")]
    request_mean: f64,
    #[cfg(target_os = "macos")]
    half_rate: u8,
    /// Draws the event a tick stood aside from if the next doesn't come. A frame cancels it.
    pub overdue: Option<crate::sys::MainTimer>,
    /// That was within a refresh and a half, so each refresh's frame is the next event's to draw.
    pub stream: bool,
    /// Something is animating, which draws at the ticks whatever input does.
    pub moving: bool,
    /// The last frame changed nothing, so nothing of it was presented.
    pub blank: bool,
}

impl Pacing {
    /// Whether a frame at `now` follows the last one within a refresh and a half: the window is
    /// drawing every refresh, as an animation, a scroll or a drag does.
    pub fn back_to_back(&self, now: f64, period: f64) -> bool {
        self.last_frame > 0.0 && now - self.last_frame < 1.5 * period
    }

    /// A new request arrived, rather than another change to a frame already wanted.
    #[cfg(target_os = "macos")]
    pub fn note_request(&mut self, now: f64) {
        let dt = now - self.last_request;
        self.last_request = now;
        if dt > 0.0 {
            self.request_gap = dt;
        }
    }

    /// A frame is being drawn. Returns the time to draw it for: a display link's time is its last
    /// vsync's, which can be before a frame drawn in an event.
    pub fn drew(&mut self, now: f64) -> f64 {
        self.overdue = None;
        self.blank = false;
        self.last_frame = now.max(self.last_frame);
        self.last_frame
    }

    /// Input is drawing a frame at `now`, in the refresh that began at `began`, whatever else has.
    pub fn input_drawing(&mut self, now: f64, began: Option<f64>, period: f64) {
        self.note_input(now, period);
        self.last_refresh = began.unwrap_or(self.last_refresh);
    }

    fn note_input(&mut self, now: f64, period: f64) {
        let since = now - self.last_input;
        let continuing = self.last_input > 0.0 && since > 0.0 && since < 2.5 * period;
        if !continuing {
            self.times[0] = now;
            self.times_len = 1;
            self.times_at = 1;
        } else {
            self.times[self.times_at as usize] = now;
            self.times_at = (self.times_at + 1) & 31;
            if self.times_len < 32 {
                self.times_len += 1;
            }
        }
        self.interval = since.max(self.gap.min(period));
        if since < 2.5 * period {
            self.mean = if self.gap < 2.5 * period { self.mean + (since - self.mean) / 8.0 } else { since };
        }
        self.gap = since;
        self.stream = since < 1.5 * period;
        self.last_input = now;
        #[cfg(target_os = "macos")]
        { self.half_rate = 0; }
    }

    /// Whether the stream comes at the display's rate rather than faster. Over 31 gaps the span tells
    /// a 125 Hz wheel from a 120 Hz one even with jitter. Shorter streams use the span or the mean.
    fn display_matched(&self, period: f64) -> bool {
        if self.times_len == 32 {
            let span = self.last_input - self.times[self.times_at as usize];
            span >= 31.0 * 0.975 * period
        } else if self.times_len >= 9 {
            let span = self.last_input - self.times[0];
            span >= (self.times_len - 1) as f64 * 0.980 * period
        } else {
            self.mean >= 0.980 * period
        }
    }

    /// Neither a frame on the display link's grid nor a draw without a tick took this refresh.
    fn free_refresh(&self, began: f64, period: f64) -> bool {
        self.last_frame < began && self.last_refresh + period / 2.0 < began
    }

    /// Input wants a frame at `now`. A free refresh can take it even if the previous one drew late.
    /// A lone event can also follow a frame a tick drew for something else, but only half a refresh
    /// later. Before the display link's first tick there's no grid to wait for.
    pub fn input(&mut self, now: f64, began: Option<f64>, period: f64) -> bool {
        self.note_input(now, period);
        let Some(began) = began else { return true };
        let lone = !self.stream && !self.moving;
        let draws = (self.free_refresh(began, period) && now - self.last_frame >= period / 4.0)
            || (lone && now - self.last_frame >= period / 2.0);
        if draws {
            self.last_refresh = began;
        }
        draws
    }

    /// A mouse button was released. It also draws when the last frame was blank, as a press that
    /// changes nothing leaves: that frame showed nothing, so waiting for the tick only delays the
    /// click. Only a release, as every move of a 1000 Hz mouse over nothing would otherwise paint.
    pub fn release(&mut self, now: f64, began: Option<f64>, period: f64) -> bool {
        let draws = self.input(now, began, period) || (self.blank && !self.moving);
        if draws {
            self.last_refresh = began.unwrap_or(self.last_refresh);
        }
        draws
    }

    /// A committed edit can take a known free refresh even if the previous frame drew late. A lone one
    /// draws at once, even in a refresh a tick has already drawn in: a tick's frame is stamped with its
    /// refresh's start, so the half-refresh rule would hold an early key for the next refresh.
    #[cfg(target_os = "macos")]
    pub fn edit(&mut self, now: f64, began: Option<f64>, period: f64) -> bool {
        let draws = self.input(now, began, period)
            || !self.stream
            || (began.is_some_and(|start| self.last_refresh + period / 2.0 < start) && now - self.last_frame >= period / 4.0);
        if draws {
            self.last_refresh = began.unwrap_or(self.last_refresh);
        }
        draws
    }

    /// The display link ticked for the refresh that began at `now`, with a frame wanted. True if it
    /// should draw here. An event drew in this refresh already; or at the rate input is coming the
    /// next event lands before the next tick, so it draws this fresher, and drawing it here would
    /// only leave that event waiting for a tick in turn; or it would follow the last frame by
    /// less than a quarter refresh, and could replace it before it's shown. Input is overdue a
    /// quarter of its interval after
    /// the event was due, so input that stops draws at the first tick after that, if `overdue_at` hasn't.
    pub fn tick_draws(&mut self, now: f64, period: f64) -> bool {
        if !self.free_refresh(now, period) {
            return false;
        }
        if !self.moving {
            let waiting = self.last_input > self.last_frame;
            if now - self.last_frame < period / 4.0 {
                return false;
            }
            if self.interval < 2.5 * period {
                let due = self.interval - (now - self.last_input);
                let room = if !waiting {
                    period
                } else if self.display_matched(period) {
                    if self.last_frame > self.last_refresh { 0.0 } else { 0.375 * period }
                } else {
                    0.875 * period
                };
                if due < room && due > -self.interval.min(period) / 4.0 {
                    return false;
                }
            }
        }
        #[cfg(target_os = "macos")]
        if !self.moving && !self.stream && self.last_input < self.last_frame && period > 0.0 && period < 0.011 {
            let gap = std::mem::take(&mut self.request_gap);
            if gap > 0.0 {
                if gap >= 1.65 * period && gap <= 2.35 * period {
                    self.half_rate = (self.half_rate + 1).min(8);
                    self.request_mean += (gap - self.request_mean) / self.half_rate as f64;
                } else {
                    self.half_rate = 0;
                }
            }
            if self.half_rate >= 3 && now - self.last_refresh < 1.5 * period {
                return false;
            }
        } else {
            self.half_rate = 0;
        }
        self.last_refresh = now;
        true
    }

    /// A tick that began its refresh at `now` has just stood aside with an event waiting. When to
    /// draw that event if the next doesn't come: once a gap half again the usual one has gone by, when
    /// it's more likely the last than late, and in this refresh either way. Waiting for the next tick
    /// instead would show a 125 Hz wheel's last event late, and leave a 62.5 Hz one a refresh with no frame.
    pub fn overdue_at(&self, now: f64, period: f64) -> Option<f64> {
        (self.last_input > self.last_frame && self.free_refresh(now, period)).then(|| {
            (self.last_input + 1.5 * self.mean).max(self.last_frame + period / 4.0).min(now + 0.875 * period)
        })
    }

    /// `overdue_at`'s time has come, in the refresh that began at `began`. True if an event is still
    /// waiting and this refresh can take its frame.
    pub fn overdue_draws(&mut self, now: f64, began: Option<f64>, period: f64) -> bool {
        let Some(began) = began else { return false };
        let draws = self.last_input > self.last_frame && self.free_refresh(began, period) && now >= self.last_frame + period / 4.0;
        if draws {
            self.last_refresh = began;
        }
        draws
    }
}
