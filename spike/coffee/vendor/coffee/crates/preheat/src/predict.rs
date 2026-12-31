use crate::{Config, Target};

#[derive(Clone, Copy)]
pub(crate) struct Sample {
    pub(crate) t: f64,
    pub(crate) x: f64,
    pub(crate) y: f64,
}

pub(crate) struct Trail {
    samples: [Sample; 32],
    len: usize,
    peak: f64,
    q: f64,
}

pub(crate) struct Aim {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) ux: f64,
    pub(crate) uy: f64,
    pub(crate) along: f64,
    pub(crate) across: f64,
    tail: usize,
    pub(crate) speed: f64,
}

impl Trail {
    pub(crate) fn new() -> Self {
        Trail { samples: [Sample { t: 0.0, x: 0.0, y: 0.0 }; 32], len: 0, peak: 0.0, q: 1.0 }
    }

    pub(crate) fn clear(&mut self) {
        self.len = 0;
        self.peak = 0.0;
        self.q = 1.0;
    }

    pub(crate) fn newest(&self) -> Option<Sample> {
        self.samples().last().copied()
    }

    pub(crate) fn samples(&self) -> &[Sample] {
        &self.samples[..self.len]
    }

    pub(crate) fn push(&mut self, t: f64, x: f64, y: f64, window: f64) -> bool {
        if !(t.is_finite() && x.is_finite() && y.is_finite()) {
            return false;
        }
        if let Some(last) = self.newest() {
            if t < last.t {
                return false;
            }
            let crowded = self.len > 1 && t - self.samples[self.len - 2].t < window / 15.0;
            if t - last.t > window {
                self.clear();
            } else if t == last.t || crowded {
                self.len -= 1;
            }
        }
        if self.len == self.samples.len() {
            self.samples.copy_within(1.., 0);
            self.len -= 1;
        }
        self.samples[self.len] = Sample { t, x, y };
        self.len += 1;
        let (_, _, speed, _) = self.motion(t, window);
        self.peak = self.peak.max(speed);
        if speed > 0.0 {
            self.q = speed / self.peak;
        }
        true
    }

    fn motion(&self, now: f64, window: f64) -> (f64, f64, f64, f64) {
        let last = self.newest().unwrap();
        let still = (1.0, 0.0, 0.0, 0.0);
        if now >= last.t + window {
            return still;
        }
        let now = now.max(last.t);
        let (mut tt, mut t3, mut t4) = (0.0, 0.0, 0.0);
        let (mut tx, mut ty, mut ttx, mut tty) = (0.0, 0.0, 0.0, 0.0);
        for s in self.samples[..self.len].iter().rev() {
            if now - s.t > window {
                break;
            }
            let dt = last.t - s.t;
            let x = dt * (last.x - s.x);
            let y = dt * (last.y - s.y);
            tt += dt * dt;
            t3 += dt * dt * dt;
            t4 += dt * dt * dt * dt;
            tx += x;
            ty += y;
            ttx += dt * x;
            tty += dt * y;
        }
        let len = (tx * tx + ty * ty).sqrt();
        if tt == 0.0 || len == 0.0 {
            return still;
        }
        let (ux, uy) = (tx / len, ty / len);
        let lag = t3 / tt;
        let brake = 2.0 * (ttx * ux + tty * uy - lag * len) / (t4 - lag * t3 + 40.0 * tt);
        let linear = len / tt;
        let speed = (linear - 0.25 * lag * brake).max(0.25 * linear);
        (ux, uy, speed, brake)
    }

    pub(crate) fn aim(&self, now: f64, config: &Config) -> Option<Aim> {
        let last = self.newest()?;
        let (ux, uy, speed, brake) = self.motion(now, config.window_ms);
        let q = self.q;
        let prior = config.tau_base_ms + config.tau_speed_ms * q * q * q * q;
        let reach = if speed > 0.0 {
            speed * prior / (1.0 + 0.18 * speed + 20.0 * brake.max(0.0) / speed)
        } else {
            0.0
        };
        let weak = if self.peak > 0.0 { config.tail / (config.tail + self.peak) } else { 1.0 };
        let tail = config.tail * (1.0 + q + weak);
        Some(Aim {
            x: last.x + ux * reach,
            y: last.y + uy * reach,
            ux,
            uy,
            along: config.along_base + config.along_reach * reach,
            across: config.across_base + config.across_reach * reach,
            tail: 2 * (64.0 * tail.clamp(0.0, 1.0)) as usize,
            speed,
        })
    }
}

