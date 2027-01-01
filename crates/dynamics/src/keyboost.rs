//! The key's bell band: boost (or cut) one frequency of the detector's input, after its
//! high- and low-pass, so a section can listen harder to a kick, a voice's esses or a snare.
//! RBJ peaking biquad, stereo. At 0 dB it is off and the key passes untouched.

/// Parameter ranges shared by every keyed section.
pub const FREQ_MIN: f32 = 20.0;
pub const FREQ_MAX: f32 = 20_000.0;
pub const FREQ_DEFAULT: f32 = 1_000.0;
pub const GAIN_MIN: f32 = -24.0;
pub const GAIN_MAX: f32 = 24.0;
pub const Q_MIN: f32 = 0.3;
pub const Q_MAX: f32 = 10.0;
pub const Q_DEFAULT: f32 = 1.0;

/// 32 (30 dB) is above the 20.8 impulse-response l1 norm of every fixed setting.
pub(crate) const LIMIT: f64 = 32.0;

#[derive(Clone, Copy, Default)]
pub struct KeyBoost {
    on: bool,
    b: [f64; 3],
    a: [f64; 2],
    s: [[f64; 2]; 2],
    // shortcut: the loudest key since clear() or the last reset never decays, so a loud moment raises the limit until a reset.
    max_x: [f64; 2],
}

impl KeyBoost {
    pub fn set(&mut self, freq: f32, gain_db: f32, q: f32, sr: f64) {
        self.on = gain_db.abs() > 1e-3;
        if !self.on {
            return;
        }
        let f = (freq as f64).clamp(10.0, 0.45 * sr);
        let a = 10f64.powf(gain_db as f64 / 40.0);
        let w = std::f64::consts::TAU * f / sr;
        let (sn, cs) = w.sin_cos();
        let alpha = sn / (2.0 * (q as f64).max(0.05));
        let a0 = 1.0 + alpha / a;
        self.b = [(1.0 + alpha * a) / a0, -2.0 * cs / a0, (1.0 - alpha * a) / a0];
        self.a = [-2.0 * cs / a0, (1.0 - alpha / a) / a0];
    }

    pub fn clear(&mut self) {
        self.s = [[0.0; 2]; 2];
        self.max_x = [0.0; 2];
    }

