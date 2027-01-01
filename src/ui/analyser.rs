//! Spectrum analysis for the pages: a Hann-windowed FFT of the newest samples, read out on
//! log-spaced bands with fractional-octave smoothing and a falling decay.

#![allow(dead_code)] // the pages' toolbox: not every page uses every piece

use std::f32::consts::PI;
use std::sync::OnceLock;

/// The bit reversal swaps and, stage after stage, the twiddles of one size.
struct Plan {
    swaps: Vec<(u32, u32)>,
    sin: Vec<f32>,
    cos: Vec<f32>,
}

fn plan(n: usize) -> &'static Plan {
    static PLANS: [OnceLock<Plan>; 32] = [const { OnceLock::new() }; 32];
    PLANS[n.trailing_zeros() as usize].get_or_init(|| {
        let mut p = Plan { swaps: Vec::new(), sin: Vec::new(), cos: Vec::new() };
        let mut j = 0;
        for i in 1..n {
            let mut bit = n >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
            if i < j {
                p.swaps.push((i as u32, j as u32));
            }
        }
        let mut len = 2;
        while len <= n {
            let step = -2.0 * PI / len as f32;
            for k in 0..len / 2 {
                // Both in one block, or Apple's __sincosf_stret becomes sinf + cosf: other bits.
                let (s, c) = std::hint::black_box((step * k as f32).sin_cos());
                p.sin.push(s);
                p.cos.push(c);
            }
            len <<= 1;
        }
        p
    })
}

/// In-place radix-2 FFT of `re` + i`im` (length a power of two).
pub fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    debug_assert!(n.is_power_of_two() && im.len() == n);
    if n < 2 {
        return;
    }
    let p = plan(n);
    for &(i, j) in &p.swaps {
        re.swap(i as usize, j as usize);
        im.swap(i as usize, j as usize);
    }
    let mut half = 1;
    while half < n {
        let (sin, cos) = (&p.sin[half - 1..2 * half - 1], &p.cos[half - 1..2 * half - 1]);
        for (re, im) in re.chunks_exact_mut(2 * half).zip(im.chunks_exact_mut(2 * half)) {
            let (ra, rb) = re.split_at_mut(half);
            let (ia, ib) = im.split_at_mut(half);
            for ((((ra, rb), ia), ib), (&s, &c)) in ra.iter_mut().zip(rb).zip(ia).zip(ib).zip(sin.iter().zip(cos)) {
                let (tr, ti) = (*rb * c - *ib * s, *rb * s + *ib * c);
                *rb = *ra - tr;
                *ib = *ia - ti;
                *ra += tr;
                *ia += ti;
            }
        }
        half *= 2;
    }
}

/// A spectrum on `bands` log-spaced frequencies from `lo` to `hi` Hz, in dB (a sine at full
/// scale reads about 0 dB), smoothed over `1/smooth` octave and falling at `decay_db_s`.
pub struct Spectrum {
    pub lo: f32,
    pub hi: f32,
    /// Band levels in dB, low to high.
    pub db: Vec<f32>,
    window: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    smooth: f32,
    decay_db_s: f32,
    bins: (f32, Vec<(usize, usize)>),
    /// The windowed samples of both channels behind `level`.
    last: [Vec<f32>; 2],
    level: Vec<f32>,
}

pub const SPECTRUM_FLOOR: f32 = -120.0;

