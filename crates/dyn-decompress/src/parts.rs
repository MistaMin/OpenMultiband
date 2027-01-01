//! Building blocks: delay line, sliding maximum, level follower, key filter, true-peak reader
//! and the ceiling limiter. Everything is allocated once (`alloc`) and then runs without
//! allocation; ring sizes are powers of two and every index is masked.

/// Taps per phase of the 8x reconstruction filter.
const TP_TAPS: usize = 64;
/// Delay in samples between a sample going into the true-peak reader and coming out.
pub const TP_DELAY: usize = 32;
/// Kaiser window shape of the reconstruction kernel.
const TP_KAISER_BETA: f64 = 8.0;

/// Modified Bessel function of the first kind, order 0 (series).
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let q = x * x / 4.0;
    for k in 1..40 {
        term *= q / (k as f64 * k as f64);
        sum += term;
    }
    sum
}
/// The true-peak reader looks at this many points per sample period.
pub const OVERSAMPLE: usize = 8;

#[inline]
pub fn one_pole(time_s: f64, sr: f64) -> f64 {
    let n = time_s * sr;
    if n <= 1.0e-3 {
        1.0
    } else {
        1.0 - (-1.0 / n).exp()
    }
}

// ---------------------------------------------------------------------------------------------

#[derive(Default)]
pub struct Delay {
    buf: Vec<f32>,
    mask: usize,
    pos: usize,
}

impl Delay {
    pub fn alloc(&mut self, len: usize) {
        let len = len.max(2).next_power_of_two();
        self.buf = vec![0.0; len];
        self.mask = len - 1;
        self.pos = 0;
    }

    pub fn clear(&mut self) {
        self.buf.iter_mut().for_each(|v| *v = 0.0);
        self.pos = 0;
    }

    /// Stores `x` and returns the sample from `d` samples ago (`d = 0` returns `x`).
    #[inline]
    pub fn push(&mut self, x: f32, d: usize) -> f32 {
        if self.buf.is_empty() {
            return x;
        }
        let m = self.mask;
        self.buf[self.pos & m] = x;
        let r = self.buf[(self.pos + m + 1 - (d & m)) & m];
        self.pos = (self.pos + 1) & m;
        r
    }
}

// ---------------------------------------------------------------------------------------------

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
pub struct SlideMax {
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

impl SlideMax {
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

// ---------------------------------------------------------------------------------------------

/// Attack / hold / release follower on a linear level.
///
/// * input at or above the level: `p += (v - p) * attack` (one pole, time constant = attack
///   time), and the hold restarts;
/// * input below the level for more than `hold` samples: `p = max(v, p * release)`
///   (exponential decay, time constant = release time, 8.686 dB per time constant).
#[derive(Clone, Copy, Default)]
pub struct Follower {
    pub p: f64,
    hold: u32,
}

impl Follower {
    #[inline]
    pub fn step(&mut self, v: f64, attack: f64, release: f64, hold: u32) -> f64 {
        if v >= self.p {
            self.p += (v - self.p) * attack;
            self.hold = hold;
        } else if self.hold > 0 {
            self.hold -= 1;
        } else {
            self.p = (self.p * release).max(v);
            if self.p < 1.0e-30 {
                self.p = 0.0;
            }
        }
        self.p
    }

    pub fn level(&self) -> f64 {
        self.p
    }
}

// ---------------------------------------------------------------------------------------------

/// Second-order Butterworth high- or low-pass (transposed direct form II, f64), or a wire.
#[derive(Clone, Copy, Default)]
pub struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    s: [f64; 2],
    on: bool,
}

impl Biquad {
    /// `high`: high-pass, else low-pass. `on = false` passes the signal unchanged.
    pub fn design(&mut self, high: bool, f: f64, sr: f64, on: bool) {
        self.on = on;
        if !on {
            return;
        }
        let f = f.clamp(1.0, 0.45 * sr);
        let w = std::f64::consts::TAU * f / sr;
        let (sn, cs) = w.sin_cos();
        let alpha = sn / std::f64::consts::SQRT_2; // Q = 1/sqrt(2)
        let a0 = 1.0 + alpha;
        let (b0, b1) = if high { ((1.0 + cs) / 2.0, -(1.0 + cs)) } else { ((1.0 - cs) / 2.0, 1.0 - cs) };
        self.b = [b0 / a0, b1 / a0, b0 / a0];
        self.a = [-2.0 * cs / a0, (1.0 - alpha) / a0];
    }

