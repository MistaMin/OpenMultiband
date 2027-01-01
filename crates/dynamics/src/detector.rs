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
    pub ms: [f64; 2],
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

/// Values of a pending block walked per push: short steps, so no push walks a whole window.
const WALK: u64 = 16;

/// Length of a block: half a window, at least two values.
fn block_len(window: usize) -> u64 {
    (window / 2).max(2) as u64
}

/// Maximum over the last `window` values, as the monotonic queue gives it (ties go to the newest).
///
/// The window is cut at `split`: `suf[j]` is the maximum of `raw[j..split)` for its older part, and
/// `run` the maximum of `raw[split..n)`. The next block ends at `mid`, half a window after `split`:
/// its suffix maxima (relative to `mid`) are walked backwards `WALK` values per push, and `rmid` is
/// its running maximum from `mid` on. The walk is finished before the window start passes `split`;
/// then `mid` becomes the new `split`. The queue runs only while a NaN is in the window.
#[derive(Default)]
pub struct BlockMax {
    raw: Vec<f64>,
    suf: Vec<f64>,
    qval: Vec<f64>,
    qidx: Vec<u64>,
    mask: usize,
    n: u64,
    first: u64,
    split: u64,
    run: f64,
    mid: u64,
    wpos: u64,
    wmax: f64,
    rmid: f64,
    qhead: usize,
    qtail: usize,
    qnan: u32,
    slow: bool,
    #[cfg(test)]
    steps: u64,
}

impl BlockMax {
    pub fn alloc(&mut self, len: usize) {
        let len = len.max(4).next_power_of_two();
        self.raw = vec![0.0; len];
        self.suf = vec![0.0; len];
        self.qval = vec![0.0; len];
        self.qidx = vec![0; len];
        self.mask = len - 1;
        self.clear();
    }

    pub fn clear(&mut self) {
        self.n = 0;
        self.first = 0;
        self.split = 0;
        self.run = f64::NEG_INFINITY;
        self.mid = 0;
        self.wpos = 0;
        self.wmax = f64::NEG_INFINITY;
        self.rmid = f64::NEG_INFINITY;
        self.qhead = 0;
        self.qtail = 0;
        self.qnan = 0;
        self.slow = false;
        #[cfg(test)]
        {
            self.steps = 0;
        }
    }

    #[inline(always)]
    pub fn push(&mut self, v: f64, window: usize) -> f64 {
        if self.raw.is_empty() || window <= 1 {
            return v;
        }
        let m = self.mask;
        let w = window.min(m - 1);
        if self.slow {
            return self.push_queued(v, w);
        }
        if v.is_nan() {
            return self.enter_slow(v, w);
        }
        self.push_fast(v, w)
    }

    #[inline(always)]
    fn push_fast(&mut self, v: f64, w: usize) -> f64 {
        let m = self.mask;
        let n = self.n;
        let n1 = n + 1;
        let first = n1.saturating_sub(w as u64).max(self.first);
        self.first = first;
        self.raw[(n as usize) & m] = v;
        self.n = n1;
        if n == 0 {
            // the first block of a run ends half a window in
            self.mid = block_len(w);
            self.wpos = self.mid;
        }
        self.run = if v >= self.run { v } else { self.run };
        if n >= self.mid {
            self.rmid = if v >= self.rmid { v } else { self.rmid };
        }
        if self.wpos > self.split && self.mid <= n1 {
            let lo = self.wpos.saturating_sub(WALK).max(self.split);
            self.walk(lo);
        }
        // the window grew: end the pending block here instead, or the switch would walk most of a window at once
        if self.mid - self.split < (w / 4) as u64 && self.mid > self.split && self.wpos == self.split && n1 - self.split >= (w / 2) as u64 && first <= self.split {
            self.mid = n1;
            self.wpos = n1;
            self.wmax = f64::NEG_INFINITY;
            self.rmid = f64::NEG_INFINITY;
        }
        if first > self.split {
            if first < self.mid && self.mid <= n1 {
                // the window start has passed `split`: the walked block becomes the split
                self.walk(first);
                self.split = self.mid;
                self.run = self.rmid;
                self.mid = n1;
            } else {
                // the window jumped past the block: its suffix maxima now, as the queue gives them
                // shortcut: one push may scan a whole window after a jump, upgrade to pieces if a late block shows it
                self.split = n1;
                self.run = f64::NEG_INFINITY;
                self.wpos = n1;
                self.wmax = f64::NEG_INFINITY;
                self.walk(first);
                self.mid = n1 + block_len(w);
            }
            self.wpos = self.mid;
            self.wmax = f64::NEG_INFINITY;
            self.rmid = f64::NEG_INFINITY;
        }
        if first < self.split {
            let s = self.suf[(first as usize) & m];
            if s > self.run { s } else { self.run }
        } else {
            self.run
        }
    }

