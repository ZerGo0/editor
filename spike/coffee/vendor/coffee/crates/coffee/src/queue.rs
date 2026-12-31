//! When a window sits out a refresh, so its frames stop queuing ahead of the glass.
//!
//! The window server takes one presented frame at each refresh's boundary, the oldest waiting. Two
//! presents between two boundaries leave one queued behind the other, and while a frame comes every
//! refresh the queue never clears, so every frame reaches the compositor a refresh later than it has
//! to, with no wait anywhere to show it. When a frame also asks for a drawable before one is free, it
//! waits out the refresh, and so does every frame after it.
//!
//! Which drawable a frame gets shows it. Once the boundary has given a drawable back, a frame gets the
//! one its last frame but one used, unless a frame is queued, when it gets the third. Two frames in a
//! row doing that, a plain frame that waited for its drawable, or one that ran past its refresh, make
//! the window sit out the next refresh. That leaves no gap on the glass, since the frame still queued
//! fills that boundary.

/// How many frames in a row, each asked for once the boundary's drawable is back, take a third
/// drawable before it counts.
const RUN: u8 = 2;
/// How long after its refresh began a frame has to ask for its drawable to count in a run, in seconds.
pub(crate) const RELEASED: f64 = 0.0025;
/// A run acts at most once in this long, in seconds, for a display whose healthy frames turn over
/// three drawables.
const QUIET: f64 = 0.5;
/// A plain frame that waited this long for its drawable, in ms, found none free.
const WAITED_MS: f64 = 1.0;

/// How full a window's queue of presented frames looks, and how long it holds its frames back.
#[derive(Default)]
pub(crate) struct FrameQueue {
    /// No tick or event draws before this, in `CACurrentMediaTime` seconds.
    hold_until: f64,
    /// The drawables its last two frames took, newest first. 0 until there are two.
    last: [usize; 2],
    /// Frames in a row, each asked for once the boundary's drawable was back, that took a third drawable.
    run: u8,
    /// When a run last acted.
    run_at: f64,
}

impl FrameQueue {
    /// Whether a frame a tick or an event wants at `now` waits instead.
    pub fn holding(&self, now: f64) -> bool {
        now < self.hold_until
    }

    /// A plain frame took `drawable` after waiting `wait_ms`, and finished at `ended`. `well_into`
    /// says it asked `RELEASED` or more after its refresh began. True if the queue is full.
    pub fn plain(&mut self, drawable: usize, wait_ms: f64, well_into: bool, ended: f64) -> bool {
        let third = self.last[1] != 0 && drawable != self.last[0] && drawable != self.last[1] && self.last[0] != self.last[1];
        self.last = [drawable, self.last[0]];
        if well_into {
            self.run = if third { self.run.saturating_add(1) } else { 0 };
        }
        let mut full = wait_ms > WAITED_MS;
        if self.run >= RUN {
            self.run = 0;
            if ended - self.run_at >= QUIET {
                full = true;
                self.run_at = ended;
            }
        }
        full
    }

    /// A frame in a transaction took `drawable`. It keeps it until the commit, so what it took says
    /// nothing about the queue, and nothing it does starts a hold.
    pub fn in_transaction(&mut self, drawable: usize) {
        self.last = [drawable, self.last[0]];
        self.run = 0;
    }

    /// The layer's drawables are new: a resize or a scale change.
    pub fn resized(&mut self) {
        self.last = [0, 0];
        self.run = 0;
    }

    /// Holds a window's frames until `until`.
    pub fn hold(&mut self, until: f64) {
        self.hold_until = until;
    }
}