impl Spectrum {
    pub fn new(size: usize, bands: usize, lo: f32, hi: f32) -> Self {
        let size = size.next_power_of_two();
        let window = (0..size).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / size as f32).cos()).collect();
        Self { lo, hi, db: vec![SPECTRUM_FLOOR; bands], window, re: vec![0.0; size], im: vec![0.0; size], smooth: 6.0, decay_db_s: 40.0, bins: (f32::NAN, Vec::new()), last: Default::default(), level: Vec::new() }
    }

    /// No peak hold: every update reads the newest window as it is (for comparing two spectra).
    pub fn instant(mut self) -> Self {
        self.decay_db_s = f32::INFINITY;
        self
    }

    /// The frequency of band `i`.
    pub fn freq(&self, i: usize) -> f32 {
        let n = self.db.len().max(2) - 1;
        self.lo * (self.hi / self.lo).powf(i as f32 / n as f32)
    }

    /// Takes the newest samples and updates the bands: at each frequency the louder of the two channels, so
    /// what only one of them or only the stereo sides carry shows too.
    pub fn update(&mut self, left: &[f32], right: Option<&[f32]>, sample_rate: f32, dt: f32) {
        let size = self.re.len();
        let take = left.len().min(size);
        let off = left.len() - take;
        // Two real signals in one FFT: left as its real part, right as its imaginary part.
        match right {
            Some(r) if take == size && r.len() >= left.len() => {
                for ((((re, im), w), l), r) in self.re.iter_mut().zip(&mut self.im).zip(&self.window).zip(&left[off..]).zip(&r[off..]) {
                    (*re, *im) = (l * w, r * w);
                }
            }
            _ => {
                for i in 0..size {
                    let (l, r) = if i < size - take {
                        (0.0, 0.0)
                    } else {
                        let j = off + i - (size - take);
                        (left[j], right.and_then(|r| r.get(j)).copied().unwrap_or(0.0))
                    };
                    (self.re[i], self.im[i]) = (l * self.window[i], r * self.window[i]);
                }
            }
        }
        // Same rate and windowed bits mean the FFT and every band level are identical; only the decay moves db.
        let differs = |last: &[f32], now: &[f32]| last.len() != now.len() || last.iter().zip(now).fold(0, |d, (a, b)| d | (a.to_bits() ^ b.to_bits())) != 0;
        let same = self.bins.0 == sample_rate && !differs(&self.last[0], &self.re) && !differs(&self.last[1], &self.im);
        let fall = self.decay_db_s * dt.max(0.0);
        if same {
            for (db, &level) in self.db.iter_mut().zip(&self.level) {
                *db = if level >= *db { level } else { (*db - fall).max(level) };
            }
            return;
        }
        self.last[0].clone_from(&self.re);
        self.last[1].clone_from(&self.im);
        self.level.resize(self.db.len(), 0.0);
        fft(&mut self.re, &mut self.im);
        // Power per bin, scaled so a full-scale sine reads 0 dB (Hann has gain 0.5). With a = X[k] and
        // b = X[size - k] the left channel has |a + conj b|^2 / 4 and the right one |a - conj b|^2 / 4.
        let norm = 4.0 / (size as f32 * size as f32);
        let half = size / 2;
        let bin_hz = sample_rate / size as f32;
        if self.bins.0 != sample_rate {
            let width = 2f32.powf(0.5 / self.smooth);
            let bins = (0..self.db.len())
                .map(|b| {
                    let f = self.freq(b);
                    let (lo, hi) = (((f / width) / bin_hz).floor() as usize, ((f * width) / bin_hz).ceil() as usize);
                    let (lo, hi) = (lo.clamp(1, half - 1), hi.clamp(1, half - 1));
                    (lo, hi.max(lo))
                })
                .collect();
            self.bins = (sample_rate, bins);
        }
        for b in 0..self.db.len() {
            let (lo, hi) = self.bins.1[b];
            let mut p = 0.0f32;
            for k in lo..=hi {
                let (a, b) = ((self.re[k], self.im[k]), (self.re[size - k], self.im[size - k]));
                p = p.max(a.0 * a.0 + a.1 * a.1 + b.0 * b.0 + b.1 * b.1 + 2.0 * (a.0 * b.0 - a.1 * b.1).abs());
            }
            let level = (10.0 * (p * norm).max(1e-14).log10()).max(SPECTRUM_FLOOR);
            self.level[b] = level;
            let old = self.db[b];
            self.db[b] = if level >= old { level } else { (old - fall).max(level) };
        }
    }

    pub fn clear(&mut self) {
        self.db.fill(SPECTRUM_FLOOR);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_scale_sine_reads_near_zero_at_its_frequency() {
        let sr = 48_000.0;
        let x: Vec<f32> = (0..4096).map(|i| (2.0 * PI * 1000.0 * i as f32 / sr).sin()).collect();
        let mut s = Spectrum::new(4096, 120, 20.0, 20_000.0);
        s.update(&x, None, sr, 0.0);
        let (i, peak) = s.db.iter().enumerate().fold((0, f32::MIN), |m, (i, &v)| if v > m.1 { (i, v) } else { m });
        assert!((s.freq(i) / 1000.0 - 1.0).abs() < 0.1, "peak at {} Hz", s.freq(i));
        assert!(peak > -2.0 && peak < 1.0, "peak {peak} dB");
        let far = s.db[s.db.len() - 5];
        assert!(far < -60.0, "far band {far}");
    }

    /// Sound in one channel only, or only in the stereo sides (opposite signals), reads like the same sound in both.
    #[test]
    fn one_channel_and_the_sides_read_like_both() {
        let sr = 48_000.0;
        let tone = |hz: f32, gain: f32| -> Vec<f32> { (0..4096).map(|i| gain * (2.0 * PI * hz * i as f32 / sr).sin()).collect() };
        let read = |l: &[f32], r: &[f32], hz: f32| {
            let mut s = Spectrum::new(4096, 120, 20.0, 20_000.0);
            s.update(l, Some(r), sr, 0.0);
            (0..120).filter(|&i| (s.freq(i) / hz - 1.0).abs() < 0.1).map(|i| s.db[i]).fold(SPECTRUM_FLOOR, f32::max)
        };
        let (x, minus, none, other) = (tone(1000.0, 0.5), tone(1000.0, -0.5), vec![0.0; 4096], tone(5000.0, 0.05));
        let both = read(&x, &x, 1000.0);
        assert!((both + 6.0).abs() < 1.0, "both: {both} dB");
        for (what, l, r) in [("left", &x, &none), ("right", &none, &x), ("sides", &x, &minus), ("another tone right", &x, &other)] {
            let level = read(l, r, 1000.0);
            assert!((level - both).abs() < 0.01, "{what}: {level} dB, both: {both} dB");
        }
        let quiet = read(&x, &other, 5000.0);
        assert!((quiet - both + 20.0).abs() < 0.1, "5 kHz, 20 dB softer, on the right only: {quiet} dB");
    }

    /// Reference implementation of the old FFT (before precomputed plan) for bit-identical comparison.
    fn fft_old(re: &mut [f32], im: &mut [f32]) {
        let n = re.len();
        debug_assert!(n.is_power_of_two() && im.len() == n);
        let mut j = 0;
        for i in 1..n {
            let mut bit = n >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j |= bit;
            if i < j {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let step = -2.0 * PI / len as f32;
            for k in 0..len / 2 {
                let (s, c) = (step * k as f32).sin_cos();
                for start in (0..n).step_by(len) {
                    let (a, b) = (start + k, start + k + len / 2);
                    let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            len <<= 1;
        }
    }

    #[test]
    fn fft_bit_identical_to_old() {
        for size in [16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192] {
            // Deterministic pseudo-random input.
            let mut re: Vec<f32> = (0..size).map(|i| (i as f32 * 0.12345).sin() * 0.5).collect();
            let mut im: Vec<f32> = (0..size).map(|i| (i as f32 * 0.6789).cos() * 0.25).collect();
            let mut re_old = re.clone();
            let mut im_old = im.clone();
            fft(&mut re, &mut im);
            fft_old(&mut re_old, &mut im_old);
            for i in 0..size {
                assert_eq!(re[i].to_bits(), re_old[i].to_bits(), "re[{}] at size {}: new={:?} old={:?}", i, size, re[i], re_old[i]);
                assert_eq!(im[i].to_bits(), im_old[i].to_bits(), "im[{}] at size {}: new={:?} old={:?}", i, size, im[i], im_old[i]);
            }
        }
    }

    /// Spectrum::update without precomputed tables and without skipping, kept to compare bits against.
    struct Old {
        lo: f32,
        hi: f32,
        db: Vec<f32>,
        window: Vec<f32>,
        re: Vec<f32>,
        im: Vec<f32>,
        smooth: f32,
        decay_db_s: f32,
    }

    impl Old {
        fn new(size: usize, bands: usize, lo: f32, hi: f32) -> Self {
            let size = size.next_power_of_two();
            let window = (0..size).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / size as f32).cos()).collect();
            Self { lo, hi, db: vec![SPECTRUM_FLOOR; bands], window, re: vec![0.0; size], im: vec![0.0; size], smooth: 6.0, decay_db_s: 40.0 }
        }

        fn freq(&self, i: usize) -> f32 {
            let n = self.db.len().max(2) - 1;
            self.lo * (self.hi / self.lo).powf(i as f32 / n as f32)
        }

        fn update(&mut self, left: &[f32], right: Option<&[f32]>, sample_rate: f32, dt: f32) {
            let size = self.re.len();
            let take = left.len().min(size);
            let off = left.len() - take;
            for i in 0..size {
                let (l, r) = if i < size - take {
                    (0.0, 0.0)
                } else {
                    let j = off + i - (size - take);
                    (left[j], right.and_then(|r| r.get(j)).copied().unwrap_or(0.0))
                };
                (self.re[i], self.im[i]) = (l * self.window[i], r * self.window[i]);
            }
            fft_old(&mut self.re, &mut self.im);
            let norm = 4.0 / (size as f32 * size as f32);
            let half = size / 2;
            let bin_hz = sample_rate / size as f32;
            let fall = self.decay_db_s * dt.max(0.0);
            for b in 0..self.db.len() {
                let f = self.freq(b);
                let width = 2f32.powf(0.5 / self.smooth);
                let (lo, hi) = (((f / width) / bin_hz).floor() as usize, ((f * width) / bin_hz).ceil() as usize);
                let (lo, hi) = (lo.clamp(1, half - 1), hi.clamp(1, half - 1));
                let mut p = 0.0f32;
                for k in lo..=hi.max(lo) {
                    let (a, b) = ((self.re[k], self.im[k]), (self.re[size - k], self.im[size - k]));
                    p = p.max(a.0 * a.0 + a.1 * a.1 + b.0 * b.0 + b.1 * b.1 + 2.0 * (a.0 * b.0 - a.1 * b.1).abs());
                }
                let level = (10.0 * (p * norm).max(1e-14).log10()).max(SPECTRUM_FLOOR);
                let old = self.db[b];
                self.db[b] = if level >= old { level } else { (old - fall).max(level) };
            }
        }
    }

    #[test]
    fn spectrum_update_matches_old_by_bits() {
        let sr = 48_000.0;
        let size = 4096;
        let bands = 96;
        let tone = |hz: f32, phase: f32| -> Vec<f32> { (0..size).map(|i| (2.0 * PI * hz * i as f32 / sr + phase).sin()).collect() };
        let a = [tone(440.0, 0.0), tone(440.0, 0.7)];
        let b = [tone(5_000.0, 0.0), tone(120.0, 1.3)];
        // Against `a` only the right channel is new.
        let c = [a[0].clone(), b[1].clone()];
        let steps: [&[Vec<f32>; 2]; 6] = [&a, &a, &b, &b, &a, &c];
        for dt in [1.0 / 60.0, 0.0] {
            for stereo in [false, true] {
                let mut s = Spectrum::new(size, bands, 20.0, 20_000.0);
                let mut old = Old::new(size, bands, 20.0, 20_000.0);
                for (step, x) in steps.iter().enumerate() {
                    let left = x[0].as_slice();
                    let right = stereo.then_some(x[1].as_slice());
                    s.update(left, right, sr, dt);
                    old.update(left, right, sr, dt);
                    for b in 0..bands {
                        assert_eq!(s.db[b].to_bits(), old.db[b].to_bits(), "dt {dt} stereo {stereo} step {step} band {b}");
                    }
                }
            }
        }
    }

    #[test]
    fn zero_rate_then_normal_rate() {
        let x: Vec<f32> = (0..256).map(|i| (i as f32 * 0.1).sin()).collect();
        let mut s = Spectrum::new(256, 32, 20.0, 20_000.0);
        s.update(&x, None, 0.0, 1.0 / 60.0);
        s.update(&x, None, 48_000.0, 1.0 / 60.0);
        assert!(s.db.iter().all(|v| v.is_finite()));
    }
}