    /// Walks the pending block's suffix maxima down to `lo`: `suf[j] = max(raw[j..mid))`.
    #[inline(always)]
    fn walk(&mut self, lo: u64) {
        let m = self.mask;
        let mut mx = self.wmax;
        let mut j = self.wpos;
        while j > lo {
            j -= 1;
            let x = self.raw[(j as usize) & m];
            if x > mx {
                mx = x;
            }
            self.suf[(j as usize) & m] = mx;
            #[cfg(test)]
            {
                self.steps += 1;
            }
        }
        self.wmax = mx;
        self.wpos = j;
    }

    #[inline(always)]
    fn push_queued(&mut self, v: f64, w: usize) -> f64 {
        if v.is_nan() {
            let m = self.mask;
            let n = self.n;
            let mut tail = self.qtail;
            self.qval[tail] = v;
            self.qidx[tail] = n;
            tail = (tail + 1) & m;
            self.qtail = tail;
            let w = w as u64;
            let mut head = self.qhead;
            let mut qnan = self.qnan;
            while head != tail && self.qidx[head] + w <= n {
                if self.qval[head].is_nan() {
                    qnan -= 1;
                }
                head = (head + 1) & m;
            }
            self.qhead = head;
            self.n = n + 1;
            self.qnan = qnan + 1;
            return self.qval[head];
        }
        let out = self.queue_push(v, w);
        if self.qnan == 0 {
            self.leave_slow(w);
        }
        out
    }

    #[cold]
    #[inline(never)]
    fn enter_slow(&mut self, v: f64, w: usize) -> f64 {
        let m = self.mask;
        let n = self.n;
        let n1 = n + 1;
        let first = n1.saturating_sub(w as u64).max(self.first);
        self.first = first;
        self.qhead = 0;
        self.qtail = 0;
        self.qnan = 0;
        self.n = first;
        let mut j = first;
        while j < n {
            let x = self.raw[(j as usize) & m];
            self.queue_push(x, w);
            j += 1;
        }
        let out = self.queue_push(v, w);
        self.slow = true;
        out
    }

    #[cold]
    #[inline(never)]
    fn leave_slow(&mut self, w: usize) {
        self.slow = false;
        let m = self.mask;
        let n1 = self.n;
        let mut mx = f64::NEG_INFINITY;
        let mut j = n1;
        let mut k = self.qtail;
        while k != self.qhead {
            k = (k + m) & m;
            let idx = self.qidx[k];
            let val = self.qval[k];
            while j > idx + 1 {
                j -= 1;
                let p = (j as usize) & m;
                self.suf[p] = mx;
                self.raw[p] = f64::NEG_INFINITY;
            }
            j = idx;
            if val > mx {
                mx = val;
            }
            let p = (j as usize) & m;
            self.suf[p] = mx;
            self.raw[p] = val;
        }
        self.first = j;
        self.split = n1;
        self.run = f64::NEG_INFINITY;
        self.mid = n1 + block_len(w);
        self.wpos = self.mid;
        self.wmax = f64::NEG_INFINITY;
        self.rmid = f64::NEG_INFINITY;
    }