    #[allow(clippy::neg_cmp_op_on_partial_ord)] // "not <=" is true for a NaN, ">" would not be
    #[inline]
    pub fn run(&mut self, c: usize, x: f64) -> f64 {
        if !self.on {
            return x;
        }
        let c = c & 1;
        let ax = x.abs();
        if ax > self.max_x[c] {
            self.max_x[c] = ax;
        }
        let lim = LIMIT * self.max_x[c];
        let s = &mut self.s[c];
        let y = self.b[0] * x + s[0];
        // A NaN counts as too large; |y| above the limit cannot come from a fixed setting.
        if !(y.abs() <= lim) {
            s[0] = 0.0;
            s[1] = 0.0;
            self.max_x[c] = ax;
            return x;
        }
        s[0] = self.b[1] * x - self.a[0] * y + s[1];
        s[1] = self.b[2] * x - self.a[1] * y;
        if s[0].abs() < 1e-30 {
            s[0] = 0.0;
        }
        if s[1].abs() < 1e-30 {
            s[1] = 0.0;
        }
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gain_at(b: &mut KeyBoost, f: f64, sr: f64) -> f64 {
        b.clear();
        let mut peak = 0.0f64;
        for i in 0..(sr as usize) {
            let y = b.run(0, (std::f64::consts::TAU * f * i as f64 / sr).sin());
            if i > sr as usize / 2 {
                peak = peak.max(y.abs());
            }
        }
        20.0 * peak.log10()
    }

    #[test]
    fn boosts_its_frequency_and_leaves_the_rest() {
        let sr = 48_000.0;
        let mut b = KeyBoost::default();
        b.set(2_000.0, 12.0, 2.0, sr);
        assert!((gain_at(&mut b, 2_000.0, sr) - 12.0).abs() < 0.1);
        assert!(gain_at(&mut b, 100.0, sr).abs() < 0.2);
        assert!(gain_at(&mut b, 15_000.0, sr).abs() < 0.5);
        b.set(2_000.0, 0.0, 2.0, sr);
        assert_eq!(b.run(0, 0.123), 0.123);
    }

    /// The filter before the output limit, for bit-for-bit comparison.
    #[derive(Clone, Copy, Default)]
    struct Legacy { on: bool, b: [f64; 3], a: [f64; 2], s: [[f64; 2]; 2] }
    impl Legacy {
        fn sync(&mut self, k: &KeyBoost) { (self.on, self.b, self.a) = (k.on, k.b, k.a); }
        fn run(&mut self, c: usize, x: f64) -> f64 {
            if !self.on { return x; }
            let s = &mut self.s[c & 1];
            let y = self.b[0] * x + s[0];
            s[0] = self.b[1] * x - self.a[0] * y + s[1];
            s[1] = self.b[2] * x - self.a[1] * y;
            if s[0].abs() < 1e-30 { s[0] = 0.0; }
            if s[1].abs() < 1e-30 { s[1] = 0.0; }
            y
        }
    }
    struct Rng(u64);
    impl Rng {
        fn f(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 33) as f64 / (1u64 << 31) as f64) * 2.0 - 1.0
        }
    }
    const RATES: [f64; 4] = [44_100.0, 48_000.0, 96_000.0, 192_000.0];
    /// Output matches a fresh filter within this times the loudest input.
    const RECOVERY_TOL: f64 = 1e-6;
    const FIXED: [(f32, f32, f32); 10] = [(20.0, 24.0, 10.0), (20.0, 24.0, 0.3), (1_000.0, -24.0, 10.0), (1_000.0, 24.0, 3.0), (20_000.0, 24.0, 10.0), (14_712.85, 24.0, 0.3), (7_962.14, 24.0, 0.3), (15_886.56, 24.0, 0.3), (15_288.45, 24.0, 0.3), (20_000.0, -6.0, 1.0)];
    #[test]
    fn fixed_settings_and_automation_match_the_old_filter_bits() {
        for sr in RATES {
            for &(f, g, q) in &FIXED {
                let (mut new, mut old, mut r) = (KeyBoost::default(), Legacy::default(), Rng(0x9e37_79b9));
                new.set(f, g, q, sr);
                old.sync(&new);
                for i in 0..512 {
                    let x = r.f();
                    assert_eq!(new.run(0, x).to_bits(), old.run(0, x).to_bits(), "fixed sr {sr} f {f} g {g} q {q} sample {i}");
                }
            }
            for step in [128usize, 1] {
                for case in 0..8 {
                    let (mut new, mut old, mut r) = (KeyBoost::default(), Legacy::default(), Rng(0x1234_5678));
                    for i in 0..sr as usize {
                        if i % step == 0 {
                            let ph = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / sr / if case < 4 { 1.0 } else { 0.1 }).cos();
                            let (f, g, q) = match case % 4 {
                                0 => ((20.0 * 1000f64.powf(ph)) as f32, 24.0, 0.3),
                                1 => (1_000.0, (-24.0 + 48.0 * ph) as f32, 10.0),
                                2 => (1_000.0, 24.0, (0.3 * (10.0f64 / 0.3).powf(ph)) as f32),
                                _ => ((20.0 * 1000f64.powf(ph)) as f32, (-24.0 + 48.0 * ph) as f32, (0.3 * (10.0f64 / 0.3).powf(ph)) as f32),
                            };
                            new.set(f, g, q, sr);
                            old.sync(&new);
                        }
                        let x = r.f(); assert_eq!(new.run(0, x).to_bits(), old.run(0, x).to_bits(), "move sr {sr} step {step} case {case} sample {i}");
                    }
                }
            }
        }
    }
    #[test]
    fn jumping_frequency_stays_bounded_and_recovers() {
        for sr in RATES {
            let (mut b, mut r, mut max_x) = (KeyBoost::default(), Rng(0x1234_5678), 0.0f64);
            for i in 0..(sr * 2.0) as usize {
                if i % 128 == 0 { b.set(if (i / 128) % 2 == 0 { 20.0 } else { 20_000.0 }, 24.0, 10.0, sr); }
                let x = r.f() * 0.5;
                max_x = max_x.max(x.abs()); let y = b.run(0, x);
                assert!(y.is_finite(), "sr {sr} sample {i}: {y}");
                assert!(y.abs() <= LIMIT * max_x, "sr {sr} sample {i}: |y| above the limit");
            }
            b.set(1_000.0, 24.0, 10.0, sr);
            let mut fresh = KeyBoost::default(); fresh.set(1_000.0, 24.0, 10.0, sr);
            let (settle, compare) = ((sr * 1.0) as usize, (sr * 0.25) as usize);
            for i in 0..settle + compare {
                let x = r.f() * 0.5;
                max_x = max_x.max(x.abs()); let (y, yf) = (b.run(0, x), fresh.run(0, x));
                if i >= settle { assert!((y - yf).abs() <= RECOVERY_TOL * max_x, "recovery sr {sr} sample {i}"); }
            }
        }
    }
    #[test]
    fn no_second_reset_after_a_near_zero_trigger() {
        for sr in RATES {
            for &(f, g, q) in &[(20.0f32, 24.0f32, 10.0f32), (14_712.85, 24.0, 0.3), (20_000.0, -24.0, 1.0), (1_000.0, 24.0, 3.0)] {
                for &xt in &[0.0f64, 1e-9] {
                    let mut b = KeyBoost::default(); b.set(f, g, q, sr);
                    (b.max_x[0], b.s[0]) = (1.0, [1.0e6, -1.0e6]);
                    assert_eq!(b.run(0, xt), xt);
                    assert_eq!(b.max_x[0], xt.abs());
                    let mut old = Legacy { on: b.on, b: b.b, a: b.a, s: b.s };
                    for i in 0..256 {
                        let x = if i % 2 == 0 { 1.0 } else { -1.0 };
                        assert_eq!(b.run(0, x).to_bits(), old.run(0, x).to_bits(), "sr {sr} f {f} g {g} q {q} xt {xt} sample {i}");
                    }
                }
            }
        }
    }
}
