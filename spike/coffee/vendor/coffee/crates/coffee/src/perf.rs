//! Frame timing for `coffee perf`: what each of the last frames cost, by phase.

use std::fmt::Write;

const KEEP: usize = 2048;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct FrameTime {
    pub render: f64,
    pub layout: f64,
    pub paint: f64,
    /// CPU time to encode and commit the GPU work.
    pub encode: f64,
    /// GPU time of the most recently completed frame.
    pub gpu: f64,
    /// CPU time from the start of render to commit.
    pub total: f64,
    pub instances: usize,
}

/// A ring of recent frames. Fixed capacity, so recording never allocates after the first fill.
#[derive(Default)]
pub(crate) struct Perf {
    frames: Vec<FrameTime>,
    next: usize,
    /// Frames recorded since the last `reset`.
    pub count: usize,
}

impl Perf {
    pub fn record(&mut self, f: FrameTime) {
        if self.frames.len() < KEEP {
            if self.frames.capacity() == 0 {
                self.frames.reserve_exact(KEEP);
            }
            self.frames.push(f);
        } else {
            self.frames[self.next] = f;
        }
        self.next = (self.next + 1) % KEEP;
        self.count += 1;
    }

    /// The most recent frame, if any.
    pub fn last(&self) -> Option<FrameTime> {
        (!self.frames.is_empty()).then(|| self.frames[(self.next + KEEP - 1) % KEEP % self.frames.len()])
    }

    pub fn reset(&mut self) {
        self.frames.clear();
        self.next = 0;
        self.count = 0;
    }

    /// p50/p99 of every phase over the recorded frames.
    pub fn report(&self, refresh_hz: f64) -> String {
        if self.frames.is_empty() {
            return "no frames recorded (nothing changed; try `coffee perf --frames 240`)\n".into();
        }
        let n = self.frames.len();
        let rank = |p: f64| ((n - 1) as f64 * p).round() as usize;
        let (median, tail) = (rank(0.5), rank(0.99));
        let mut values = Vec::with_capacity(n);
        let budget = 1000.0 / refresh_hz;
        let over = self.frames.iter().filter(|f| f.total + f.gpu > budget).count();
        let mut out = String::with_capacity(256);
        type Phase = (Option<&'static str>, fn(&FrameTime) -> f64);
        let phases: [Phase; 6] = [
            (None, |f| f.total),
            (Some("render"), |f| f.render),
            (Some("layout"), |f| f.layout),
            (Some("paint"), |f| f.paint),
            (Some("encode"), |f| f.encode),
            (Some("gpu"), |f| f.gpu),
        ];
        for (name, phase) in phases {
            values.clear();
            values.extend(self.frames.iter().map(phase));
            values.sort_by(f64::total_cmp);
            let (p50, p99) = (values[median], values[tail]);
            if let Some(name) = name {
                writeln!(out, "  {name:<7} p50 {p50:.3}  p99 {p99:.3}").unwrap();
            } else {
                writeln!(out, "{n} frames  p50 {p50:.2}ms  p99 {p99:.2}ms  over budget {over}/{n} @{refresh_hz:.0}Hz").unwrap();
            }
        }
        writeln!(out, "  instances {}", self.frames[(self.next + KEEP - 1) % n].instances).unwrap();
        out
    }
}
