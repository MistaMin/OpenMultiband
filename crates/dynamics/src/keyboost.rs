//! The key's bell band: boost (or cut) one frequency of the detector's input, after its
//! high- and low-pass, so a section can listen harder to a kick, a voice's esses or a snare.
//! Stereo. At 0 dB it is off and the key passes untouched.
//! The bell is a state-variable filter, not a biquad: its states keep their meaning when the frequency jumps, so a
//! jump never shows the detector a level that is not there.

/// Parameter ranges shared by every keyed section.
pub const FREQ_MIN: f32 = 20.0;
pub const FREQ_MAX: f32 = 20_000.0;
pub const FREQ_DEFAULT: f32 = 1_000.0;
pub const GAIN_MIN: f32 = -24.0;
pub const GAIN_MAX: f32 = 24.0;
pub const Q_MIN: f32 = 0.3;
pub const Q_MAX: f32 = 10.0;
pub const Q_DEFAULT: f32 = 1.0;

#[derive(Clone, Copy, Default)]
pub struct KeyBoost {
    on: bool,
    a1: f64,
    a2: f64,
    a3: f64,
    m1: f64,
    s: [[f64; 2]; 2],
}

impl KeyBoost {
    pub fn set(&mut self, freq: f32, gain_db: f32, q: f32, sr: f64) {
        self.on = gain_db.abs() > 1e-3;
        if !self.on {
            // Off, the states stand still: the next boost would start with the level of this moment.
            self.clear();
            return;
        }
        let f = (freq as f64).clamp(10.0, 0.45 * sr);
        let a = 10f64.powf(gain_db as f64 / 40.0);
        let g = (std::f64::consts::PI * f / sr).tan();
        let k = 1.0 / ((q as f64).max(0.05) * a);
        self.a1 = 1.0 / (1.0 + g * (g + k));
        self.a2 = g * self.a1;
        self.a3 = g * self.a2;
        self.m1 = k * (a * a - 1.0);
    }

    pub fn clear(&mut self) {
        self.s = [[0.0; 2]; 2];
    }

    #[inline]
    pub fn run(&mut self, c: usize, x: f64) -> f64 {
        if !self.on {
            return x;
        }
        let s = &mut self.s[c & 1];
        let v3 = x - s[1];
        let v1 = self.a1 * s[0] + self.a2 * v3;
        let v2 = s[1] + self.a2 * s[0] + self.a3 * v3;
        s[0] = 2.0 * v1 - s[0];
        s[1] = 2.0 * v2 - s[1];
        if s[0].abs() < 1e-30 {
            s[0] = 0.0;
        }
        if s[1].abs() < 1e-30 {
            s[1] = 0.0;
        }
        x + self.m1 * v1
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
        // On again in silence: nothing of what it heard before.
        b.set(2_000.0, 12.0, 2.0, sr);
        assert_eq!(b.run(0, 0.0), 0.0);
    }

    /// The RBJ peaking biquad this band is defined by.
    struct Rbj {
        b: [f64; 3],
        a: [f64; 2],
        s: [f64; 2],
    }

    impl Rbj {
        fn new(freq: f32, gain_db: f32, q: f32, sr: f64) -> Self {
            let a = 10f64.powf(gain_db as f64 / 40.0);
            let (sn, cs) = (std::f64::consts::TAU * (freq as f64).clamp(10.0, 0.45 * sr) / sr).sin_cos();
            let alpha = sn / (2.0 * q as f64);
            let a0 = 1.0 + alpha / a;
            Self { b: [(1.0 + alpha * a) / a0, -2.0 * cs / a0, (1.0 - alpha * a) / a0], a: [-2.0 * cs / a0, (1.0 - alpha / a) / a0], s: [0.0; 2] }
        }

        fn run(&mut self, x: f64) -> f64 {
            let y = self.b[0] * x + self.s[0];
            self.s = [self.b[1] * x - self.a[0] * y + self.s[1], self.b[2] * x - self.a[1] * y];
            y
        }
    }

    fn noise(seed: &mut u64) -> f64 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((*seed >> 33) as f64 / (1u64 << 31) as f64) * 2.0 - 1.0
    }

    const RATES: [f64; 4] = [44_100.0, 48_000.0, 96_000.0, 192_000.0];

    #[test]
    fn fixed_settings_match_the_biquad() {
        for sr in RATES {
            for f in [20.0, 100.0, 1_000.0, 7_962.14, 20_000.0] {
                for g in [-24.0, -6.0, 6.0, 24.0] {
                    for q in [0.3, 1.0, 10.0] {
                        let (mut b, mut reference, mut seed) = (KeyBoost::default(), Rbj::new(f, g, q, sr), 0x9e37_79b9);
                        b.set(f, g, q, sr);
                        for i in 0..4096 {
                            let x = noise(&mut seed);
                            let (y, want) = (b.run(0, x), reference.run(x));
                            assert!((y - want).abs() < 1e-7, "sr {sr} f {f} g {g} q {q} sample {i}: {y} vs {want}");
                        }
                    }
                }
            }
        }
    }

    /// From 10 kHz to 100 Hz with 6 dB while a tone plays, at 64 moments: the key stays within 4 dB of the boosted tone.
    #[test]
    fn a_frequency_jump_shows_no_level_that_is_not_there() {
        for sr in RATES {
            for tone in [100.0, 1_000.0, 5_000.0, 10_000.0] {
                for moment in 0..64 {
                    let mut b = KeyBoost::default();
                    b.set(10_000.0, 6.0, 1.0, sr);
                    let jump = (sr * 0.1) as usize + moment * 7;
                    let mut peak = 0.0f64;
                    for i in 0..jump + (sr * 0.05) as usize {
                        if i == jump {
                            b.set(100.0, 6.0, 1.0, sr);
                        }
                        peak = peak.max(b.run(0, (std::f64::consts::TAU * tone * i as f64 / sr).sin()).abs());
                    }
                    let over = 20.0 * peak.log10() - 6.0;
                    assert!(over < 4.0, "sr {sr} tone {tone} moment {moment}: {over:.1} dB above the boosted tone");
                }
            }
        }
    }

    #[test]
    fn endless_jumps_stay_bounded_and_settle() {
        for sr in RATES {
            let (mut b, mut seed) = (KeyBoost::default(), 0x1234_5678);
            for i in 0..(sr * 2.0) as usize {
                if i % 128 == 0 {
                    b.set(if (i / 128) % 2 == 0 { 20.0 } else { 20_000.0 }, 24.0, 10.0, sr);
                }
                let y = b.run(0, noise(&mut seed) * 0.5);
                assert!(y.abs() < 16.0, "sr {sr} sample {i}: {y}");
            }
            let mut fresh = KeyBoost::default();
            b.set(1_000.0, 24.0, 10.0, sr);
            fresh.set(1_000.0, 24.0, 10.0, sr);
            for i in 0..(sr * 1.25) as usize {
                let x = noise(&mut seed) * 0.5;
                let (y, want) = (b.run(0, x), fresh.run(0, x));
                assert!(i < sr as usize || (y - want).abs() < 1e-6, "sr {sr} sample {i}: {y} vs {want}");
            }
        }
    }
}