    #[inline(always)]
    fn queue_push(&mut self, v: f64, w: usize) -> f64 {
        let m = self.mask;
        while self.qtail != self.qhead {
            let b = (self.qtail + m) & m;
            if self.qval[b] <= v {
                self.qtail = b;
            } else {
                break;
            }
        }
        self.qval[self.qtail] = v;
        self.qidx[self.qtail] = self.n;
        self.qtail = (self.qtail + 1) & m;
        let w = w as u64;
        let mut qnan = self.qnan;
        while self.qhead != self.qtail && self.qidx[self.qhead] + w <= self.n {
            if self.qval[self.qhead].is_nan() {
                qnan -= 1;
            }
            self.qhead = (self.qhead + 1) & m;
        }
        self.n += 1;
        if v.is_nan() {
            qnan += 1;
        }
        self.qnan = qnan;
        self.qval[self.qhead]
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
    use super::{BlockMax, Detector, KEY_HP_OFF_HZ, KEY_LP_OFF_HZ, WALK};
    use crate::lin_to_db;
    use crate::parts::{one_pole, SlideMax};

    /// Runs `ops` (value, window; `usize::MAX` clears) through `BlockMax` and the queue, and asserts
    /// the same bits at every push.
    fn same_as_queue(len: usize, ops: &[(f64, usize)]) {
        let (mut q, mut b) = (SlideMax::default(), BlockMax::default());
        q.alloc(len);
        b.alloc(len);
        for (i, &(v, win)) in ops.iter().enumerate() {
            if win == usize::MAX {
                q.clear();
                b.clear();
                continue;
            }
            assert_eq!(b.push(v, win).to_bits(), q.push(v, win).to_bits(), "op {i} window {win} value {v}");
        }
    }

    /// A value from `r`: ties, both zeros, infinities, NaN, and finite values of both kinds.
    fn pick(r: u64) -> f64 {
        match r % 16 {
            0 => f64::NAN,
            1 => 0.0,
            2 => -0.0,
            3 => f64::INFINITY,
            4 => f64::NEG_INFINITY,
            _ if r & 0x10 == 0 => ((r >> 8) % 5) as f64 - 2.0,
            _ => ((r >> 8) % 1000) as f64 / 13.0 - 20.0,
        }
    }

    fn xorshift(s: &mut u64) -> u64 {
        *s ^= *s << 13;
        *s ^= *s >> 7;
        *s ^= *s << 17;
        *s
    }

    /// Every sequence of windows 0 to 3 over nine pushes, with ties, zeros and NaN among the values.
    #[test]
    fn short_windows_in_every_order() {
        let vals = [2.0, -0.0, f64::NAN, 0.0, 1.0, 2.0, -1.0, -0.0, 1.0];
        for code in 0..4usize.pow(9) {
            let mut c = code;
            let ops: Vec<(f64, usize)> = vals
                .iter()
                .map(|&v| {
                    let w = c % 4;
                    c /= 4;
                    (v, w)
                })
                .collect();
            same_as_queue(8, &ops);
        }
    }

    /// The window changes once, at every push of a run: from `w0` to `w1`, growing and shrinking,
    /// around the block ends and the walks, short windows and long ones.
    #[test]
    fn window_changes_at_every_position() {
        let mut s = 0x2545_f491_4f6c_dd1du64;
        for w0 in [2usize, 3, 4, 5, 8, 9, 16, 33, 60] {
            for w1 in [0usize, 1, 2, 3, 4, 7, 8, 17, 30, 60, 62, 100] {
                for change in 0..3 * w0 + 6 {
                    let total = change + 3 * w0.max(w1) + 6;
                    let ops: Vec<(f64, usize)> = (0..total)
                        .map(|i| (pick(xorshift(&mut s)), if i < change { w0 } else { w1 }))
                        .collect();
                    same_as_queue(64, &ops);
                }
            }
        }
    }

    /// A NaN burst of every length at every place in a run of one window: the queue takes over and
    /// hands back, in the middle of a walk or not.
    #[test]
    fn nan_bursts_during_walks() {
        let mut s = 0x0123_4567_89ab_cdefu64;
        for w in [2usize, 3, 5, 8, 17, 40] {
            for at in 0..3 * w + 4 {
                for len in 1..=w + 1 {
                    let ops: Vec<(f64, usize)> = (0..at + len + 3 * w + 4)
                        .map(|i| {
                            let v = if i >= at && i < at + len { f64::NAN } else { pick(xorshift(&mut s)) };
                            (v, w)
                        })
                        .collect();
                    same_as_queue(64, &ops);
                }
            }
        }
    }

    /// `clear()` at every push of a run of one window, then the run goes on from the start.
    #[test]
    fn clear_during_walks() {
        let mut s = 0x7f4a_7c15_9e37_79b9u64;
        for w in [2usize, 3, 5, 8, 17, 40] {
            for at in 0..3 * w + 4 {
                let ops: Vec<(f64, usize)> = (0..at + 3 * w + 4)
                    .map(|i| if i == at { (0.0, usize::MAX) } else { (pick(xorshift(&mut s)), w) })
                    .collect();
                same_as_queue(64, &ops);
            }
        }
    }

    /// The block maximum gives the queue's numbers bit for bit, the signs of zero and of NaN
    /// included, for any sequence of windows: random values with many ties, NaN (both signs and a
    /// payload), both infinities, windows from 0 to len + 8 (clamped as the queue clamps), windows
    /// that change on every push, rarely or never, and clears and allocations in between.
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
            // (the window changes when `next() % every == 0`, a special value 1 push in `special`)
            for (every, special) in [(4u64, 4u64), (1, 4), (700, 64), (u64::MAX, 4), (4, 64), (1, 64)] {
                let (mut q, mut b) = (SlideMax::default(), BlockMax::default());
                q.alloc(len);
                b.alloc(len);
                let mut window = len / 2 + 1;
                for step in 0..30_000 {
                    if next() % every == 0 {
                        window = next() as usize % (len + 9);
                    }
                    let r = next();
                    let v = if (r >> 32) % special == 0 {
                        [f64::NAN, -f64::NAN, f64::from_bits(0x7ff8_dead_beef_0001), f64::INFINITY, f64::NEG_INFINITY]
                            [((r >> 8) % 5) as usize]
                    } else {
                        match r % 4 {
                            0 => 0.0,
                            1 => -0.0,
                            2 => ((r >> 8) % 5) as f64,
                            _ => ((r >> 8) % 1000) as f64 * 1e-3 - 0.5,
                        }
                    };
                    let (x, y) = (q.push(v, window), b.push(v, window));
                    assert_eq!(x.to_bits(), y.to_bits(), "len {len} every {every} step {step} window {window} value {v}");
                    if step % 9001 == 9000 {
                        q.clear();
                        b.clear();
                    }
                    if step % 7001 == 7000 {
                        q.alloc(len);
                        b.alloc(len);
                    }
                }
            }
        }
        // A NaN between finite values, for each window: it blocks them, then it leaves.
        for w in 1..=6 {
            let (mut q, mut b) = (SlideMax::default(), BlockMax::default());
            q.alloc(8);
            b.alloc(8);
            for v in [5.0, f64::NAN, 3.0, 9.0, 1.0, -f64::NAN, 2.0, 0.5, 4.0, 7.0, 6.0, 0.25, 0.125, 1.0] {
                assert_eq!(q.push(v, w).to_bits(), b.push(v, w).to_bits(), "window {w} value {v}");
            }
        }
    }

    /// The queue protects the levels when a NaN is in the hold window. The key bell no longer
    /// produces one, so the RMS accumulator is poisoned instead; the key filters and boost are off.
    #[test]
    fn nan_rms_levels_equal_the_queue() {
        let sr = 48_000.0;
        let mut det = Detector::default();
        det.alloc(sr);
        det.set(sr, true, 10.0, KEY_HP_OFF_HZ, KEY_LP_OFF_HZ, 100.0);
        let coef = one_pole(10.0 * 1e-3, sr);
        let mut ms = [0.0; 2];
        let poison_at = (sr * 0.5) as usize;
        let heal_at = sr as usize;
        let mut q = [SlideMax::default(), SlideMax::default()];
        for x in &mut q {
            x.alloc(det.hold_len + 4);
        }
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64 * 0.6 - 0.3
        };
        let (mut fast_before, mut slow_seen, mut fast_after) = (false, false, false);
        let mut nan_in_window = false;
        for i in 0..(2.0 * sr) as usize {
            if i == poison_at {
                det.ms[0] = f64::NAN;
                ms[0] = f64::NAN;
            }
            if i == heal_at {
                det.ms[0] = 0.0;
                ms[0] = 0.0;
            }
            let (kl, kr) = (noise(), noise());
            let ks = [kl, kr];
            let mut l = [0.0; 2];
            for (c, &k) in ks.iter().enumerate() {
                ms[c] += (k * k - ms[c]) * coef;
                if ms[c] < 1e-30 {
                    ms[c] = 0.0;
                }
                let a = ms[c].sqrt();
                let held = q[c].push(a, det.hold_len);
                if c == 0 && held.is_nan() {
                    nan_in_window = true;
                }
                l[c] = lin_to_db(held);
            }
            let top = l[0].max(l[1]);
            let want = [l[0] + (top - l[0]) * det.link, l[1] + (top - l[1]) * det.link];
            assert_eq!(det.levels(kl, kr).map(f64::to_bits), want.map(f64::to_bits), "sample {i}");
            let slow = det.hold[0].slow;
            if i < poison_at && !slow {
                fast_before = true;
            }
            if i >= poison_at && i < heal_at && slow {
                slow_seen = true;
            }
            if i > heal_at + det.hold_len + 2 && !slow {
                fast_after = true;
            }
        }
        assert!(nan_in_window, "the hold must see a NaN");
        assert!(fast_before && slow_seen && fast_after, "fast={fast_before} slow={slow_seen} fast_after={fast_after}");
    }

    /// A window that grows a lot at every phase: the queue's bits, and no push after the change
    /// walks more than WALK values.
    #[test]
    fn window_growth_walks_at_most_walk() {
        let mut seed = 0x6a09_e667_f3bc_c909u64;
        for (w0, w1, ring) in [
            (2usize, 40usize, 64usize),
            (8, 60, 64),
            (2, 60, 64),
            (16, 60, 64),
            (25, 60, 64),
            (2, 100, 128),
            (8, 120, 128),
            (2, 481, 1024),
            (8, 481, 1024),
            (25, 481, 1024),
            (2, 1921, 2048),
            (8, 1921, 2048),
        ] {
            for change in 0..=3 * w0 + 6 {
                let total = change + 3 * w1 + 6;
                let (mut q, mut b) = (SlideMax::default(), BlockMax::default());
                q.alloc(ring);
                b.alloc(ring);
                for i in 0..total {
                    let win = if i < change { w0 } else { w1 };
                    let mut v = pick(xorshift(&mut seed));
                    if v.is_nan() {
                        v = 1.0;
                    }
                    let before = b.steps;
                    let (x, y) = (q.push(v, win), b.push(v, win));
                    if i >= change {
                        let walked = b.steps - before;
                        assert!(walked <= WALK, "growth {w0}->{w1} at {change} op {i}: walked {walked}");
                    }
                    assert_eq!(x.to_bits(), y.to_bits(), "growth {w0}->{w1} at {change} op {i} window {win} value {v}");
                }
            }
        }
    }
}