    pub fn clear(&mut self) {
        self.s = [0.0; 2];
    }

    #[inline]
    pub fn run(&mut self, x: f64) -> f64 {
        if !self.on {
            return x;
        }
        let y = self.b[0] * x + self.s[0];
        self.s[0] = self.b[1] * x - self.a[0] * y + self.s[1];
        self.s[1] = self.b[2] * x - self.a[1] * y;
        if self.s[0].abs() < 1.0e-30 {
            self.s[0] = 0.0;
        }
        if self.s[1].abs() < 1.0e-30 {
            self.s[1] = 0.0;
        }
        y
    }
}

// ---------------------------------------------------------------------------------------------

/// Reads the true peak of a stereo pair: the largest magnitude among each sample and the seven
/// values an 8x windowed-sinc reconstruction (64 taps per phase, Kaiser window) puts between it
/// and the next sample. Both channels share one loop, so their sums overlap in the pipeline.
pub struct TruePeak {
    /// Taps by sample: `ht[j][h][k]` is tap `j` of phase `4 * h + k`.
    ht: [[[f32; 4]; 2]; TP_TAPS],
    /// Largest sum of tap magnitudes over the phases, with a margin far above the rounding of a
    /// 64-tap f32 sum: `gain` times a window peak bounds every reconstructed value.
    gain: f32,
    buf: [[f32; 2 * TP_TAPS]; 2],
    pos: usize,
}

impl Default for TruePeak {
    fn default() -> Self {
        Self::new()
    }
}

// the filter below splits the phases into two groups of four lanes
const _: () = assert!(OVERSAMPLE == 8);

impl TruePeak {
    pub fn new() -> Self {
        let mut ht = [[[0.0f32; 4]; 2]; TP_TAPS];
        let mut gain = 0.0f64;
        for p in 0..OVERSAMPLE - 1 {
            let frac = (p + 1) as f64 / OVERSAMPLE as f64;
            let mut sum = 0.0;
            let mut tmp = [0.0f64; TP_TAPS];
            for (j, t) in tmp.iter_mut().enumerate() {
                // slot j holds x[n - 63 + j]; the wanted instant is n - 32 + frac
                let a = (TP_DELAY - 1) as f64 - j as f64 + frac;
                let s = if a.abs() < 1.0e-12 { 1.0 } else { (std::f64::consts::PI * a).sin() / (std::f64::consts::PI * a) };
                let u = a / TP_DELAY as f64;
                let w = if u.abs() < 1.0 { bessel_i0(TP_KAISER_BETA * (1.0 - u * u).sqrt()) / bessel_i0(TP_KAISER_BETA) } else { 0.0 };
                *t = s * w;
                sum += *t;
            }
            let mut abs_sum = 0.0;
            for (j, t) in tmp.iter().enumerate() {
                ht[j][p / 4][p % 4] = (*t / sum) as f32;
                abs_sum += ht[j][p / 4][p % 4].abs() as f64;
            }
            gain = gain.max(abs_sum);
        }
        Self { ht, gain: (gain * (1.0 + 1.0e-4)) as f32, buf: [[0.0; 2 * TP_TAPS]; 2], pos: 0 }
    }

    pub fn clear(&mut self) {
        self.buf = [[0.0; 2 * TP_TAPS]; 2];
        self.pos = 0;
    }

