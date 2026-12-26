//! The key path shared by the gate and the compressor: key filters, rectifier, dB, link.

use crate::lin_to_db;
use crate::parts::{one_pole, Biquad};
use crate::FLOOR_DB;

pub const DETECTORS: &[&str] = &["Peak", "RMS"];
pub const KEY_SOURCES: &[&str] = &["Internal", "External"];
/// The key high-pass is off at the bottom of its range, the low-pass at the top.
pub const KEY_HP_OFF_HZ: f32 = 10.0;
pub const KEY_LP_OFF_HZ: f32 = 22_000.0;
/// The rectified level is held at its maximum over this long: half a period of 25 Hz. For a
/// steady tone above 25 Hz the level, and so the gain, is then constant: the gain does not
/// ripple with the waveform, which is what makes a plain peak detector distort.
pub const LEVEL_HOLD_MS: f64 = 20.0;

#[derive(Default)]
pub struct Detector {
    hp: [Biquad; 2],
    lp: [Biquad; 2],
    boost: crate::keyboost::KeyBoost,
    ms: [f64; 2],
    hold: [BlockMax; 2],
    db: [Memo; 2],
    hold_len: usize,
    rms: bool,
    rms_coef: f64,
    link: f64,
}

impl Detector {
    /// Allocates the level hold for this rate.
    pub fn alloc(&mut self, sr: f64) {
        self.hold_len = (LEVEL_HOLD_MS * 1e-3 * sr).round().max(1.0) as usize;
        for h in &mut self.hold {
            h.alloc(self.hold_len + 4);
        }
    }

    pub fn set(&mut self, sr: f64, rms: bool, window_ms: f64, hp_hz: f32, lp_hz: f32, link_pct: f64) {
        for c in 0..2 {
            self.hp[c].design(true, hp_hz as f64, sr, hp_hz > KEY_HP_OFF_HZ * 1.001);
            self.lp[c].design(false, lp_hz as f64, sr, lp_hz < KEY_LP_OFF_HZ * 0.999);
        }
        self.rms = rms;
        self.rms_coef = one_pole(window_ms * 1e-3, sr);
        self.link = (link_pct / 100.0).clamp(0.0, 1.0);
    }

    /// The key's bell band (see [`crate::keyboost`]).
    pub fn set_boost(&mut self, sr: f64, freq: f32, gain_db: f32, q: f32) {
        self.boost.set(freq, gain_db, q, sr);
    }

    pub fn clear(&mut self) {
        for c in 0..2 {
            self.hp[c].clear();
            self.lp[c].clear();
        }
        self.boost.clear();
        self.ms = [0.0; 2];
        for h in &mut self.hold {
            h.clear();
        }
    }

    /// Levels in dBFS for one key sample pair, after the stereo link (blended in dB toward
    /// the louder channel).
    #[inline]
    pub fn levels(&mut self, kl: f64, kr: f64) -> [f64; 2] {
        let mut l = [0.0; 2];
        for (c, k) in [kl, kr].into_iter().enumerate() {
            // A NaN or Inf key sample would poison the filter state and the gain follower for good.
            let k = if k.is_finite() { k } else { 0.0 };
            let v = self.boost.run(c, self.lp[c].run(self.hp[c].run(k)));
            let a = if self.rms {
                self.ms[c] += (v * v - self.ms[c]) * self.rms_coef;
                if self.ms[c] < 1e-30 {
                    self.ms[c] = 0.0;
                }
                self.ms[c].sqrt()
            } else {
                v.abs()
            };
            l[c] = self.db[c].get(self.hold[c].push(a, self.hold_len));
        }
        let top = l[0].max(l[1]);
        [l[0] + (top - l[0]) * self.link, l[1] + (top - l[1]) * self.link]
    }
}

/// `lin_to_db` of the last input. The held level repeats for long stretches, so the logarithm
/// is taken again only when its input changes bits. Starts as `lin_to_db(0.0)`.
#[derive(Clone, Copy)]
struct Memo {
    x: u64,
    y: f64,
}

impl Default for Memo {
    fn default() -> Self {
        Self { x: 0.0f64.to_bits(), y: FLOOR_DB }
    }
}

impl Memo {
    #[inline]
    fn get(&mut self, v: f64) -> f64 {
        if v.to_bits() != self.x {
            self.x = v.to_bits();
            self.y = lin_to_db(v);
        }
        self.y
    }
}

