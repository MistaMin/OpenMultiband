//! Building blocks: delay line, sliding maximum, level follower and key filter. Everything
//! is allocated once (`alloc`) and then runs without allocation; ring sizes are powers of two
//! and every index is masked.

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
    #[inline(always)]
    pub fn push(&mut self, x: f32, d: usize) -> f32 {
        if self.buf.is_empty() {
            return x;
        }
        let m = self.mask;
        let pos = self.pos & m;
        let buf = &mut self.buf[..=m];
        buf[pos] = x;
        let r = buf[(pos + m + 1 - (d & m)) & m];
        self.pos = (pos + 1) & m;
        r
    }
}

// ---------------------------------------------------------------------------------------------

/// Maximum over the last `window` values: van Herk block maxima while the window holds no
/// NaN; otherwise an exact scan of the window.
#[derive(Default)]
pub struct SlideMax {
    b: Vec<f64>,
    raw: Vec<f64>,
    mask: usize,
    n: u64,
    lo: u64,
    w: usize,
    k: usize,
    pre: f64,
    slow: bool,
}

impl SlideMax {
    pub fn alloc(&mut self, len: usize) {
        let len = len.max(4).next_power_of_two();
        self.b = vec![f64::NEG_INFINITY; len];
        self.raw = vec![0.0; len];
        self.mask = len - 1;
        self.clear();
    }

    pub fn clear(&mut self) {
        self.n = 0;
        self.lo = 0;
        self.w = 0;
        self.k = 0;
        self.pre = f64::NEG_INFINITY;
        self.slow = false;
    }

    #[inline(always)]
    pub fn push(&mut self, v: f64, window: usize) -> f64 {
        if self.b.is_empty() || window <= 1 {
            return v;
        }
        let m = self.mask;
        let w = window.min(m - 1);
        if self.slow || w != self.w || v != v {
            return self.push_slow(v, w);
        }
        self.push_fast(v, w)
    }

    #[inline(always)]
    fn push_fast(&mut self, v: f64, w: usize) -> f64 {
        let m = self.mask;
        let n = self.n;
        self.lo = (n + 1).saturating_sub(w as u64).max(self.lo);
        let k = self.k;
        let b = &mut self.b[..=m];
        self.raw[(n as usize) & m] = v;
        let pre = if v >= self.pre { v } else { self.pre };
        let old = b[k + 1];
        b[k] = v;
        self.n = n + 1;
        if k + 1 == w {
            let mut mx = f64::NEG_INFINITY;
            for x in b[..w].iter_mut().rev() {
                if *x > mx {
                    mx = *x;
                }
                *x = mx;
            }
            self.k = 0;
            self.pre = f64::NEG_INFINITY;
        } else {
            self.k = k + 1;
            self.pre = pre;
        }
        if old > pre { old } else { pre }
    }

    #[cold]
    #[inline(never)]
    fn push_slow(&mut self, v: f64, w: usize) -> f64 {
        let m = self.mask;
        let n = self.n;
        let lo = (n + 1).saturating_sub(w as u64).max(self.lo);
        self.w = w;
        self.lo = lo;
        self.raw[(n as usize) & m] = v;
        let n1 = n + 1;
        self.n = n1;
        let (out, any_nan) = self.scan_output(lo, n1);
        if any_nan {
            self.slow = true;
            return out;
        }
        self.slow = false;
        let lo_next = (n1 + 1).saturating_sub(w as u64).max(lo);
        self.rebuild(w, lo_next, n1);
        out
    }

    fn scan_output(&self, lo: u64, n1: u64) -> (f64, bool) {
        let m = self.mask;
        let mut mx = 0.0;
        let mut has = false;
        let mut i = lo;
        while i < n1 {
            let x = self.raw[(i as usize) & m];
            if x.is_nan() {
                return if has { (mx, true) } else { (x, true) };
            }
            if !has || x >= mx {
                mx = x;
                has = true;
            }
            i += 1;
        }
        (mx, false)
    }

    fn rebuild(&mut self, w: usize, lo: u64, n: u64) {
        let m = self.mask;
        let past = n.saturating_sub(lo) as usize;
        let mut mx = f64::NEG_INFINITY;
        for t in 0..past {
            let x = self.raw[((n - 1 - t as u64) as usize) & m];
            if x > mx {
                mx = x;
            }
            self.b[w - 1 - t] = mx;
        }
        for j in 1..(w - past) {
            self.b[j] = mx;
        }
        self.b[w] = f64::NEG_INFINITY;
        self.k = 0;
        self.pre = f64::NEG_INFINITY;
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
    p: f64,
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

    #[inline(always)]
    pub fn push(&mut self, v: f64, len: usize) -> f64 {
        if self.buf.is_empty() {
            return v;
        }
        let m = self.mask;
        let pos = self.pos & m;
        let buf = &mut self.buf[..=m];
        if len <= 1 {
            buf[pos] = v;
            self.pos = (pos + 1) & m;
            self.len = 0;
            return v;
        }
        let len = len.min(m);
        buf[pos] = v;
        let turn = self.turn + 1;
        let sum = if len != self.len || turn > m {
            self.len = len;
            self.turn = 0;
            let mut s = -0.0; // f64::sum's identity, so all -0.0 keeps its sign
            for k in 0..len {
                s += buf[(pos + m + 1 - k) & m];
            }
            s
        } else {
            self.turn = turn;
            self.sum + (v - buf[(pos + m + 1 - len) & m])
        };
        self.sum = sum;
        self.pos = (pos + 1) & m;
        sum / len as f64
    }
}


#[cfg(test)]
mod tests {
    use super::SlideMax;
    use std::collections::VecDeque;

    /// The baseline monotonic queue, as the reference for the block-max implementation.
    #[test]
    fn slide_max_matches_queue() {
        let mut m = SlideMax::default();
        m.alloc(64);
        let mut q: VecDeque<(f64, u64)> = VecDeque::new();
        let mut n = 0u64;
        let mut s = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        for i in 0..20000 {
            if i % 3000 == 0 {
                m.clear();
                q.clear();
                n = 0;
            }
            let win = match next() % 8 {
                0 => 0,
                1 => 1,
                2 => 2 + (next() % 90) as usize,
                _ => 40,
            };
            let v = match next() % 16 {
                0 => f64::NAN,
                1 => 0.0,
                2 => -0.0,
                3 => f64::INFINITY,
                4 => f64::NEG_INFINITY,
                _ => ((next() % 1000) as f64) / 13.0 - 20.0,
            };
            let got = m.push(v, win);
            if win <= 1 {
                assert_eq!(got.to_bits(), v.to_bits(), "op {i}");
                continue;
            }
            let w = win.min(62) as u64;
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
            assert_eq!(got.to_bits(), q.front().unwrap().0.to_bits(), "op {i}");
        }
    }
}