const ALONG: [f64; 16] = [
    -1.862731867421651,
    -1.318010897303537,
    -1.009990169249582,
    -0.776421761147928,
    -0.579132162255556,
    -0.402250065321725,
    -0.237202109328788,
    -0.078412412733112,
    0.078412412733112,
    0.237202109328788,
    0.402250065321725,
    0.579132162255556,
    0.776421761147928,
    1.009990169249582,
    1.318010897303537,
    1.862731867421651,
];

const ACROSS: [f64; 8] = [
    -1.534120544352546,
    -0.887146559018876,
    -0.488776411114669,
    -0.157310684610171,
    0.157310684610171,
    0.488776411114669,
    0.887146559018876,
    1.534120544352546,
];

const fn point_index(i: usize) -> usize {
    let j = (i / 2 * 37) % 64;
    if i.is_multiple_of(2) { j } else { 127 - j }
}

const fn prefixes<const N: usize>(columns: bool) -> [u128; N] {
    let mut masks = [0u128; N];
    let mut i = 0;
    while i < 128 {
        let j = point_index(i);
        let mut k = 1 + if columns { j / 8 } else { j % 8 };
        while k < N {
            masks[k] |= 1 << i;
            k += 1;
        }
        i += 1;
    }
    masks
}

pub(crate) fn share(aim: &Aim, targets: &[Target], scores: &mut [f64]) {
    scores.fill(0.0);
    if targets.is_empty() {
        return;
    }
    let mut free = [true; 128];
    let mut x = [0.0; 128];
    let mut y = [0.0; 128];
    let (mut left, mut top) = (f64::INFINITY, f64::INFINITY);
    let (mut right, mut bottom) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for i in aim.tail..128 {
        let j = point_index(i);
        let a = ALONG[j / 8] * aim.along;
        let c = ACROSS[j % 8] * aim.across;
        x[i] = aim.x + aim.ux * a - aim.uy * c;
        y[i] = aim.y + aim.uy * a + aim.ux * c;
        (left, top) = (left.min(x[i]), top.min(y[i]));
        (right, bottom) = (right.max(x[i]), bottom.max(y[i]));
    }
    const COLS: [u128; 17] = prefixes(true);
    const ROWS: [u128; 9] = prefixes(false);
    let xs = ALONG.map(|a| aim.x + 330.0 * a);
    let ys = ACROSS.map(|c| aim.y + 330.0 * c);
    let mut broad = u128::MAX.checked_shr(128 - aim.tail as u32).unwrap_or(0);
    for (target, score) in targets.iter().zip(scores).rev() {
        let mut count = 0u32;
        if broad != 0 {
            let rows = ROWS[ys.partition_point(|&y| y < target.y + target.h)]
                & !ROWS[ys.partition_point(|&y| y < target.y)];
            if rows & broad != 0 {
                let cols = COLS[xs.partition_point(|&x| x < target.x + target.w)]
                    & !COLS[xs.partition_point(|&x| x < target.x)];
                let hit = rows & cols & broad;
                count = hit.count_ones();
                broad &= !hit;
            }
        }
        if target.x <= right
            && target.x + target.w > left
            && target.y <= bottom
            && target.y + target.h > top
        {
            for i in aim.tail..128 {
                let hit = free[i]
                    & (x[i] >= target.x)
                    & (x[i] < target.x + target.w)
                    & (y[i] >= target.y)
                    & (y[i] < target.y + target.h);
                count += u32::from(hit);
                free[i] &= !hit;
            }
        }
        *score = f64::from(count) / 128.0;
    }
}