    /// False only when no reconstructed value of either channel's window that the new pair
    /// completes can exceed `ceiling`. The windows scanned still hold the samples that leave them:
    /// a looser bound, still valid.
    #[allow(clippy::chunks_exact_to_as_chunks, clippy::neg_cmp_op_on_partial_ord)]
    #[inline]
    fn may_exceed(&self, x: [f32; 2], ceiling: f32) -> bool {
        const ABS: u32 = 0x7fff_ffff;
        let mut m = [x[0].to_bits() & ABS, x[1].to_bits() & ABS, 0, 0, 0, 0, 0, 0];
        for w in &self.buf {
            for c in w[self.pos..self.pos + TP_TAPS].chunks_exact(8) {
                for (lane, v) in m.iter_mut().zip(c) {
                    *lane = (*lane).max(v.to_bits() & ABS);
                }
            }
        }
        let peak = f32::from_bits(m.iter().fold(0, |a, &b| a.max(b)));
        // the absolute term covers the rounding of denormal products
        !(peak * self.gain + f32::MIN_POSITIVE < ceiling)
    }

    /// Stores the pair `x`; returns, per channel, the sample from `TP_DELAY` samples ago and the
    /// largest magnitude of it and, when `need`, the seven reconstructed values after it.
    #[allow(clippy::needless_range_loop)]
    #[inline]
    pub fn push(&mut self, x: [f32; 2], need: bool) -> ([f32; 2], [f32; 2]) {
        let p = self.pos & (TP_TAPS - 1);
        for (w, &v) in self.buf.iter_mut().zip(&x) {
            w[p] = v;
            w[p + TP_TAPS] = v;
        }
        self.pos = (p + 1) & (TP_TAPS - 1);
        let pos = self.pos;
        let d = [self.buf[0][pos + TP_TAPS - 1 - TP_DELAY], self.buf[1][pos + TP_TAPS - 1 - TP_DELAY]];
        let mut pk = [d[0].abs(), d[1].abs()];
        if need {
            let w = [&self.buf[0][pos..pos + TP_TAPS], &self.buf[1][pos..pos + TP_TAPS]];
            let mut acc = [[[0.0f32; 4]; 2]; 2];
            for j in 0..TP_TAPS {
                for c in 0..2 {
                    for h in 0..2 {
                        for k in 0..4 {
                            acc[c][h][k] += w[c][j] * self.ht[j][h][k];
                        }
                    }
                }
            }
            // lane 7 is phase 7, whose taps are all zero: it reads 0 and keeps the halves whole
            for c in 0..2 {
                for a in acc[c].iter().flatten() {
                    pk[c] = pk[c].max(a.abs());
                }
            }
        }
        (d, pk)
    }
}

// ---------------------------------------------------------------------------------------------

/// Stereo-linked look-ahead peak limiter with a hard ceiling.
///
/// Wanted gain per sample `t = min(1, ceiling / peak)`; minimum of `t` over `w + 1` samples;
/// an exponential release that never rises above that minimum; a `w`-sample moving average;
/// applied to the signal delayed by `w - 1`. Every averaged term is at most the gain the
/// delayed sample needs, so no sample (or 8x reconstructed value, in true-peak mode) exceeds
/// the ceiling. The delay is the same whether the limiter is engaged or not.
#[derive(Default)]
pub struct Limiter {
    tp: TruePeak,
    dl: [Delay; 2],
    smin: SlideMax,
    ring: Vec<f64>,
    mask: usize,
    pos: usize,
    sum: f64,
    rel: f64,
    w: usize,
    krel: f64,
    ones: u32,
}

impl Limiter {
    pub fn alloc(&mut self, w: usize, krel: f64) {
        let w = w.max(2);
        self.w = w;
        self.krel = krel;
        let len = (w + 2).next_power_of_two();
        self.dl[0].alloc(len);
        self.dl[1].alloc(len);
        self.smin.alloc(w + 4);
        self.ring = vec![1.0; len];
        self.mask = len - 1;
        self.clear();
    }