/// Sliding maximum over the last `window` values, the same numbers as `parts::SlideMax` (the
/// monotonic queue), cut into blocks of `window` values: the suffix maxima of the previous block
/// and the prefix maximum of the current one give the answer in two loads and two selects, with
/// no branch on the data. Ties go to the newest value, as in the queue, so the sign of a zero
/// comes out the same. As in the queue, a push with a window of 1 or less is not recorded, and a
/// change of window does not bring back the values the queue had already dropped: `first` is the
/// oldest value the queue still holds, and it only moves forward.
#[derive(Default)]
pub struct BlockMax {
    hist: Vec<f64>,
    suf: Vec<f64>,
    mask: usize,
    n: usize,
    win: usize,
    start: usize,
    first: usize,
    pre: f64,
}

impl BlockMax {
    pub fn alloc(&mut self, len: usize) {
        let cap = len.max(4).next_power_of_two();
        self.hist = vec![0.0; cap];
        self.suf = vec![0.0; cap];
        self.mask = cap - 1;
        self.clear();
    }

    /// Empties the history. Values from before the clear count as absent (-inf).
    pub fn clear(&mut self) {
        self.hist.iter_mut().for_each(|v| *v = f64::NEG_INFINITY);
        self.n = 0;
        self.win = 0;
        self.start = 0;
        self.first = 0;
        self.pre = f64::NEG_INFINITY;
    }

    #[inline]
    pub fn push(&mut self, v: f64, window: usize) -> f64 {
        if self.hist.is_empty() || window <= 1 {
            return v;
        }
        let m = self.mask;
        let w = window.clamp(1, m.saturating_sub(1).max(1));
        if w != self.win {
            self.win = w;
            self.start = self.n;
            self.previous(w);
        } else if self.n - self.start == w {
            self.start = self.n;
            self.previous(w);
        }
        // The queue drops a value at the first push whose window no longer reaches it.
        self.first = self.first.max((self.n + 1).saturating_sub(w));
        let pos = self.n - self.start;
        let base = if pos == 0 { f64::NEG_INFINITY } else { self.pre };
        let p = if v >= base { v } else { base };
        // Where `first` falls in the previous block, counted from its start: 1..=w, as first <= start.
        let older = self.suf[self.first + w - self.start];
        let out = if p >= older { p } else { older };
        self.hist[self.n & m] = v;
        self.pre = p;
        self.n += 1;
        out
    }

    /// Suffix maxima of the `w` values recorded before `n`: the block that ends where a new
    /// one starts. O(w), once per block and per change of window.
    #[inline(never)]
    fn previous(&mut self, w: usize) {
        let m = self.mask;
        let mut acc = f64::NEG_INFINITY;
        self.suf[w] = acc;
        for j in (0..w).rev() {
            let x = self.hist[self.n.wrapping_sub(w - j) & m];
            if x > acc {
                acc = x;
            }
            self.suf[j] = acc;
        }
    }
}

/// One-pole on the gain in dB with separate coefficients for falling and rising gain.
#[derive(Clone, Copy, Default)]
pub struct GainFollower {
    pub g: f64,
}

impl GainFollower {
    /// `down`: coefficient while the gain falls, `up` while it rises.
    #[inline]
    pub fn step(&mut self, target: f64, down: f64, up: f64) -> f64 {
        if !target.is_finite() {
            return self.g;
        }
        let a = if target < self.g { down } else { up };
        self.g += (target - self.g) * a;
        if (self.g - target).abs() < 1e-12 {
            self.g = target;
        }
        self.g
    }
}

#[cfg(test)]
mod tests {
    use super::BlockMax;
    use crate::parts::SlideMax;

    /// The block maximum gives the queue's numbers bit for bit, signs of zero included, for any
    /// sequence of windows: random values with many ties, windows from 0 to len + 8 (clamped as
    /// the queue clamps), a window that changes every few pushes or rarely, and clears.
    #[test]
    fn block_max_equals_the_queue() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for len in [4usize, 60, 484] {
            for run in 0..6 {
                // Runs 0 to 2 change the window every few pushes, runs 3 to 5 rarely.
                let every: u64 = if run < 3 { 4 } else { 700 };
                let (mut q, mut b) = (SlideMax::default(), BlockMax::default());
                q.alloc(len);
                b.alloc(len);
                let mut window = 0usize;
                for step in 0..30_000 {
                    if next() % every == 0 {
                        window = next() as usize % (len + 9);
                    }
                    let r = next();
                    let v = match r % 7 {
                        0 => 0.0,
                        1 => -0.0,
                        2 => ((r >> 8) % 5) as f64,
                        _ => ((r >> 8) % 1000) as f64 * 1e-3 - 0.5,
                    };
                    let (x, y) = (q.push(v, window), b.push(v, window));
                    assert_eq!(x.to_bits(), y.to_bits(), "len {len} run {run} step {step} window {window} value {v}");
                    if step % 9001 == 9000 {
                        q.clear();
                        b.clear();
                    }
                }
            }
        }
    }
}