    pub fn clear(&mut self) {
        self.tp.clear();
        self.dl[0].clear();
        self.dl[1].clear();
        self.smin.clear();
        self.ring.iter_mut().for_each(|v| *v = 1.0);
        self.pos = 0;
        self.sum = self.w as f64;
        self.rel = 1.0;
        self.ones = u32::MAX;
    }

    /// Samples of delay through the limiter.
    pub fn delay(&self) -> usize {
        TP_DELAY + self.w.max(1) - 1
    }

    /// Returns the limited pair and the gain applied. With `on = false` the signal is only
    /// delayed (gain 1).
    #[inline]
    pub fn process(&mut self, l: f32, r: f32, ceiling: f32, true_peak: bool, on: bool) -> (f32, f32, f32) {
        if self.ring.is_empty() {
            return (l, r, 1.0);
        }
        // a reconstruction skipped here reads at most the ceiling; push stores the pair either way
        let need = true_peak && on && self.tp.may_exceed([l, r], ceiling);
        let (d, pk) = self.tp.push([l, r], need);
        let pk = pk[0].max(pk[1]);
        let t = if on && pk > ceiling { (ceiling / pk) as f64 } else { 1.0 };
        let m = -self.smin.push(-t, self.w + 1);
        self.rel = m.min(self.rel + (1.0 - self.rel) * self.krel);
        let old = self.ring[(self.pos + self.mask + 1 - self.w) & self.mask];
        self.ring[self.pos & self.mask] = self.rel;
        self.pos = (self.pos + 1) & self.mask;
        self.sum += self.rel - old;
        if self.rel == 1.0 {
            self.ones = self.ones.saturating_add(1);
            if self.ones as usize >= self.w {
                // the whole average window is 1: remove rounding drift, unity is exact
                self.sum = self.w as f64;
            }
        } else {
            self.ones = 0;
        }
        let g = ((self.sum / self.w as f64) as f32).clamp(0.0, 1.0);
        let mut yl = self.dl[0].push(d[0], self.w - 1) * g;
        let mut yr = self.dl[1].push(d[1], self.w - 1) * g;
        if on {
            // rounding guard only: by construction the samples are already within the ceiling
            yl = yl.clamp(-ceiling, ceiling);
            yr = yr.clamp(-ceiling, ceiling);
        }
        (yl, yr, g)
    }
}

// ---------------------------------------------------------------------------------------------

/// Moving average over the last `len` values (look-ahead ramp). After a hold of the same
/// length it makes a step into a straight ramp that reaches the held value exactly `len - 1`
/// samples later: with an audio delay of `len - 1`, the ramp ends on the onset sample.
/// The running sum is recomputed once per ring turn, so it never drifts.
#[derive(Default)]
pub struct BoxAvg {
    buf: Vec<f64>,
    mask: usize,
    pos: usize,
    len: usize,
    sum: f64,
    turn: usize,
}

impl BoxAvg {
    pub fn alloc(&mut self, len: usize) {
        let cap = len.max(4).next_power_of_two();
        self.buf = vec![0.0; cap];
        self.mask = cap - 1;
        self.clear();
    }

    pub fn clear(&mut self) {
        self.buf.iter_mut().for_each(|v| *v = 0.0);
        self.pos = 0;
        self.len = 0;
        self.sum = 0.0;
        self.turn = 0;
    }

    #[inline]
    pub fn push(&mut self, v: f64, len: usize) -> f64 {
        if self.buf.is_empty() || len <= 1 {
            if !self.buf.is_empty() {
                self.buf[self.pos] = v;
                self.pos = (self.pos + 1) & self.mask;
                self.len = 0;
            }
            return v;
        }
        let m = self.mask;
        let len = len.min(m);
        self.buf[self.pos] = v;
        self.turn += 1;
        if len != self.len || self.turn > m {
            self.len = len;
            self.turn = 0;
            self.sum = (0..len).map(|k| self.buf[(self.pos + m + 1 - k) & m]).sum();
        } else {
            self.sum += v - self.buf[(self.pos + m + 1 - len) & m];
        }
        self.pos = (self.pos + 1) & m;
        self.sum / len as f64
    }
}

#[cfg(test)]
mod tests {
    use super::{SlideMax, WALK};
    use std::collections::VecDeque;

    /// Runs `ops` (value, window; `usize::MAX` clears) through `SlideMax` and the baseline queue,
    /// and asserts the same bits at every push.
    fn same_as_queue(len: usize, ops: &[(f64, usize)]) {
        let mut s = SlideMax::default();
        s.alloc(len);
        let cap = s.mask - 1;
        let mut q: VecDeque<(f64, u64)> = VecDeque::new();
        let mut n = 0u64;
        for (i, &(v, win)) in ops.iter().enumerate() {
            if win == usize::MAX {
                s.clear();
                q.clear();
                n = 0;
                continue;
            }
            let got = s.push(v, win);
            if win <= 1 {
                assert_eq!(got.to_bits(), v.to_bits(), "op {i}");
                continue;
            }
            let w = win.min(cap) as u64;
            loop {
                match q.back() {
                    Some(&(x, _)) if x <= v => {
                        q.pop_back();
                    }
                    _ => break,
                }
            }
            q.push_back((v, n));
            loop {
                match q.front() {
                    Some(&(_, j)) if j + w <= n => {
                        q.pop_front();
                    }
                    _ => break,
                }
            }
            n += 1;
            assert_eq!(got.to_bits(), q.front().unwrap().0.to_bits(), "op {i} window {win}");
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

    /// The baseline monotonic queue, as the reference for the block-max implementation.
    #[test]
    fn slide_max_matches_queue() {
        let mut s = 0x9e37_79b9_7f4a_7c15u64;
        let mut ops = Vec::new();
        for i in 0..20_000 {
            if i % 3000 == 0 {
                ops.push((0.0, usize::MAX));
            }
            let win = match xorshift(&mut s) % 8 {
                0 => 0,
                1 => 1,
                2 => 2 + (xorshift(&mut s) % 90) as usize,
                _ => 40,
            };
            ops.push((pick(xorshift(&mut s)), win));
        }
        same_as_queue(64, &ops);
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

    /// A window that grows a lot at every phase: the queue's bits, and no push after the change
    /// walks more than WALK values.
    #[allow(clippy::explicit_counter_loop)]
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
                let mut s = SlideMax::default();
                s.alloc(ring);
                let cap = s.mask - 1;
                let mut q: VecDeque<(f64, u64)> = VecDeque::new();
                let mut n = 0u64;
                for i in 0..total {
                    let win = if i < change { w0 } else { w1 };
                    let mut v = pick(xorshift(&mut seed));
                    if v.is_nan() {
                        v = 1.0;
                    }
                    let before = s.steps;
                    let got = s.push(v, win);
                    if i >= change {
                        let walked = s.steps - before;
                        assert!(walked <= WALK, "growth {w0}->{w1} at {change} op {i}: walked {walked}");
                    }
                    let w = win.min(cap) as u64;
                    while let Some(&(x, _)) = q.back() {
                        if x <= v {
                            q.pop_back();
                        } else {
                            break;
                        }
                    }
                    q.push_back((v, n));
                    while let Some(&(_, j)) = q.front() {
                        if j + w <= n {
                            q.pop_front();
                        } else {
                            break;
                        }
                    }
                    n += 1;
                    assert_eq!(got.to_bits(), q.front().unwrap().0.to_bits(), "growth {w0}->{w1} at {change} op {i}");
                }
            }
        }
    }
}
