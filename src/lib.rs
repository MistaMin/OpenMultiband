// Copyright (c) 2026 Marcos Quirino Deida
//! OpenMultiband: 1-to-6-band Linkwitz-Riley multiband dynamics processor built from OpenDynamics.
//!
//! ```text
//! in -> Input Gain -> Linkwitz-Riley Crossover (1..=6 bands, 12/24/48 dB/oct)
//!    -> per band: Decompressor -> Gate/Expander -> Compressor -> De-Expander
//!                 -> Band Latency Align -> Band Gain / Bypass / Solo / Mute
//!    -> Band Sum -> Global Broadband Limiter -> Output Gain -> Delta -> Auto Gain -> out
//! ```
//!
//! Every band aligns to the longest active band's latency before summing so crossovers stay
//! phase-coherent even when bands use different look-ahead times. The dry reference passes
//! through a matched all-pass chain and the total latency delay so Delta mode nulls to silence
//! at unity across all band counts and slopes.

mod autogain;
pub mod crossover;
mod shared;
mod ui;

use std::sync::{Arc, LazyLock};

use crossover::{Crossover, Slope, DEFAULT_FREQS, FREQ_MAX, FREQ_MIN, SLOPE_LABELS};
use olm_api::{Kind, Module, ParamDesc};
use openplugin::core::EditorState;
use openplugin::prelude::*;

pub use crossover::{MAX_BANDS, MAX_SPLITS};
pub use shared::Shared;
pub use ui::make_editor;

/// Four dynamics sections per band, in their stable parameter index order.
pub const BAND_SECTIONS: usize = 4;
/// Processing and tab order within each band: Decompressor -> Gate/Expander -> Compressor -> De-Expander.
pub const BAND_CHAIN: [usize; BAND_SECTIONS] = [3, 0, 1, 2];
pub const BAND_SECTION_KEYS: [(&str, &str, &str, bool); BAND_SECTIONS] = [
    ("gate", "Gate / Expander", "Gate", false),
    ("comp", "Compressor", "Comp", true),
    ("deexp", "De-Expander", "DeExp", false),
    ("decomp", "Decompressor", "DeComp", false),
];
pub const BAND_COUNT_CHOICES: &[&str] = &["1", "2", "3", "4", "5", "6"];

// Global & crossover parameter indices.
pub const P_INPUT: usize = 0;
pub const P_OUTPUT: usize = 1;
pub const P_ZERO_LATENCY: usize = 2;
pub const P_AUTO_GAIN: usize = 3;
pub const P_DELTA: usize = 4;
pub const P_BAND_COUNT: usize = 5;
pub const P_XOVER_SLOPE: usize = 6;
pub const P_XOVER_BASE: usize = 7; // 5 crossover frequencies: 7..12

/// Parameter indices for one dynamics section.
pub struct SectionInfo {
    pub key: &'static str,
    pub label: &'static str,
    pub on: usize,
    pub base: usize,
    pub count: usize,
}

/// Parameter indices for one band.
pub struct BandInfo {
    pub index: usize,
    pub gain: usize,
    pub solo: usize,
    pub mute: usize,
    pub bypass: usize,
    pub sections: [SectionInfo; BAND_SECTIONS],
}

pub struct ParamLayout {
    pub limiter: SectionInfo,
    pub bands: [BandInfo; MAX_BANDS],
}

fn band_modules() -> [Box<dyn Module>; BAND_SECTIONS] {
    [
        Box::new(dynamics::Gate::default()),
        Box::new(dynamics::Compressor::default()),
        Box::new(dyn_deexpand::DeExpander::default()),
        Box::new(dyn_decompress::Decompressor::default()),
    ]
}

/// Decompressor ceiling starts off because the global Master Limiter sits after the band sum.
fn default_for(key: &str, d: &ParamDesc) -> f32 {
    match (key, d.id) {
        ("decomp", "ceilingOn") => 0.0,
        _ => d.default,
    }
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

/// Every dB and ratio parameter with whole-number ends moves in whole steps (standing house rule).
fn whole_steps(d: &ParamDesc) -> u32 {
    let whole = |v: f32| (v - v.round()).abs() < 1e-6;
    match d.kind {
        Kind::Db | Kind::Ratio if d.steps == 0 && whole(d.min) && whole(d.max) => (d.max - d.min).round() as u32 + 1,
        _ => d.steps,
    }
}

fn info_for(id_prefix: &str, name_prefix: &str, group: &'static str, sec_key: &str, d: &ParamDesc) -> ParamInfo {
    let unit = match d.kind {
        Kind::Db => Unit::Db,
        Kind::Ms => Unit::Ms,
        Kind::Hz => Unit::Hz,
        Kind::Percent => Unit::Percent,
        Kind::Ratio => Unit::Ratio,
        Kind::Plain => Unit::None,
        Kind::Toggle => Unit::Toggle,
        Kind::Choice(_) => Unit::Choice,
    };
    let mut info = ParamInfo::new(
        leak(format!("{id_prefix}.{}", d.id)),
        leak(format!("{name_prefix} {}", d.name)),
        d.min,
        d.max,
        default_for(sec_key, d),
        unit,
    )
    .with_steps(whole_steps(d))
    .with_group(group);
    if d.log {
        info = info.with_taper(Taper::Log);
    }
    if let Kind::Choice(labels) = d.kind {
        info = info.with_choices(labels);
    }
    info
}

static TABLE: LazyLock<(Vec<ParamInfo>, ParamLayout)> = LazyLock::new(|| {
    let mut params = vec![
        ParamInfo::new("input", "Input Gain", -24.0, 24.0, 0.0, Unit::Db).with_steps(49).with_group("Global"),
        ParamInfo::new("output", "Output Gain", -24.0, 24.0, 0.0, Unit::Db).with_steps(49).with_group("Global"),
        ParamInfo::new("zeroLatency", "Zero Latency", 0.0, 1.0, 0.0, Unit::Toggle).with_group("Global"),
        ParamInfo::new("autoGain", "Auto Gain", 0.0, 1.0, 0.0, Unit::Toggle).with_group("Global"),
        ParamInfo::new("delta", "Delta", 0.0, 1.0, 0.0, Unit::Toggle).with_group("Global"),
        ParamInfo::new("bandCount", "Bands", 0.0, (MAX_BANDS - 1) as f32, 3.0, Unit::Choice)
            .with_choices(BAND_COUNT_CHOICES)
            .with_steps(MAX_BANDS as u32)
            .with_group("Crossover"),
        ParamInfo::new("xoverSlope", "Crossover Slope", 0.0, (SLOPE_LABELS.len() - 1) as f32, 1.0, Unit::Choice)
            .with_choices(SLOPE_LABELS)
            .with_steps(SLOPE_LABELS.len() as u32)
            .with_group("Crossover"),
    ];
    for (k, &def) in DEFAULT_FREQS.iter().enumerate() {
        let n = k + 1;
        params.push(
            ParamInfo::new(leak(format!("xover{n}")), leak(format!("Crossover {n}")), FREQ_MIN, FREQ_MAX, def, Unit::Hz)
                .with_taper(Taper::Log)
                .with_group("Crossover"),
        );
    }

    // Global Master Limiter (after band sum).
    let lim_mod = dynamics::Limiter::default();
    let lim_on = params.len();
    params.push(ParamInfo::new("limit.on", "Limiter On", 0.0, 1.0, 1.0, Unit::Toggle).with_group("Master Limiter"));
    let lim_base = params.len();
    for d in lim_mod.params() {
        params.push(info_for("limit", "Limiter", "Master Limiter", "limit", d));
    }
    let limiter = SectionInfo { key: "limit", label: "Master Limiter", on: lim_on, base: lim_base, count: lim_mod.params().len() };

    // Per-band controls & 4-section dynamics chains.
    let template_mods = band_modules();
    let mut bands_vec = Vec::with_capacity(MAX_BANDS);
    for b in 0..MAX_BANDS {
        let bn = b + 1;
        let grp = leak(format!("Band {bn}"));
        let gain = params.len();
        params.push(ParamInfo::new(leak(format!("b{bn}.gain")), leak(format!("Band {bn} Gain")), -24.0, 24.0, 0.0, Unit::Db).with_steps(49).with_group(grp));
        let solo = params.len();
        params.push(ParamInfo::new(leak(format!("b{bn}.solo")), leak(format!("Band {bn} Solo")), 0.0, 1.0, 0.0, Unit::Toggle).with_group(grp));
        let mute = params.len();
        params.push(ParamInfo::new(leak(format!("b{bn}.mute")), leak(format!("Band {bn} Mute")), 0.0, 1.0, 0.0, Unit::Toggle).with_group(grp));
        let bypass = params.len();
        params.push(ParamInfo::new(leak(format!("b{bn}.bypass")), leak(format!("Band {bn} Bypass")), 0.0, 1.0, 0.0, Unit::Toggle).with_group(grp));

        let mut secs_vec = Vec::with_capacity(BAND_SECTIONS);
        for ((key, label, short_name, def_on), m) in BAND_SECTION_KEYS.iter().zip(template_mods.iter()) {
            // A "/" in a host group path starts a subgroup: "Gate / Expander" -> "Gate & Expander".
            let sec_grp = leak(format!("Band {bn} {}", label.replace(" / ", " & ")));
            let on_idx = params.len();
            params.push(
                ParamInfo::new(leak(format!("b{bn}.{key}.on")), leak(format!("B{bn} {short_name} On")), 0.0, 1.0, f32::from(u8::from(*def_on)), Unit::Toggle)
                    .with_group(sec_grp),
            );
            let base = params.len();
            let id_prefix = format!("b{bn}.{key}");
            let name_prefix = format!("B{bn} {short_name}");
            for d in m.params() {
                params.push(info_for(&id_prefix, &name_prefix, sec_grp, key, d));
            }
            secs_vec.push(SectionInfo { key, label, on: on_idx, base, count: m.params().len() });
        }
        let sections: [SectionInfo; BAND_SECTIONS] = secs_vec.try_into().ok().expect("4 sections");
        bands_vec.push(BandInfo { index: b, gain, solo, mute, bypass, sections });
    }
    let bands: [BandInfo; MAX_BANDS] = bands_vec.try_into().ok().expect("6 bands");
    (params, ParamLayout { limiter, bands })
});

pub static LAYOUT: LazyLock<&'static ParamLayout> = LazyLock::new(|| &TABLE.1);

pub static INFO: LazyLock<PluginInfo> = LazyLock::new(|| {
    PluginInfo::new("com.opengrid.openmultiband", "OpenMultiband", "OpenGrid", env!("CARGO_PKG_VERSION"), Category::Dynamics, &TABLE.0)
        .with_url("https://github.com/MistaMin/OpenMultiband")
        .with_editor(true)
});

/// A CLAP host selects one by its place here, and may save that number. REAPER 7.79 always selects 0, so 0 has the
/// sidechain. 1 and 2 are what they were in 1.0.1, which is why the stereo sidechain is there twice.
static LAYOUTS: &[IoConfig] = &[
    IoConfig { input: SpeakerLayout::Stereo, output: SpeakerLayout::Stereo, sidechain: Some(SpeakerLayout::Stereo) },
    IoConfig { input: SpeakerLayout::Stereo, output: SpeakerLayout::Stereo, sidechain: Some(SpeakerLayout::Stereo) },
    IoConfig { input: SpeakerLayout::Stereo, output: SpeakerLayout::Stereo, sidechain: Some(SpeakerLayout::Mono) },
    IoConfig::STEREO,
];

/// Max latency any band's 4-section chain can add: four 10 ms look-aheads + the 1.5 ms
/// decompressor ceiling, 0.5 ms for their rounding, + the true-peak FIR's fixed samples.
fn max_latency_samples(sr: f32) -> usize {
    (42.0 * 1e-3 * sr).ceil() as usize + dyn_decompress::TP_DELAY
}
/// Reported tail: worst-case crossover (all splits at 20 Hz, 48 dB/oct, 6 bands) rings ~490 ms to -90 dBFS.
const TAIL_MS: f32 = 600.0;
const FADE_MS: f32 = 10.0;
/// Fade out and back in around topology switches (Zero Latency, band count, slope).
const DIP_MS: f32 = 5.0;
const DELTA_GLIDE_MS: f32 = 50.0;

#[derive(Default)]
struct Delay {
    buf: Vec<f32>,
    pos: usize,
}

impl Delay {
    fn alloc(&mut self, len: usize) {
        self.buf = vec![0.0; len.max(1)];
        self.pos = 0;
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
    }

    /// `push` over a block whose delayed samples nobody reads: stores `x` only.
    #[inline]
    fn feed(&mut self, mut x: &[f32], d: usize) {
        let n = self.buf.len();
        if n == 0 || d == 0 {
            return;
        }
        if x.len() <= 8 {
            // Short blocks: the copy below costs more than a plain loop.
            for v in x {
                self.buf[self.pos] = *v;
                self.pos = if self.pos + 1 == n { 0 } else { self.pos + 1 };
            }
            return;
        }
        while !x.is_empty() {
            let m = x.len().min(n - self.pos);
            self.buf[self.pos..self.pos + m].copy_from_slice(&x[..m]);
            self.pos = (self.pos + m) % n;
            x = &x[m..];
        }
    }

    /// `push` over a block, in place: `x` becomes the delayed samples and the ring keeps the input.
    #[inline]
    fn run(&mut self, x: &mut [f32], d: usize) {
        let n = self.buf.len();
        if n == 0 || d == 0 {
            return;
        }
        let d = d.min(n - 1);
        if d == 0 {
            // One slot: the delayed sample is the one just stored.
            self.feed(x, 1);
            return;
        }
        if x.len() <= 16 {
            // Short blocks: the copies below cost more than a plain loop.
            for v in x.iter_mut() {
                let r = if self.pos >= d { self.pos - d } else { self.pos + n - d };
                self.buf[self.pos] = *v;
                *v = self.buf[r];
                self.pos = if self.pos + 1 == n { 0 } else { self.pos + 1 };
            }
            return;
        }
        let mut tmp = [0.0f32; 64];
        let mut i = 0;
        while i < x.len() {
            let w = (self.pos + i) % n;
            let r = (w + n - d) % n;
            // Reads come before writes within a step, so a step may not reach past d samples.
            let m = (x.len() - i).min(d).min(n - w).min(n - r).min(tmp.len());
            tmp[..m].copy_from_slice(&self.buf[r..r + m]);
            self.buf[w..w + m].copy_from_slice(&x[i..i + m]);
            x[i..i + m].copy_from_slice(&tmp[..m]);
            i += m;
        }
        self.pos = (self.pos + x.len()) % n;
    }
}

// max(m, |x|) over a block: order does not matter for a maximum, so lanes give the same bits.
#[inline]
fn peak(m: f32, x: &[f32]) -> f32 {
    if x.len() < 8 {
        return x.iter().fold(m, |m, v| m.max(v.abs()));
    }
    let mut lanes = [m; 8];
    let (chunks, rest) = x.as_chunks::<8>();
    for c in chunks {
        for (l, v) in lanes.iter_mut().zip(c) {
            let v = v.abs();
            *l = if v > *l { v } else { *l };
        }
    }
    let rest = rest.iter().fold(m, |m, v| m.max(v.abs()));
    lanes.iter().fold(rest, |m, v| m.max(*v))
}

#[cfg(test)]
mod delay_block_tests {
    use super::{peak, Delay};

    /// The per-sample ring that `feed` and `run` replace.
    fn push(d: &mut Delay, x: f32, lat: usize) -> f32 {
        let n = d.buf.len();
        if n == 0 || lat == 0 {
            return x;
        }
        d.buf[d.pos] = x;
        let r = d.buf[(d.pos + n - lat.min(n - 1)) % n];
        d.pos = (d.pos + 1) % n;
        r
    }

    fn bits(v: &[f32]) -> Vec<u32> {
        v.iter().map(|x| x.to_bits()).collect()
    }

    #[test]
    fn block_ring_matches_per_sample_ring() {
        let mut seed = 1u32;
        let mut rnd = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            seed >> 8
        };
        for len in [1usize, 2, 3, 7, 64, 65, 100, 500] {
            for lat in [0usize, 1, 2, 5, 63, 64, 65, 200, 499, 600] {
                let (mut want, mut run, mut feed) = (Delay::default(), Delay::default(), Delay::default());
                want.alloc(len);
                run.alloc(len);
                feed.alloc(len);
                for turn in 0..40 {
                    // Every other block ends beside a border of the short paths, so they are crossed both ways.
                    let m = if turn % 2 == 0 { rnd() % 300 } else { [1, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65][rnd() as usize % 13] } as usize;
                    let xs: Vec<f32> = (0..m).map(|_| (rnd() % 2001) as f32 - 1000.0).collect();
                    let expect: Vec<f32> = xs.iter().map(|&x| push(&mut want, x, lat)).collect();
                    let mut got = xs.clone();
                    run.run(&mut got, lat);
                    feed.feed(&xs, lat);
                    assert_eq!(bits(&got), bits(&expect), "run out: len {len} lat {lat}");
                    assert_eq!((bits(&run.buf), run.pos), (bits(&want.buf), want.pos), "run state: len {len} lat {lat}");
                    assert_eq!((bits(&feed.buf), feed.pos), (bits(&want.buf), want.pos), "feed state: len {len} lat {lat}");
                }
            }
        }
    }

    #[test]
    fn block_peak_matches_per_sample_peak() {
        let mut seed = 1u32;
        for m in [0.0f32, 500.0] {
            for len in (0..70).chain(0..70).chain([300, 1, 7, 8, 9]) {
                let xs: Vec<f32> = (0..len).map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    ((seed >> 8) % 2001) as f32 - 1000.0
                }).collect();
                let want = xs.iter().fold(m, |m, x| m.max(x.abs()));
                assert_eq!(peak(m, &xs).to_bits(), want.to_bits(), "len {len} from {m}");
            }
        }
    }
}

struct Section {
    module: Box<dyn Module>,
    on: bool,
    fade: f32,
    dry: [Delay; 2],
    /// External key, delayed by this section's latency, so the sections after it get it in step with their audio.
    key: [Delay; 2],
}

impl Section {
    fn new(module: Box<dyn Module>) -> Self {
        Self { module, on: false, fade: 0.0, dry: Default::default(), key: Default::default() }
    }
}

struct BandState {
    sections: [Section; BAND_SECTIONS],
    gain_db: f32,
    gain: f32,
    gain_target: f32,
    solo: bool,
    mute: bool,
    bypass: bool,
    /// 0 = active, 1 = bypassed (10 ms crossfade).
    bypass_fade: f32,
    /// Smoothed audibility (0 = muted/non-soloed, 1 = audible).
    aud: f32,
    /// Delay to align this band's latency with the longest active band.
    align: [Delay; 2],
    /// Clean crossover band delayed by `max_band_lat` for click-free Band Bypass.
    dry_band: [Delay; 2],
}

impl BandState {
    fn new() -> Self {
        let sections: [Section; BAND_SECTIONS] = band_modules().into_iter().map(Section::new).collect::<Vec<_>>().try_into().ok().expect("4 sections");
        Self {
            sections,
            gain_db: 0.0,
            gain: 1.0,
            gain_target: 1.0,
            solo: false,
            mute: false,
            bypass: false,
            bypass_fade: 0.0,
            aud: 1.0,
            align: Default::default(),
            dry_band: Default::default(),
        }
    }

    fn latency(&self) -> usize {
        self.sections.iter().map(|s| s.module.latency()).sum()
    }
}
/// Crossover settle time: a band stack built for a new band count or slope runs this long before it is heard.
const RETOPO_SETTLE_MS: f32 = 9.0;
/// Settle time for a Zero Latency change that adds latency: the new stack runs this long before it is heard.
const SETTLE_MS: f32 = 50.0;

/// Milliseconds as whole samples.
fn ms_samples(ms: f32, sr: f32) -> usize {
    (ms * 1e-3 * sr).round() as usize
}

impl Delay {
    /// Reads the samples `lag - i` before the newest one into `out[i]`, without storing. `lag >= out.len()`.
    #[inline]
    fn peek(&self, lag: usize, out: &mut [f32]) {
        let n = self.buf.len();
        for (i, v) in out.iter_mut().enumerate() {
            *v = self.buf[(self.pos + n + i - lag) % n];
        }
    }

    /// Replaces `x` with the samples written `d` before each one, and stores them: the output repeats itself.
    #[inline]
    fn replay(&mut self, x: &mut [f32], d: usize) {
        let n = self.buf.len();
        for v in x.iter_mut() {
            let r = self.buf[(self.pos + n - d) % n];
            self.buf[self.pos] = r;
            self.pos = if self.pos + 1 == n { 0 } else { self.pos + 1 };
            *v = r;
        }
    }
}

/// A smoothed value that has stopped: one more step gives back the same bits.
/// At 1 or 2 samples asking costs more than the per-sample loop, hence `n > 2` at each use.
#[inline]
fn still(v: f32, target: f32, k: f32) -> bool {
    (v + (target - v) * k).to_bits() == v.to_bits()
}

impl Section {
    fn clear_lines(&mut self) {
        for d in self.dry.iter_mut().chain(self.key.iter_mut()) {
            d.clear();
        }
    }
}

impl BandState {
    fn clear_lines(&mut self) {
        for s in &mut self.sections {
            s.clear_lines();
        }
        for d in self.align.iter_mut().chain(self.dry_band.iter_mut()) {
            d.clear();
        }
    }
}

/// Applies a per-band control to one band stack. False if `index` is not a band control.
fn set_band_param(bands: &mut [BandState; MAX_BANDS], index: usize, value: f32) -> bool {
    for (b, bl) in bands.iter_mut().zip(LAYOUT.bands.iter()) {
        if index == bl.gain {
            b.gain_db = value;
            b.gain_target = db_to_gain(value);
            return true;
        }
        if index == bl.solo {
            b.solo = value >= 0.5;
            return true;
        }
        if index == bl.mute {
            b.mute = value >= 0.5;
            return true;
        }
        if index == bl.bypass {
            b.bypass = value >= 0.5;
            return true;
        }
        for (s, sl) in b.sections.iter_mut().zip(bl.sections.iter()) {
            if index == sl.on {
                s.on = value >= 0.5;
                return true;
            }
            if (sl.base..sl.base + sl.count).contains(&index) {
                s.module.set_param(index - sl.base, value);
                return true;
            }
        }
    }
    false
}

/// Borrows the source chain for reading and the destination chain for writing (`src != dst`).
fn two_chains(chains: &mut [Chain; 2], src: usize, dst: usize) -> (&Chain, &mut Chain) {
    let (lo, hi) = chains.split_at_mut(1);
    if src < dst { (&lo[0], &mut hi[0]) } else { (&hi[0], &mut lo[0]) }
}

/// One complete band stack: its crossover, its bands, and the topology it was built for.
struct Chain {
    crossover: Crossover,
    bands: [BandState; MAX_BANDS],
    zero: bool,
    bands_active: usize,
    slope: Slope,
}

impl Chain {
    fn new() -> Self {
        Self { crossover: Crossover::default(), bands: std::array::from_fn(|_| BandState::new()), zero: false, bands_active: 4, slope: Slope::Db24 }
    }

    fn prepare(&mut self, sr: f32, max_block: usize, dry_len: usize) {
        self.crossover.prepare(sr);
        for b in &mut self.bands {
            for s in &mut b.sections {
                s.module.prepare(sr, max_block);
                for d in s.dry.iter_mut().chain(s.key.iter_mut()) {
                    d.alloc(dry_len);
                }
            }
            for d in b.align.iter_mut().chain(b.dry_band.iter_mut()) {
                d.alloc(dry_len);
            }
        }
    }

    /// Gains, bypass and section fades land on their targets (a pass after prepare or reset starts the same).
    fn snap_fades(&mut self) {
        for b in &mut self.bands {
            b.gain = b.gain_target;
            b.bypass_fade = if b.bypass { 1.0 } else { 0.0 };
            for s in &mut b.sections {
                s.fade = if s.on { 1.0 } else { 0.0 };
            }
        }
    }

    /// Takes the topology: each module resets and every delay line clears, so nothing of an earlier use is heard.
    fn configure_bands(&mut self, zero: bool, bands: usize, slope: Slope) {
        self.zero = zero;
        self.bands_active = bands;
        self.slope = slope;
        for b in 0..MAX_BANDS {
            self.configure_band(b, zero);
        }
    }

    /// One band of `configure_bands`. A switch runs these while the heard stack plays alone, a few bands per callback.
    fn configure_band(&mut self, b: usize, zero: bool) {
        let band = &mut self.bands[b];
        for s in &mut band.sections {
            s.module.set_zero_latency(zero);
            s.module.reset();
        }
        band.clear_lines();
    }

    fn latency(&self) -> usize {
        (0..self.bands_active).map(|b| self.bands[b].latency()).max().unwrap_or(0)
    }
}

/// Per-block buffers shared by both chains. A chain runs to its end before the next one starts.
#[derive(Default)]
struct Scratch {
    band_l: [Vec<f32>; MAX_BANDS],
    band_r: [Vec<f32>; MAX_BANDS],
    band_dry_l: Vec<f32>,
    band_dry_r: Vec<f32>,
    sec_dry: [Vec<f32>; 2],
    sec_key: [Vec<f32>; 2],
    view: [f32; 16],
}

impl Scratch {
    fn new(m: usize) -> Self {
        Self {
            band_l: std::array::from_fn(|_| vec![0.0; m]),
            band_r: std::array::from_fn(|_| vec![0.0; m]),
            band_dry_l: vec![0.0; m],
            band_dry_r: vec![0.0; m],
            sec_dry: [vec![0.0; m], vec![0.0; m]],
            sec_key: [vec![0.0; m], vec![0.0; m]],
            view: [0.0; 16],
        }
    }
}

/// Runs one chain over a block: the crossover, the four sections of each band, and the band sum into `out`.
/// `ref_out` receives the chain's phase reference. `report` says whether its meters go to the host UI.
#[allow(clippy::too_many_arguments)]
fn run_chain(
    ch: &mut Chain,
    sc: &mut Scratch,
    shared: &Shared,
    input: [&[f32]; 2],
    key: Option<[&[f32]; 2]>,
    out: &mut [Vec<f32>; 2],
    ref_out: &mut [Vec<f32>; 2],
    report: bool,
    fade_step: f32,
    smooth: f32,
) {
    let n = input[0].len();
    let [ref_l, ref_r] = ref_out;
    // Split into 1..=6 bands plus matched all-pass phase reference.
    ch.crossover.split_block(input[0], input[1], &mut sc.band_l, &mut sc.band_r, &mut ref_l[..n], &mut ref_r[..n]);

    let max_band_lat = ch.latency();
    out[0][..n].fill(0.0);
    out[1][..n].fill(0.0);

    let active = ch.bands_active;
    let any_solo = (0..active).any(|b| ch.bands[b].solo);
    let step = fade_step;
    for b in 0..MAX_BANDS {
        if b >= active {
            if report {
                for si in 0..BAND_SECTIONS {
                    shared.band_section(b, si, [0.0; 2], [-200.0; 2], false);
                }
                shared.band_summary(b, 0.0, -200.0);
            }
            continue;
        }
        let band_lat = ch.bands[b].latency();
        let align_d = max_band_lat.saturating_sub(band_lat);
        let bl = &mut sc.band_l[b][..n];
        let br = &mut sc.band_r[b][..n];
        sc.band_dry_l[..n].copy_from_slice(bl);
        sc.band_dry_r[..n].copy_from_slice(br);

        let band = &mut ch.bands[b];
        let aud_target = if any_solo {
            if band.solo { 1.0 } else { 0.0 }
        } else if band.mute {
            0.0
        } else {
            1.0
        };

        let mut net_gain_db = 0.0f32;
        let skip_chain = band.bypass && band.bypass_fade >= 1.0;
        if skip_chain {
            // Fully bypassed: pass clean crossover band through max_band_lat alignment only.
            if report {
                for si in 0..BAND_SECTIONS {
                    shared.band_section(b, si, [0.0; 2], [-200.0; 2], false);
                }
            }
        } else {
            if !band.bypass && band.bypass_fade >= 1.0 {
                for s in &mut band.sections {
                    s.module.reset();
                }
                band.align[0].clear();
                band.align[1].clear();
            }
            // The key starts each band in step with its audio; each section then delays it by its latency, as the audio.
            if let Some([kl, kr]) = key {
                sc.sec_key[0][..n].copy_from_slice(kl);
                sc.sec_key[1][..n].copy_from_slice(kr);
            }
            for si in BAND_CHAIN {
                let s = &mut band.sections[si];
                let lat = s.module.latency();
                if !s.on && s.fade <= 0.0 {
                    s.dry[0].run(bl, lat);
                    s.dry[1].run(br, lat);
                    if key.is_some() {
                        s.key[0].run(&mut sc.sec_key[0][..n], lat);
                        s.key[1].run(&mut sc.sec_key[1][..n], lat);
                    }
                    if report {
                        shared.band_section(b, si, [0.0; 2], [-200.0; 2], false);
                    }
                    continue;
                }
                if s.on && s.fade <= 0.0 {
                    s.module.reset();
                }
                sc.sec_dry[0][..n].copy_from_slice(bl);
                sc.sec_dry[1][..n].copy_from_slice(br);
                match key {
                    Some(_) => s.module.process_keyed(bl, br, &sc.sec_key[0][..n], &sc.sec_key[1][..n]),
                    None => s.module.process_keyed(bl, br, &sc.sec_dry[0][..n], &sc.sec_dry[1][..n]),
                }
                if key.is_some() {
                    s.key[0].run(&mut sc.sec_key[0][..n], lat);
                    s.key[1].run(&mut sc.sec_key[1][..n], lat);
                }
                let target = if s.on { 1.0 } else { 0.0 };
                if target == 1.0 && s.fade == 1.0 {
                    // Fully on: the dry copy is never mixed in, only kept for later.
                    s.dry[0].feed(&sc.sec_dry[0][..n], lat);
                    s.dry[1].feed(&sc.sec_dry[1][..n], lat);
                } else {
                    s.dry[0].run(&mut sc.sec_dry[0][..n], lat);
                    s.dry[1].run(&mut sc.sec_dry[1][..n], lat);
                    for i in 0..n {
                        let (dl, dr) = (sc.sec_dry[0][i], sc.sec_dry[1][i]);
                        if s.fade != target {
                            s.fade = if s.fade < target { (s.fade + step).min(1.0) } else { (s.fade - step).max(0.0) };
                        }
                        if s.fade < 1.0 {
                            bl[i] = dl + (bl[i] - dl) * s.fade;
                            br[i] = dr + (br[i] - dr) * s.fade;
                        }
                    }
                }
                let got = s.module.view(&mut sc.view);
                let lift = s.module.lift_db();
                let red = s.module.meters().reduction_db;
                let (g, d) = if got >= 4 {
                    ([sc.view[0], sc.view[1]], [sc.view[2], sc.view[3]])
                } else {
                    ([lift - red; 2], [-200.0; 2])
                };
                let dom = if g[0].abs() >= g[1].abs() { g[0] } else { g[1] };
                net_gain_db += dom * s.fade;
                if report {
                    shared.band_section(b, si, g, d, true);
                }
            }
        }

        // Align to the longest band. Its output is read in place below.
        if !skip_chain {
            band.align[0].run(bl, align_d);
            band.align[1].run(br, align_d);
        }

        let byp_target = if band.bypass { 1.0 } else { 0.0 };
        // The dry copy is read only while the band is, or may turn, bypassed.
        if skip_chain || band.bypass_fade > 0.0 || byp_target > 0.0 {
            band.dry_band[0].run(&mut sc.band_dry_l[..n], max_band_lat);
            band.dry_band[1].run(&mut sc.band_dry_r[..n], max_band_lat);
        } else {
            band.dry_band[0].feed(&sc.band_dry_l[..n], max_band_lat);
            band.dry_band[1].feed(&sc.band_dry_r[..n], max_band_lat);
        }

        let mut band_peak = 0.0f32;
        let plain = n > 2
            && !skip_chain
            && band.bypass_fade == 0.0
            && byp_target == 0.0
            && still(band.gain, band.gain_target, smooth)
            && still(band.aud, aud_target, smooth);
        if plain {
            let (g, a) = (band.gain, band.aud);
            for v in bl.iter_mut().chain(br.iter_mut()) {
                *v = *v * g * a;
            }
            band_peak = peak(peak(0.0, bl), br);
            for (s, v) in out[0][..n].iter_mut().zip(bl.iter()) {
                *s += *v;
            }
            for (s, v) in out[1][..n].iter_mut().zip(br.iter()) {
                *s += *v;
            }
        } else {
            for i in 0..n {
                let dry_l = sc.band_dry_l[i];
                let dry_r = sc.band_dry_r[i];
                band.gain += (band.gain_target - band.gain) * smooth;
                band.aud += (aud_target - band.aud) * smooth;
                if band.bypass_fade != byp_target {
                    band.bypass_fade = if band.bypass_fade < byp_target {
                        (band.bypass_fade + step).min(1.0)
                    } else {
                        (band.bypass_fade - step).max(0.0)
                    };
                }
                let (wl, wr) = if skip_chain {
                    (dry_l, dry_r)
                } else {
                    let al = bl[i] * band.gain;
                    let ar = br[i] * band.gain;
                    if band.bypass_fade > 0.0 {
                        (al + (dry_l - al) * band.bypass_fade, ar + (dry_r - ar) * band.bypass_fade)
                    } else {
                        (al, ar)
                    }
                };
                let ol = wl * band.aud;
                let or = wr * band.aud;
                band_peak = band_peak.max(ol.abs()).max(or.abs());
                out[0][i] += ol;
                out[1][i] += or;
            }
        }
        if report {
            shared.band_summary(b, if skip_chain { 0.0 } else { net_gain_db }, lin_to_db(band_peak));
        }
    }
}

/// Where a switch stands. Each stage ends at a sample count or, for the dip, at silence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// The other stack is built while the heard one plays alone: one band, or the finishing step, per 64 samples.
    Build,
    /// The old chain plays while the new one settles: a crossfade when the latency is unchanged, a dip otherwise.
    Warm,
    /// Latency changes: the output fades out, the old chain still plays.
    Dip,
    /// Latency grows: the output repeats the last `grow` samples; the old chain is paused.
    Replay,
    /// Zero Latency grows: the old chain resumes on its input `grow` samples late while the new one settles.
    Hold,
    /// Crossfade from the old chain to the new one.
    Ramp,
    /// Latency shrinks: the new chain plays while the output fades back in.
    Rise,
}

/// A running switch between the two chains.
#[derive(Clone, Copy, Debug)]
struct Transition {
    stage: Stage,
    old: usize,
    new: usize,
    /// Samples since the switch began.
    elapsed: usize,
    /// Elapsed sample at which the latency changed (the dip bottom).
    switch_at: usize,
    /// Latency growth in samples (new minus old); 0 when the latency is unchanged or shrinks.
    grow: usize,
    /// Elapsed sample from which the new chain's output is valid (its latency plus settle time).
    warm_at: usize,
    /// Elapsed sample at which the crossfade began.
    ramp_at: usize,
    /// Latency shrinks: the old chain plays until the new one is warm, then the dip (`dip_at`) and the switch.
    shrink: bool,
    /// A band count or slope change that grows the latency: like a shrink, the report waits until the new one is warm.
    warm_first: bool,
    /// Elapsed sample at which the dip began.
    dip_at: usize,
    /// Topology the build is for (zero latency, band count, slope); a change of it restarts the build.
    target: (bool, usize, Slope),
    /// Build steps done: one per band, then the finishing step.
    built: usize,
}

fn log_line(msg: &str) {
    // Cargo sets CARGO_MANIFEST_DIR for integration tests too; hosts never do.
    if cfg!(test) || std::env::var_os("CARGO_MANIFEST_DIR").is_some() {
        return;
    }
    let path = if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join("Library/Logs/OpenMultiband/panic.log"))
    } else {
        ui::theme::pref_file("panic.log")
    };
    if let Some(path) = path {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            use std::io::Write;
            let _ = writeln!(f, "{} {msg}", env!("CARGO_PKG_VERSION"));
        }
    }
}

fn log_panics() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            log_line(&format!("{info}"));
            prev(info);
        }));
    });
}

fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

fn lin_to_db(v: f32) -> f32 {
    if v > 1e-9 { 20.0 * v.log10() } else { -200.0 }
}

pub struct OpenMultiband {
    values: Vec<f32>,
    /// Two band stacks. `cur` is the one whose topology the host hears; a switch builds the other one alongside.
    chains: [Chain; 2],
    cur: usize,
    trans: Option<Transition>,
    /// Switches started since prepare.
    switches: usize,
    limiter: Section,
    in_gain: f32,
    in_gain_target: f32,
    out_gain: f32,
    out_gain_target: f32,
    smooth: f32,
    fade_step: f32,
    sample_rate: f32,
    max_block: usize,
    fade_len: usize,
    settle_len: usize,
    // Pre-allocated scratch buffers (zero allocation on audio thread).
    scratch: Scratch,
    /// Band sum of each chain for this block.
    sums: [[Vec<f32>; 2]; 2],
    ref_raw: [Vec<f32>; 2],
    pre: [Vec<f32>; 2],
    pre_delay: [Delay; 2],
    gain_tmp: Vec<f32>,
    zeros: Vec<f32>,
    hold: [Vec<f32>; 2],
    hold_key: [Vec<f32>; 2],
    /// What a switch replays: the input after its gain, the external key, and the output before its gain.
    in_hist: [Delay; 2],
    key_hist: [Delay; 2],
    out_hist: [Delay; 2],
    mono: Vec<f32>,
    shared: Arc<Shared>,
    // Wanted topology: the latest request. A running switch leaves it for the next one.
    zero_want: bool,
    bands_want: usize,
    slope_want: Slope,
    dip: f32,
    dip_step: f32,
    /// Samples the output takes to fade out for a switch (and back in); `dip_step` is 1 over this.
    dip_len: usize,
    autogain: autogain::AutoGain,
    offline: bool,
    delta: bool,
    delta_mix: f32,
    delta_step: f32,
    key_hold: usize,
}

impl Default for OpenMultiband {
    fn default() -> Self {
        log_panics();
        let values: Vec<f32> = INFO.params.iter().map(|p| p.default).collect();
        let mut p = Self {
            values: values.clone(),
            chains: [Chain::new(), Chain::new()],
            cur: 0,
            trans: None,
            switches: 0,
            limiter: Section::new(Box::new(dynamics::Limiter::default())),
            in_gain: 1.0,
            in_gain_target: 1.0,
            out_gain: 1.0,
            out_gain_target: 1.0,
            smooth: 1.0,
            fade_step: 1.0,
            sample_rate: 48_000.0,
            max_block: 0,
            fade_len: 0,
            settle_len: 0,
            scratch: Scratch::default(),
            sums: Default::default(),
            ref_raw: Default::default(),
            pre: Default::default(),
            pre_delay: Default::default(),
            gain_tmp: Vec::new(),
            zeros: Vec::new(),
            hold: Default::default(),
            hold_key: Default::default(),
            in_hist: Default::default(),
            key_hist: Default::default(),
            out_hist: Default::default(),
            mono: Vec::new(),
            shared: Arc::new(Shared::default()),
            zero_want: false,
            bands_want: 4,
            slope_want: Slope::Db24,
            dip: 1.0,
            dip_step: 1.0,
            dip_len: 1,
            autogain: autogain::AutoGain::new(48_000.0, false),
            offline: false,
            delta: false,
            delta_mix: 0.0,
            delta_step: 1.0,
            key_hold: 0,
        };
        for (i, &v) in values.iter().enumerate() {
            p.set_param_index(i, v);
        }
        p.apply_now();
        for c in &mut p.chains {
            c.snap_fades();
        }
        p.limiter.fade = if p.limiter.on { 1.0 } else { 0.0 };
        p
    }
}

impl OpenMultiband {
    /// Lands every glide on its target, so a pass after prepare or reset starts the same each time
    /// (offline bounces must match). Auto Gain has its own rule: `restart_auto_gain`.
    fn snap_glides(&mut self) {
        self.delta_mix = if self.delta { 1.0 } else { 0.0 };
        for c in &mut self.chains {
            let active = c.bands_active;
            let any_solo = (0..active).any(|b| c.bands[b].solo);
            for b in 0..MAX_BANDS {
                c.bands[b].aud = if any_solo {
                    if c.bands[b].solo { 1.0 } else { 0.0 }
                } else if c.bands[b].mute {
                    0.0
                } else {
                    1.0
                };
            }
        }
        self.dip = 1.0;
        self.in_gain = self.in_gain_target;
        self.out_gain = self.out_gain_target;
        self.key_hold = 0;
    }

    /// An export starts with nothing learned before it, so each one is the same. Playback keeps what
    /// Auto Gain has learned: hosts reset at every start and every seek.
    fn restart_auto_gain(&mut self) {
        self.autogain = autogain::AutoGain::new(self.sample_rate, self.values[P_AUTO_GAIN] >= 0.5);
    }

    /// The wanted topology differs from the one the host hears: a switch is due.
    fn topology_pending(&self) -> bool {
        let c = &self.chains[self.cur];
        self.zero_want != c.zero || self.bands_want != c.bands_active || self.slope_want != c.slope
    }

    /// Makes the wanted topology the heard one at once, with both stacks fresh. Used only where nothing plays.
    fn apply_now(&mut self) {
        self.trans = None;
        self.cur = 0;
        let (zero, bands, slope) = (self.zero_want, self.bands_want, self.slope_want);
        for c in &mut self.chains {
            c.crossover.set_topology(bands, slope);
            c.crossover.reset();
            c.configure_bands(zero, bands, slope);
        }
        self.limiter.module.set_zero_latency(zero);
        self.pre_delay[0].clear();
        self.pre_delay[1].clear();
    }

    /// The wanted topology, as the chain config holds it: zero latency, band count, slope.
    fn want(&self) -> (bool, usize, Slope) {
        (self.zero_want, self.bands_want, self.slope_want)
    }

    /// Starts building the other chain for the wanted topology. The heard chain plays alone until `advance` has
    /// built it.
    fn start_transition(&mut self) {
        let old = self.cur;
        self.trans = Some(Transition {
            stage: Stage::Build,
            old,
            new: 1 - old,
            elapsed: 0,
            switch_at: 0,
            grow: 0,
            warm_at: 0,
            ramp_at: 0,
            shrink: false,
            warm_first: false,
            dip_at: 0,
            target: self.want(),
            built: 0,
        });
    }

    /// Last build step: the crossover (cloned from the heard chain, reset if its topology changed), the band gains,
    /// the section fades and where each section's gain stands go to the new chain. Its modules and delay lines were
    /// set up band by band.
    fn finish_build(&mut self, new: usize, (zero, bands, slope): (bool, usize, Slope)) {
        let (src, dst) = two_chains(&mut self.chains, self.cur, new);
        dst.crossover = src.crossover.clone();
        dst.crossover.set_topology(bands, slope);
        dst.zero = zero;
        dst.bands_active = bands;
        dst.slope = slope;
        for (b, (d, s)) in dst.bands.iter_mut().zip(src.bands.iter()).enumerate() {
            d.gain = s.gain;
            d.aud = s.aud;
            d.bypass_fade = s.bypass_fade;
            // An added band carries on from the last old band, which had its range.
            // shortcut: a band that takes over the range of removed bands starts from its own gain only, combine
            // theirs when a slow attack is heard to lag after fewer bands are chosen
            let had = &src.bands[b.min(src.bands_active - 1)];
            for ((ds, ss), hs) in d.sections.iter_mut().zip(s.sections.iter()).zip(had.sections.iter()) {
                ds.fade = ss.fade;
                ds.module.follow_on(hs.module.followers());
            }
        }
    }

    /// The build is complete and the switch begins. A shrink, and a band count or slope change that grows the latency,
    /// keep the old chain audible until the new one is warm: its latency, plus a settle. A band count or slope change
    /// settles for RETOPO_SETTLE_MS; a Zero Latency change settles for SETTLE_MS when it adds latency and not at all
    /// when it removes it. A Zero Latency growth reports first, so its settle is heard after the report.
    fn begin(&mut self, t: &mut Transition) {
        let (lo, ln) = (self.chains[t.old].latency(), self.chains[t.new].latency());
        let (a, b) = (&self.chains[t.old], &self.chains[t.new]);
        let retopo = a.bands_active != b.bands_active || a.slope != b.slope;
        t.shrink = ln < lo;
        t.warm_first = retopo && ln > lo;
        let settle = if retopo {
            ms_samples(RETOPO_SETTLE_MS, self.sample_rate)
        } else if t.shrink {
            0
        } else {
            self.settle_len
        };
        self.switches += 1;
        t.stage = if ln > lo && !retopo { Stage::Dip } else { Stage::Warm };
        t.elapsed = 0;
        t.switch_at = 0;
        t.grow = ln.saturating_sub(lo);
        t.warm_at = ln + settle;
        t.ramp_at = 0;
        t.dip_at = 0;
    }

    /// Steps the running switch through its stages. Called at each chunk start, so a stage ends on a chunk edge.
    /// `room` is the most samples the chunk may run; a build pays its setup from them.
    /// Only the newest wanted topology is kept: a switch that ends with another one wanted starts it at once.
    fn advance(&mut self, room: usize) {
        // A new switch starts in the callback that saw the change, so its first build steps run there too.
        if self.trans.is_none() {
            if !(self.topology_pending() && self.dip >= 1.0) {
                return;
            }
            self.start_transition();
        }
        // A newer wanted topology restarts a switch that is still warming: the heard chain has not changed yet.
        if matches!(self.trans, Some(t) if t.stage == Stage::Warm && t.target != self.want()) && self.topology_pending() {
            self.start_transition();
        }
        let Some(mut t) = self.trans else { return };
        loop {
            match t.stage {
                Stage::Build => {
                    if !self.topology_pending() {
                        // Back on the heard topology: nothing to build.
                        self.trans = None;
                        return;
                    }
                    if t.target != self.want() {
                        t.target = self.want();
                        t.built = 0;
                    }
                    // Setup is paid for by the audio it runs beside: one band, or the finishing step, per 64 samples.
                    let mut steps = (room / 64).max(1);
                    while steps > 0 && t.built <= MAX_BANDS {
                        if t.built < MAX_BANDS {
                            self.chains[t.new].configure_band(t.built, t.target.0);
                        } else {
                            self.finish_build(t.new, t.target);
                        }
                        t.built += 1;
                        steps -= 1;
                    }
                    if t.built <= MAX_BANDS {
                        break;
                    }
                    self.begin(&mut t);
                    continue;
                }
                Stage::Dip if t.elapsed >= t.dip_at + self.dip_len => {
                    // Silent: the reported latency changes here, as it did on main.
                    t.switch_at = t.elapsed;
                    self.cur = t.new;
                    self.limiter.module.set_zero_latency(self.chains[t.new].zero);
                    self.pre_delay[0].clear();
                    self.pre_delay[1].clear();
                    t.stage = if t.grow > 0 { Stage::Replay } else { Stage::Rise };
                }
                Stage::Replay if t.elapsed >= t.switch_at + t.grow => {
                    // A warm new stack takes over by a crossfade from the old one, which resumes on its delayed input.
                    if t.warm_first {
                        t.stage = Stage::Ramp;
                        t.ramp_at = t.elapsed;
                    } else {
                        t.stage = Stage::Hold;
                    }
                }
                Stage::Hold if t.elapsed >= t.warm_at.max(t.switch_at + t.grow) => {
                    t.stage = Stage::Ramp;
                    t.ramp_at = t.elapsed;
                }
                Stage::Warm if t.elapsed >= t.warm_at => {
                    if t.shrink || t.warm_first {
                        // The new chain is warm: the dip to it starts now, and the old chain plays until then.
                        t.dip_at = t.elapsed;
                        t.stage = Stage::Dip;
                    } else {
                        t.stage = Stage::Ramp;
                        t.ramp_at = t.elapsed;
                    }
                }
                Stage::Ramp if t.elapsed >= t.ramp_at + self.fade_len => {
                    self.cur = t.new;
                    self.limiter.module.set_zero_latency(self.chains[t.new].zero);
                    self.trans = None;
                    return;
                }
                Stage::Rise if self.dip >= 1.0 => {
                    self.trans = None;
                    return;
                }
                _ => break,
            }
        }
        self.trans = Some(t);
    }

    /// Samples the next chunk may run before the running switch reaches its next stage edge.
    fn stage_limit(&self) -> usize {
        let Some(t) = self.trans else { return usize::MAX };
        let left = match t.stage {
            // A build step runs the heard chain alone for the whole chunk.
            Stage::Build => usize::MAX,
            Stage::Dip => (t.dip_at + self.dip_len).saturating_sub(t.elapsed),
            Stage::Rise => ((1.0 - self.dip) / self.dip_step).ceil() as usize,
            Stage::Replay => (t.switch_at + t.grow).saturating_sub(t.elapsed),
            Stage::Warm => t.warm_at.saturating_sub(t.elapsed),
            Stage::Hold => t.warm_at.max(t.switch_at + t.grow).saturating_sub(t.elapsed),
            Stage::Ramp => (t.ramp_at + self.fade_len).saturating_sub(t.elapsed),
        };
        left.max(1)
    }

    fn total_latency(&self) -> usize {
        self.chains[self.cur].latency() + self.limiter.module.latency()
    }

    fn run(&mut self, left: &mut [f32], right: &mut [f32], key: Option<[&[f32]; 2]>) {
        let n = left.len();
        // ST-2: non-finite input never enters crossover, dynamics or Auto Gain state.
        for v in left.iter_mut().chain(right.iter_mut()) {
            if !v.is_finite() {
                *v = 0.0;
            }
        }

        let mut peak_in = [0.0f32; 2];
        if n > 2 && still(self.in_gain, self.in_gain_target, self.smooth) {
            let g = self.in_gain;
            for v in left.iter_mut().chain(right.iter_mut()) {
                *v *= g;
            }
            peak_in = [peak(0.0, left), peak(0.0, right)];
        } else {
            for i in 0..n {
                self.in_gain += (self.in_gain_target - self.in_gain) * self.smooth;
                left[i] *= self.in_gain;
                right[i] *= self.in_gain;
                peak_in[0] = peak_in[0].max(left[i].abs());
                peak_in[1] = peak_in[1].max(right[i].abs());
            }
        }

        // Histories for replays: the input (after its gain), the external key (zeros when absent), and the output.
        self.in_hist[0].feed(left, 1);
        self.in_hist[1].feed(right, 1);
        match key {
            Some([kl, kr]) => {
                self.key_hist[0].feed(kl, 1);
                self.key_hist[1].feed(kr, 1);
            }
            None => {
                self.key_hist[0].feed(&self.zeros[..n], 1);
                self.key_hist[1].feed(&self.zeros[..n], 1);
            }
        }

        let cur = self.cur;
        // A build runs the heard chain alone, as it does with no switch running.
        let trans = self.trans.filter(|t| t.stage != Stage::Build);
        let (fade_step, smooth) = (self.fade_step, self.smooth);
        match trans {
            None => {
                run_chain(
                    &mut self.chains[cur],
                    &mut self.scratch,
                    &self.shared,
                    [&left[..], &right[..]],
                    key,
                    &mut self.sums[cur],
                    &mut self.ref_raw,
                    true,
                    fade_step,
                    smooth,
                );
            }
            Some(t) => {
                // Held: the old chain resumes on its input `grow` samples late, so its output is on the new timing.
                let held = t.grow > 0 && matches!(t.stage, Stage::Hold | Stage::Ramp);
                let run_old = matches!(t.stage, Stage::Warm | Stage::Dip | Stage::Hold | Stage::Ramp);
                if held {
                    let lag = t.grow + n;
                    self.in_hist[0].peek(lag, &mut self.hold[0][..n]);
                    self.in_hist[1].peek(lag, &mut self.hold[1][..n]);
                    if key.is_some() {
                        self.key_hist[0].peek(lag, &mut self.hold_key[0][..n]);
                        self.key_hist[1].peek(lag, &mut self.hold_key[1][..n]);
                    }
                }
                // The reported chain runs last: its phase reference is the one the taps, Delta and Auto Gain use.
                let order = if cur == t.old { [t.new, t.old] } else { [t.old, t.new] };
                for c in order {
                    if c == t.old {
                        if !run_old {
                            continue;
                        }
                        let (inp, k) = if held {
                            ([&self.hold[0][..n], &self.hold[1][..n]], key.map(|_| [&self.hold_key[0][..n], &self.hold_key[1][..n]]))
                        } else {
                            ([&left[..], &right[..]], key)
                        };
                        run_chain(&mut self.chains[c], &mut self.scratch, &self.shared, inp, k, &mut self.sums[c], &mut self.ref_raw, c == cur, fade_step, smooth);
                    } else {
                        run_chain(&mut self.chains[c], &mut self.scratch, &self.shared, [&left[..], &right[..]], key, &mut self.sums[c], &mut self.ref_raw, c == cur, fade_step, smooth);
                    }
                }
            }
        }

        // Phase reference of the reported chain, delayed by its latency for the spectrum taps, Delta and Auto Gain.
        let total_lat = self.total_latency();
        for c in 0..2 {
            self.pre[c][..n].copy_from_slice(&self.ref_raw[c][..n]);
            self.pre_delay[c].run(&mut self.pre[c][..n], total_lat);
        }

        // The block's output: the heard chain, a crossfade of the two, or the replayed output.
        let replay = matches!(trans, Some(t) if t.stage == Stage::Replay);
        match trans {
            None => {
                left.copy_from_slice(&self.sums[cur][0][..n]);
                right.copy_from_slice(&self.sums[cur][1][..n]);
            }
            Some(t) => match t.stage {
                Stage::Replay => {
                    self.out_hist[0].replay(left, t.grow);
                    self.out_hist[1].replay(right, t.grow);
                }
                Stage::Ramp => {
                    let k0 = t.elapsed - t.ramp_at;
                    let fade = self.fade_len as f32;
                    for i in 0..n {
                        let f = (k0 + i) as f32 / fade;
                        let (ol, or) = (self.sums[t.old][0][i], self.sums[t.old][1][i]);
                        left[i] = ol + (self.sums[t.new][0][i] - ol) * f;
                        right[i] = or + (self.sums[t.new][1][i] - or) * f;
                    }
                }
                Stage::Rise => {
                    left.copy_from_slice(&self.sums[t.new][0][..n]);
                    right.copy_from_slice(&self.sums[t.new][1][..n]);
                }
                // Build is filtered out above; listed for exhaustiveness (the heard chain is `old` during a build).
                Stage::Warm | Stage::Dip | Stage::Hold | Stage::Build => {
                    left.copy_from_slice(&self.sums[t.old][0][..n]);
                    right.copy_from_slice(&self.sums[t.old][1][..n]);
                }
            },
        }

        if !replay {
            // Master Limiter: one instance for both stacks; its gain state carries over a switch.
            let s = &mut self.limiter;
            let lat = s.module.latency();
            if !s.on && s.fade <= 0.0 {
                s.dry[0].run(left, lat);
                s.dry[1].run(right, lat);
                self.shared.limiter([0.0; 2], [-200.0; 2], false);
            } else {
                if s.on && s.fade <= 0.0 {
                    s.module.reset();
                }
                self.scratch.sec_dry[0][..n].copy_from_slice(left);
                self.scratch.sec_dry[1][..n].copy_from_slice(right);
                s.module.process_keyed(left, right, &self.scratch.sec_dry[0][..n], &self.scratch.sec_dry[1][..n]);
                let target = if s.on { 1.0 } else { 0.0 };
                let step = self.fade_step;
                if target == 1.0 && s.fade == 1.0 {
                    s.dry[0].feed(&self.scratch.sec_dry[0][..n], lat);
                    s.dry[1].feed(&self.scratch.sec_dry[1][..n], lat);
                } else {
                    s.dry[0].run(&mut self.scratch.sec_dry[0][..n], lat);
                    s.dry[1].run(&mut self.scratch.sec_dry[1][..n], lat);
                    for i in 0..n {
                        let (dl, dr) = (self.scratch.sec_dry[0][i], self.scratch.sec_dry[1][i]);
                        if s.fade != target {
                            s.fade = if s.fade < target { (s.fade + step).min(1.0) } else { (s.fade - step).max(0.0) };
                        }
                        if s.fade < 1.0 {
                            left[i] = dl + (left[i] - dl) * s.fade;
                            right[i] = dr + (right[i] - dr) * s.fade;
                        }
                    }
                }
                let got = s.module.view(&mut self.scratch.view);
                let red = s.module.meters().reduction_db;
                let (g, d) = if got >= 4 { ([self.scratch.view[0], self.scratch.view[1]], [self.scratch.view[2], self.scratch.view[3]]) } else { ([-red; 2], [-200.0; 2]) };
                self.shared.limiter(g, d, true);
            }
            self.out_hist[0].feed(left, 1);
            self.out_hist[1].feed(right, 1);
        }

        // Spectrum taps (aligned phase-reference input vs post-dynamics output before output gain).
        self.shared.push_taps([&self.pre[0][..n], &self.pre[1][..n]], [left, right]);

        let mut peak_out = [0.0f32; 2];
        let dip_to = if matches!(trans, Some(t) if t.stage == Stage::Dip) { 0.0 } else { 1.0 };
        let delta_to = if self.delta { 1.0 } else { 0.0 };

        // Apply Output Gain & Zero-Latency/Topology Dip; feed AutoGain before Delta.
        if n > 2 && self.dip == dip_to && still(self.out_gain, self.out_gain_target, smooth) {
            let g = self.out_gain * self.dip;
            for v in left.iter_mut().chain(right.iter_mut()) {
                *v *= g;
            }
            peak_out = [peak(0.0, left), peak(0.0, right)];
            // Store g in gain_tmp so Delta scales pre identically sample-by-sample.
            self.gain_tmp[..n].fill(g);
        } else {
            for i in 0..n {
                self.out_gain += (self.out_gain_target - self.out_gain) * smooth;
                if self.dip != dip_to {
                    self.dip = if self.dip < dip_to { (self.dip + self.dip_step).min(1.0) } else { (self.dip - self.dip_step).max(0.0) };
                }
                let g = self.out_gain * self.dip;
                left[i] *= g;
                right[i] *= g;
                peak_out[0] = peak_out[0].max(left[i].abs());
                peak_out[1] = peak_out[1].max(right[i].abs());
                // Store g in gain_tmp so Delta scales pre identically sample-by-sample.
                self.gain_tmp[i] = g;
            }
        }
        self.shared.peaks(peak_in, peak_out);
        self.autogain.feed_out(left, right);
        // While Solo hides a band, what is heard is not the processing Auto Gain has to match.
        let chain = &self.chains[self.cur];
        let bands = &chain.bands[..chain.bands_active];
        self.autogain.hold = bands.iter().any(|b| b.solo) && bands.iter().any(|b| !b.solo);

        if self.delta_mix != 0.0 || delta_to != 0.0 {
            for i in 0..n {
                if self.delta_mix != delta_to {
                    self.delta_mix = if self.delta_mix < delta_to {
                        (self.delta_mix + self.delta_step).min(1.0)
                    } else {
                        (self.delta_mix - self.delta_step).max(0.0)
                    };
                }
                let m = self.delta_mix * self.gain_tmp[i];
                left[i] -= m * self.pre[0][i];
                right[i] -= m * self.pre[1][i];
            }
        }
        // Auto Gain compares both sides of the same moment: `pre` is in step with the output. The input itself is ahead by
        // the latency, and that much of every sound after a silence would not count. While the input gain moves, `pre` has
        // the gain of one latency ago: the match then gets there a little sooner, never further.
        let raw = 1.0 / self.in_gain;
        for p in &mut self.pre {
            p[..n].iter_mut().for_each(|v| *v *= raw);
        }
        self.autogain.feed_raw(&self.pre[0][..n], &self.pre[1][..n]);
        self.autogain.apply(left, right);
        self.shared.set_auto_gain(self.autogain.gain_db());
        // ST-3: f64 crossover and delay paths can leave subnormals; hosts without FTZ must not see them.
        for v in left.iter_mut().chain(right.iter_mut()) {
            if v.abs() < 1e-30 {
                *v = 0.0;
            }
        }
    }
}

impl Plugin for OpenMultiband {
    fn state_is_parameters_only(&self) -> bool {
        true
    }

    fn info(&self) -> &'static PluginInfo {
        &INFO
    }

    fn prepare(&mut self, sample_rate: f32, max_block: usize, _channels: usize) {
        self.sample_rate = sample_rate.max(1.0);
        self.max_block = max_block.max(1);
        let m = self.max_block;
        let max_lat = max_latency_samples(self.sample_rate);
        let dry_len = max_lat + 2;
        // Histories must reach a full latency back past the newest block.
        let hist_len = max_lat + m + 2;
        for c in &mut self.chains {
            c.prepare(self.sample_rate, m, dry_len);
        }
        self.limiter.module.prepare(self.sample_rate, m);
        self.limiter.dry[0].alloc(dry_len);
        self.limiter.dry[1].alloc(dry_len);
        self.limiter.fade = if self.limiter.on { 1.0 } else { 0.0 };

        self.scratch = Scratch::new(m);
        self.sums = std::array::from_fn(|_| [vec![0.0; m], vec![0.0; m]]);
        self.ref_raw = [vec![0.0; m], vec![0.0; m]];
        self.pre = [vec![0.0; m], vec![0.0; m]];
        self.hold = [vec![0.0; m], vec![0.0; m]];
        self.hold_key = [vec![0.0; m], vec![0.0; m]];
        self.gain_tmp = vec![0.0; m];
        self.zeros = vec![0.0; m];
        self.mono = vec![0.0; m];
        for d in self.in_hist.iter_mut().chain(self.key_hist.iter_mut()).chain(self.out_hist.iter_mut()) {
            d.alloc(hist_len);
        }
        self.pre_delay[0].alloc(dry_len);
        self.pre_delay[1].alloc(dry_len);

        self.smooth = 1.0 - (-1.0 / (0.005 * self.sample_rate)).exp();
        self.fade_step = 1.0 / (FADE_MS * 1e-3 * self.sample_rate);
        // Whole samples, so the dip bottoms out exactly where the switch is timed (no float drift).
        self.dip_len = ms_samples(DIP_MS, self.sample_rate).max(1);
        self.dip_step = 1.0 / self.dip_len as f32;
        self.delta_step = 1.0 / (DELTA_GLIDE_MS * 1e-3 * self.sample_rate);
        self.fade_len = ms_samples(FADE_MS, self.sample_rate);
        self.settle_len = ms_samples(SETTLE_MS, self.sample_rate);
        self.apply_now();
        for c in &mut self.chains {
            c.snap_fades();
        }
        self.snap_glides();
        self.restart_auto_gain();
        self.shared.set_sample_rate(self.sample_rate);
    }

    fn reset(&mut self) {
        self.apply_now();
        for c in &mut self.chains {
            c.snap_fades();
        }
        self.limiter.module.reset();
        self.limiter.dry[0].clear();
        self.limiter.dry[1].clear();
        self.limiter.fade = if self.limiter.on { 1.0 } else { 0.0 };
        for d in self.in_hist.iter_mut().chain(self.key_hist.iter_mut()).chain(self.out_hist.iter_mut()) {
            d.clear();
        }
        self.snap_glides();
        if self.offline {
            self.restart_auto_gain();
        }
    }

    fn set_param(&mut self, id: &str, value: f32) -> bool {
        match INFO.params.iter().position(|p| p.id == id) {
            Some(i) => self.set_param_index(i, value),
            None => false,
        }
    }

    fn set_param_index(&mut self, index: usize, value: f32) -> bool {
        let Some(info) = INFO.params.get(index) else { return false };
        let value = info.clamp(value);
        self.values[index] = value;
        match index {
            P_INPUT => {
                self.in_gain_target = db_to_gain(value);
                return true;
            }
            P_OUTPUT => {
                self.out_gain_target = db_to_gain(value);
                return true;
            }
            P_ZERO_LATENCY => {
                self.zero_want = value >= 0.5;
                if self.max_block == 0 {
                    self.apply_now();
                }
                return true;
            }
            P_AUTO_GAIN => {
                self.autogain.on = value >= 0.5;
                return true;
            }
            P_DELTA => {
                self.delta = value >= 0.5;
                return true;
            }
            P_BAND_COUNT => {
                self.bands_want = (value.round() as usize + 1).clamp(1, MAX_BANDS);
                if self.max_block == 0 {
                    self.apply_now();
                }
                return true;
            }
            P_XOVER_SLOPE => {
                self.slope_want = Slope::from_param(value);
                if self.max_block == 0 {
                    self.apply_now();
                }
                return true;
            }
            i if (P_XOVER_BASE..P_XOVER_BASE + MAX_SPLITS).contains(&i) => {
                for c in &mut self.chains {
                    c.crossover.set_freq(i - P_XOVER_BASE, value);
                }
                return true;
            }
            _ => {}
        }

        let lim = &LAYOUT.limiter;
        if index == lim.on {
            self.limiter.on = value >= 0.5;
            return true;
        }
        if (lim.base..lim.base + lim.count).contains(&index) {
            self.limiter.module.set_param(index - lim.base, value);
            return true;
        }

        // Both stacks take every band and section control, so a switch starts from the current settings.
        let mut hit = false;
        for c in &mut self.chains {
            hit |= set_band_param(&mut c.bands, index, value);
        }
        hit
    }

    fn param(&self, id: &str) -> Option<f32> {
        INFO.params.iter().position(|p| p.id == id).map(|i| self.values[i])
    }

    fn set_offline(&mut self, offline: bool) {
        if offline && !self.offline {
            self.restart_auto_gain();
        }
        self.offline = offline;
        for c in &mut self.chains {
            for b in &mut c.bands {
                for s in &mut b.sections {
                    s.module.set_offline(offline);
                }
            }
        }
        self.limiter.module.set_offline(offline);
    }

    fn supported_layouts(&self) -> &'static [IoConfig] {
        LAYOUTS
    }

    fn process(&mut self, io: &mut [&mut [f32]], frames: usize) {
        self.process_buses(io, None, frames);
    }

    fn process_buses(&mut self, io: &mut [&mut [f32]], sidechain: Option<&[&[f32]]>, frames: usize) {
        if self.max_block == 0 {
            return;
        }
        let key: Option<[&[f32]; 2]> = sidechain.and_then(|side| match side {
            [kl, kr, ..] if kl.len() >= frames && kr.len() >= frames => Some([&kl[..frames], &kr[..frames]]),
            [k] if k.len() >= frames => Some([&k[..frames], &k[..frames]]),
            _ => None,
        });
        let heard = key.is_some_and(|[a, b]| a.iter().chain(b.iter()).any(|v| v.abs() > 1e-5));
        self.key_hold = if heard { self.sample_rate as usize } else { self.key_hold.saturating_sub(frames) };
        self.shared.set_key_present(self.key_hold > 0);

        let Some((first, rest)) = io.split_first_mut() else { return };
        // Take the scratch only after the empty-io return, or that return would drop it.
        let mut mono = std::mem::take(&mut self.mono);
        let mut start = 0;
        while start < frames {
            let room = (frames - start).min(self.max_block);
            self.advance(room);
            let n = room.min(self.stage_limit());
            let k = key.map(|[a, b]| [&a[start..start + n], &b[start..start + n]]);
            let l = &mut first[start..start + n];
            match rest.first_mut() {
                Some(r) => self.run(l, &mut r[start..start + n], k),
                None => {
                    let r = &mut mono[..n];
                    r.copy_from_slice(l);
                    self.run(l, r, k);
                }
            }
            if let Some(t) = self.trans.as_mut() {
                t.elapsed += n;
            }
            start += n;
        }
        self.mono = mono;
    }

    fn latency(&self) -> usize {
        self.total_latency()
    }

    fn tail(&self) -> openplugin::core::Tail {
        openplugin::core::Tail::Finite((TAIL_MS * 1e-3 * self.sample_rate).ceil() as u32)
    }

    fn max_latency(&self) -> Option<usize> {
        Some(max_latency_samples(self.sample_rate))
    }

    fn meters(&self) -> MeterFrame {
        let c = &self.chains[self.cur];
        let mut m = MeterFrame::SILENT;
        let band_gr = (0..c.bands_active)
            .filter(|&b| !c.bands[b].bypass && !c.bands[b].mute)
            .flat_map(|b| c.bands[b].sections.iter().filter(|s| s.on).map(|s| s.module.meters().reduction_db))
            .fold(0.0f32, f32::max);
        let lim_gr = if self.limiter.on { self.limiter.module.meters().reduction_db } else { 0.0 };
        m.reduction_db = band_gr.max(lim_gr);
        m
    }

    fn editor_state(&self) -> Option<EditorState> {
        Some(self.shared.clone())
    }

    fn note_ports(&self) -> NotePorts {
        NotePorts { input: false, output: false }
    }

    fn lv2_uri(&self) -> Option<&'static str> {
        Some("https://opengrid.studio/plugins/openmultiband")
    }

    fn aax_ids(&self) -> Option<openplugin::core::AaxIds> {
        Some(openplugin::core::AaxIds { manufacturer: *b"OpGd", product: *b"OMbd", mono: *b"OMbM", stereo: *b"OMbS" })
    }
}

openplugin::targets::export_clap!(OpenMultiband, editor = make_editor);
openplugin::targets::export_lv2!(OpenMultiband, editor = make_editor);
openplugin::targets::export_shell!(OpenMultiband, editor = make_editor);

#[cfg(test)]
mod tests {
    use super::*;

    fn block(p: &mut OpenMultiband, l: &mut [f32], r: &mut [f32]) {
        let n = l.len();
        let mut io: [&mut [f32]; 2] = [l, r];
        p.process(&mut io, n);
    }

    fn disable_all_dynamics(p: &mut OpenMultiband) {
        p.set_param_index(LAYOUT.limiter.on, 0.0);
        for b in &LAYOUT.bands {
            for s in &b.sections {
                p.set_param_index(s.on, 0.0);
            }
        }
    }

    #[test]
    fn params_are_unique_and_layout_is_complete() {
        let ids: std::collections::HashSet<_> = INFO.params.iter().map(|p| p.id).collect();
        assert_eq!(ids.len(), INFO.params.len());
        // AAX truncates parameter display names to 31 chars: keep every name unique within 31 chars.
        let mut names31 = std::collections::HashSet::new();
        for p in INFO.params {
            let short: String = p.name.chars().take(31).collect();
            assert!(names31.insert(short.clone()), "duplicate 31-char parameter name: {short:?} ({})", p.id);
        }
        let last = &LAYOUT.bands[MAX_BANDS - 1].sections[BAND_SECTIONS - 1];
        assert_eq!(last.base + last.count, INFO.params.len());
    }

    #[test]
    fn dynamics_controls_move_in_whole_steps() {
        for p in INFO.params.iter().filter(|p| matches!(p.unit, Unit::Db | Unit::Ratio)) {
            assert!(p.steps > 1, "{} is not stepped", p.id);
            assert_eq!(p.default, p.default.round(), "{} default {}", p.id, p.default);
            for v in [p.min + 0.37, (p.min + p.max) * 0.5 + 0.21, p.max - 0.4] {
                let c = p.clamp(v);
                assert!((c - c.round()).abs() < 1e-4, "{}: {v} -> {c}", p.id);
            }
        }
    }

    #[test]
    fn band_chain_order_is_decomp_first() {
        let mut seen = BAND_CHAIN;
        seen.sort_unstable();
        assert_eq!(seen, [0, 1, 2, 3]);
        assert_eq!(LAYOUT.bands[0].sections[BAND_CHAIN[0]].key, "decomp");
        assert_eq!(LAYOUT.bands[0].sections[BAND_CHAIN[1]].key, "gate");
        assert_eq!(LAYOUT.bands[0].sections[BAND_CHAIN[2]].key, "comp");
        assert_eq!(LAYOUT.bands[0].sections[BAND_CHAIN[3]].key, "deexp");
    }

    #[test]
    fn single_band_all_off_is_a_wire() {
        let mut p = OpenMultiband::default();
        p.set_param("bandCount", 0.0); // 1 band
        disable_all_dynamics(&mut p);
        p.prepare(48_000.0, 256, 2);
        let n = 2048;
        let src: Vec<f32> = (0..n).map(|i| ((i as f32) * 0.1).sin() * 0.5).collect();
        let (mut l, mut r) = (src.clone(), src.clone());
        block(&mut p, &mut l, &mut r);
        let lat = p.latency();
        assert!(lat > 0 && lat < 1000, "{lat}");
        assert_eq!(&l[lat..], &src[..n - lat]);
    }

    /// With different look-ahead latencies across bands, per-band alignment keeps the band sum
    /// flat and exact against the phase-matched dry reference.
    #[test]
    fn band_latency_alignment_sums_flat() {
        let mut p = OpenMultiband::default();
        disable_all_dynamics(&mut p);
        // Set different lookahead on Band 1 comp (10 ms) vs Band 2 comp (0 ms) vs Band 3 (5 ms).
        p.set_param("b1.comp.lookahead", 10.0);
        p.set_param("b2.comp.lookahead", 0.0);
        p.set_param("b3.comp.lookahead", 5.0);
        p.set_param("b4.comp.lookahead", 2.0);
        p.set_param("delta", 1.0);
        p.prepare(48_000.0, 256, 2);
        let n = 4096;
        let src: Vec<f32> = (0..n).map(|i| (i as f32 * 0.04).sin() * 0.4 + (i as f32 * 0.31).sin() * 0.3).collect();
        let (mut l, mut r) = (src.clone(), src.clone());
        block(&mut p, &mut l, &mut r);
        let peak_err = l[1024..].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak_err < 1e-5, "misaligned band sum left delta residual {peak_err}");
    }

    #[test]
    fn delta_nulls_at_unity_for_all_band_counts_and_slopes() {
        for slope in 0..3 {
            for bands_idx in 0..MAX_BANDS {
                let mut p = OpenMultiband::default();
                disable_all_dynamics(&mut p);
                p.set_param("bandCount", bands_idx as f32);
                p.set_param("xoverSlope", slope as f32);
                p.set_param("delta", 1.0);
                p.prepare(48_000.0, 256, 2);
                let n = 4096;
                let src: Vec<f32> = (0..n)
                    .map(|i| 0.3 * (i as f32 * 0.015).sin() + 0.3 * (i as f32 * 0.12).sin() + 0.2 * (i as f32 * 0.7).sin())
                    .collect();
                let (mut l, mut r) = (src.clone(), src.clone());
                block(&mut p, &mut l, &mut r);
                let peak = l[1024..].iter().fold(0.0f32, |m, v| m.max(v.abs()));
                assert!(peak < 1e-5, "bands={} slope={slope}: unity delta residual {peak}", bands_idx + 1);
            }
        }
    }

    #[test]
    fn solo_mute_bypass_and_band_gain_act_independently() {
        let sr = 48_000.0;
        let run_sine = |freq: f32, setup: &dyn Fn(&mut OpenMultiband)| -> f32 {
            let mut p = OpenMultiband::default();
            disable_all_dynamics(&mut p);
            setup(&mut p);
            p.prepare(sr, 256, 2);
            let n = 8192;
            let mut l: Vec<f32> = (0..n).map(|i| 0.4 * (2.0 * std::f32::consts::PI * freq * i as f32 / sr).sin()).collect();
            let mut r = l.clone();
            block(&mut p, &mut l, &mut r);
            (l[n / 2..].iter().map(|v| v * v).sum::<f32>() / (n / 2) as f32).sqrt()
        };

        // Solo Band 1 (20..120 Hz): 60 Hz passes, 2 kHz is silenced.
        let low_solo = run_sine(60.0, &|p| {
            p.set_param("b1.solo", 1.0);
        });
        let hi_solo = run_sine(2000.0, &|p| {
            p.set_param("b1.solo", 1.0);
        });
        assert!(low_solo > 0.25 && hi_solo < 0.005, "solo: low={low_solo} hi={hi_solo}");

        // Mute Band 1 (20..120 Hz LR4): 60 Hz is 1 octave below 120 Hz, so Band 2 HP passes
        // 1/17 (-24.6 dB) = 0.0166 RMS while 2 kHz passes at full level.
        let low_mute = run_sine(60.0, &|p| {
            p.set_param("b1.mute", 1.0);
        });
        let hi_mute = run_sine(2000.0, &|p| {
            p.set_param("b1.mute", 1.0);
        });
        assert!(low_mute < 0.02 && hi_mute > 0.25, "mute: low={low_mute} hi={hi_mute}");

        // Band 4 (3k..20k) gain +6 dB lifts 12 kHz (2 octaves above 3 kHz) by exact +6 dB (~1.995x)
        // without changing 60 Hz; Band 3 (750..3k) gain +6 dB lifts 1500 Hz by ~1.88x (LR4 sum of
        // 15/17 in-band + 2/17 adjacent skirts).
        let base_hi = run_sine(12_000.0, &|_| {});
        let boosted_hi = run_sine(12_000.0, &|p| {
            p.set_param("b4.gain", 6.0);
        });
        let base_mid = run_sine(1500.0, &|_| {});
        let boosted_mid = run_sine(1500.0, &|p| {
            p.set_param("b3.gain", 6.0);
        });
        let boosted_low = run_sine(60.0, &|p| {
            p.set_param("b3.gain", 6.0);
        });
        let base_low = run_sine(60.0, &|_| {});
        assert!((boosted_hi / base_hi - db_to_gain(6.0)).abs() < 0.02, "hi ratio {}", boosted_hi / base_hi);
        assert!((boosted_mid / base_mid - 1.88).abs() < 0.03, "mid ratio {}", boosted_mid / base_mid);
        assert!((boosted_low / base_low - 1.0).abs() < 0.02, "low ratio {}", boosted_low / base_low);

        // Band Bypass bypasses Band 1 compressor and gain.
        let compressed = run_sine(60.0, &|p| {
            p.set_param("b1.comp.on", 1.0);
            p.set_param("b1.comp.threshold", -30.0);
            p.set_param("b1.comp.ratio", 10.0);
        });
        let bypassed = run_sine(60.0, &|p| {
            p.set_param("b1.comp.on", 1.0);
            p.set_param("b1.comp.threshold", -30.0);
            p.set_param("b1.comp.ratio", 10.0);
            p.set_param("b1.bypass", 1.0);
        });
        assert!(compressed < base_low * 0.5 && (bypassed / base_low - 1.0).abs() < 0.02, "comp={compressed} byp={bypassed} base={base_low}");
    }

    #[test]
    fn master_limiter_clamps_post_sum_peaks() {
        let mut p = OpenMultiband::default();
        disable_all_dynamics(&mut p);
        p.set_param("b1.gain", 12.0);
        p.set_param("b3.gain", 12.0);
        p.set_param("limit.on", 1.0);
        p.set_param("limit.ceiling", -3.0);
        p.set_param("limit.attack", 0.0);
        p.prepare(48_000.0, 256, 2);
        let n = 4096;
        let mut l: Vec<f32> = (0..n).map(|i| 0.4 * (i as f32 * 0.01).sin() + 0.4 * (i as f32 * 0.2).sin()).collect();
        let mut r = l.clone();
        block(&mut p, &mut l, &mut r);
        let peak = l[512..].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        let ceil = db_to_gain(-3.0);
        assert!(peak <= ceil + 0.01, "limiter peak {peak} exceeded ceiling {ceil}");
    }

    /// The numbers a CLAP host may have saved (see [`LAYOUTS`]).
    #[test]
    fn layout_numbers_stay() {
        assert_eq!(LAYOUTS.iter().map(|l| l.sidechain_channels()).collect::<Vec<_>>(), [2, 2, 1, 0]);
    }

    #[test]
    fn zero_latency_reports_and_is_zero() {
        let mut p = OpenMultiband::default();
        p.prepare(48_000.0, 256, 2);
        assert!(p.latency() > 0);
        p.set_param("zeroLatency", 1.0);
        // The new stack is built over a few blocks first; the latency then drops to zero.
        for _ in 0..16 {
            if p.latency() == 0 {
                break;
            }
            block(&mut p, &mut vec![0.0; 256], &mut vec![0.0; 256]);
        }
        assert_eq!(p.latency(), 0);
        // Back to lookahead.
        p.set_param("zeroLatency", 0.0);
        for _ in 0..16 {
            if p.latency() > 0 {
                break;
            }
            block(&mut p, &mut vec![0.0; 256], &mut vec![0.0; 256]);
        }
        assert!(p.latency() > 0);
    }

    #[test]
    fn zero_latency_and_band_count_switches_do_not_click() {
        let mut p = OpenMultiband::default();
        p.prepare(48_000.0, 64, 2);
        let mut prev = 0.0f32;
        let mut worst = 0.0f32;
        for b in 0..300 {
            if b == 80 {
                p.set_param("zeroLatency", 1.0);
            }
            if b == 160 {
                p.set_param("bandCount", 5.0); // 6 bands
            }
            let mut l: Vec<f32> = (0..64).map(|i| ((b * 64 + i) as f32 * 0.02).sin() * 0.4).collect();
            let mut r = l.clone();
            block(&mut p, &mut l, &mut r);
            for v in l {
                worst = worst.max((v - prev).abs());
                prev = v;
            }
        }
        assert_eq!(p.latency(), 0);
        assert_eq!(p.chains[p.cur].bands_active, 6);
        assert!(worst < 0.03, "click step {worst}");
    }

    #[test]
    fn external_sidechain_triggers_key_indicator_and_band_compression() {
        let mut p = OpenMultiband::default();
        disable_all_dynamics(&mut p);
        p.set_param("b1.comp.on", 1.0);
        p.set_param("b1.comp.threshold", -30.0);
        p.set_param("b1.comp.ratio", 10.0);
        p.set_param("b1.comp.keySource", 1.0); // External
        p.prepare(48_000.0, 256, 2);
        let n = 4096;
        let quiet: Vec<f32> = (0..n).map(|i| 0.02 * (i as f32 * 0.01).sin()).collect();
        let loud_key: Vec<f32> = (0..n).map(|i| 0.8 * (i as f32 * 0.05).sin()).collect();
        let (mut l_no_key, mut r_no_key) = (quiet.clone(), quiet.clone());
        block(&mut p, &mut l_no_key, &mut r_no_key);
        let rms_no_key: f32 = (l_no_key[n / 2..].iter().map(|v| v * v).sum::<f32>() / (n / 2) as f32).sqrt();

        p.reset();
        let (mut l_key, mut r_key) = (quiet.clone(), quiet.clone());
        let mut io: [&mut [f32]; 2] = [&mut l_key, &mut r_key];
        let sc: [&[f32]; 2] = [&loud_key, &loud_key];
        p.process_buses(&mut io, Some(&sc), n);
        let rms_key: f32 = (l_key[n / 2..].iter().map(|v| v * v).sum::<f32>() / (n / 2) as f32).sqrt();
        assert!(p.shared.key_present());
        assert!(rms_key < rms_no_key * 0.5, "external key should duck band: no_key={rms_no_key} key={rms_key}");
    }

    #[test]
    fn bad_sidechain_samples_do_not_freeze_a_band() {
        let mut p = OpenMultiband::default();
        disable_all_dynamics(&mut p);
        p.set_param("b1.comp.on", 1.0);
        p.set_param("b1.comp.threshold", -30.0);
        p.set_param("b1.comp.ratio", 10.0);
        p.set_param("b1.comp.keySource", 1.0); // External
        p.set_param("b1.comp.keyHighPass", 100.0); // key filters whose state NaN would poison
        p.set_param("b1.comp.keyBoost", 6.0);
        p.prepare(48_000.0, 256, 2);
        let n = 4096;
        let quiet: Vec<f32> = (0..n).map(|i| 0.02 * (i as f32 * 0.01).sin()).collect();
        let loud_key: Vec<f32> = (0..n).map(|i| 0.8 * (i as f32 * 0.05).sin()).collect();
        let (mut l, mut r) = (quiet.clone(), quiet.clone());
        block(&mut p, &mut l, &mut r);
        let rms_no_key = (l[n / 2..].iter().map(|v| v * v).sum::<f32>() / (n / 2) as f32).sqrt();

        let mut bad_key = loud_key.clone();
        bad_key[10] = f32::NAN;
        bad_key[20] = f32::INFINITY;
        for key in [&bad_key, &loud_key, &loud_key] {
            let (mut l, mut r) = (quiet.clone(), quiet.clone());
            let mut io: [&mut [f32]; 2] = [&mut l, &mut r];
            let sc: [&[f32]; 2] = [key, key];
            p.process_buses(&mut io, Some(&sc), n);
            assert!(l.iter().chain(&r).all(|v| v.is_finite()));
            let rms = (l[n / 2..].iter().map(|v| v * v).sum::<f32>() / (n / 2) as f32).sqrt();
            assert!(rms > 1e-4, "band silenced: {rms}");
            assert!(rms < rms_no_key * 0.5, "band stopped compressing: no_key={rms_no_key} key={rms}");
        }
    }

    #[test]
    fn a_bounce_after_reset_matches_a_fresh_instance_with_auto_gain() {
        let fresh = || {
            let mut p = OpenMultiband::default();
            p.set_param("autoGain", 1.0);
            p.set_param("b1.comp.makeup", 12.0);
            p.prepare(48_000.0, 512, 2);
            p
        };
        let bounce = |p: &mut OpenMultiband| {
            p.set_offline(true);
            p.reset();
            let mut l: Vec<f32> = (0..4096).map(|i| 0.0005 * (i as f32 * 0.01).sin()).collect();
            let mut r = l.clone();
            for (a, b) in l.chunks_mut(512).zip(r.chunks_mut(512)) {
                block(p, a, b);
            }
            l
        };
        let mut played = fresh();
        // Let Auto Gain settle far from unity on loud material.
        for b in 0..200 {
            let mut l: Vec<f32> = (0..512).map(|i| 0.3 * ((b * 512 + i) as f32 * 0.01).sin()).collect();
            let mut r = l.clone();
            block(&mut played, &mut l, &mut r);
        }
        assert_eq!(bounce(&mut played), bounce(&mut fresh()), "a bounce after reset must not depend on what played before");
    }

    /// With every section off the sound is the same on both sides, so Auto Gain has nothing to do: not with short hits and
    /// silence between them, and not when the sound comes back after a pause.
    #[test]
    fn auto_gain_leaves_an_unchanged_sound_alone() {
        let hits = |t: f32, decay: f32| if t % 0.5 < 0.3 { 0.5 * (t % 0.5 / -decay).exp() } else { 0.0 };
        let level = |sound: &str, t: f32| match sound {
            "hits of 5 ms" => hits(t, 0.005),
            "hits of 30 ms" => hits(t, 0.03),
            _ => if (3.0..13.0).contains(&t) { 0.0 } else { 0.25 },
        };
        for (setting, params) in [
            ("as it opens", &[][..]),
            ("with Zero Latency", &[("zeroLatency", 1.0)]),
            ("with an input gain", &[("input", 12.0), ("output", -12.0)]),
            ("with six bands", &[("bandCount", 5.0)]),
        ] {
            for sound in ["hits of 5 ms", "hits of 30 ms", "a pause"] {
                let mut p = OpenMultiband::default();
                disable_all_dynamics(&mut p);
                params.iter().for_each(|(id, v)| assert!(p.set_param(id, *v), "{id}"));
                p.set_param("autoGain", 1.0);
                p.prepare(48_000.0, 64, 2);
                let mut worst = 0.0f32;
                for b in 0..11_000 {
                    let mut l: Vec<f32> = (b * 64..b * 64 + 64).map(|i| level(sound, i as f32 / 48_000.0) * (i as f32 * 0.13).sin()).collect();
                    let mut r = l.clone();
                    block(&mut p, &mut l, &mut r);
                    worst = worst.max(p.autogain.gain_db().abs());
                }
                assert!(worst < 0.01, "{setting}, {sound}: {worst} dB");
            }
        }
    }

    #[test]
    fn mono_after_an_empty_call_works() {
        let mut p = OpenMultiband::default();
        p.prepare(48_000.0, 256, 1);
        p.process(&mut [], 0);
        let mut m = vec![0.1f32; 256];
        p.process(&mut [&mut m[..]], 256);
        assert!(m.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn spectrum_taps_line_up_at_unity() {
        let mut p = OpenMultiband::default();
        disable_all_dynamics(&mut p);
        p.prepare(48_000.0, 512, 2);
        for b in 0..8 {
            let mut l: Vec<f32> = (0..512).map(|i| ((b * 512 + i) as f32 * 0.03).sin() * 0.5).collect();
            let mut r = l.clone();
            block(&mut p, &mut l, &mut r);
        }
        let (mut pre, mut post) = (vec![0.0f32; 2048], vec![0.0f32; 2048]);
        p.shared.read_tap(0, &mut pre);
        p.shared.read_tap(2, &mut post);
        assert!(post.iter().any(|v| *v != 0.0));
        let max_err = pre.iter().zip(&post).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(max_err < 1e-5, "tap alignment error {max_err}");
    }

    /// Writes docs/PARAMETERS.md for the manual: Global, Crossover, Master Limiter, and the
    /// per-band parameter layout (identical across Bands 1 to 6, 592 host parameters total).
    #[test]
    #[ignore]
    fn dump_manual_params() {
        let total = INFO.params.len();
        let n_global = INFO.params.iter().filter(|p| p.group == "Global").count();
        let n_xover = INFO.params.iter().filter(|p| p.group == "Crossover").count();
        let n_lim = INFO.params.iter().filter(|p| p.group == "Master Limiter").count();
        let n_band1 = INFO.params.iter().filter(|p| p.group == "Band 1" || p.group.starts_with("Band 1 ")).count();
        let mut out = format!(
            "# OpenMultiband parameter reference\n\n\
             Generated from the plugin (`cargo test --release --lib dump_manual_params -- --ignored`). \
             OpenMultiband exposes **{total} host parameters**: {n_global} Global, {n_xover} Crossover, {n_lim} Master Limiter, \
             and {n_band1} per band across {MAX_BANDS} bands (4 band strip controls plus 4 dynamics sections per band). \
             Bands 2 through {MAX_BANDS} use the exact same parameter names, ranges, and defaults as Band 1 \
             (`Band 2`..`Band {MAX_BANDS}` and `B2`..`B{MAX_BANDS}`).\n",
        );
        let mut group = "";
        for p in INFO.params.iter() {
            if p.group.starts_with("Band ") && !p.group.starts_with("Band 1") {
                continue;
            }
            if p.group != group {
                group = p.group;
                let heading = if group == "Band 1" {
                    "Per-band controls (Band 1 shown; identical for Bands 2 to 6)".to_string()
                } else if let Some(rest) = group.strip_prefix("Band 1 ") {
                    format!("Per-band {rest} (Band 1 shown; identical for Bands 2 to 6)")
                } else {
                    group.to_string()
                };
                out += &format!("\n## {heading}\n\n| Parameter | Range or choices | Default |\n|---|---|---|\n");
            }
            let (range, default) = match p.unit {
                Unit::Toggle => ("Off, On".to_string(), if p.default >= 0.5 { "On" } else { "Off" }.to_string()),
                Unit::Choice => (p.choices.join(", "), p.choices.get(p.default as usize).copied().unwrap_or("").to_string()),
                _ => (format!("{} to {}", p.format(p.min), p.format(p.max)), p.format(p.default)),
            };
            out += &format!("| {} | {range} | {default} |\n", p.name);
        }
        std::fs::create_dir_all(concat!(env!("CARGO_MANIFEST_DIR"), "/docs")).expect("docs dir");
        std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/PARAMETERS.md"), out).expect("write");
    }

    /// DSP cost on 64-sample blocks (4 bands default vs 6 bands all sections active).
    #[test]
    #[ignore]
    fn dsp_profile() {
        for (name, bands, all_on) in [("4-band default (comps+lim)", 4, false), ("6-band all sections ON", 6, true)] {
            let mut p = OpenMultiband::default();
            p.set_param("bandCount", (bands - 1) as f32);
            if all_on {
                for b in &LAYOUT.bands {
                    for s in &b.sections {
                        p.set_param_index(s.on, 1.0);
                    }
                }
            }
            p.prepare(48_000.0, 64, 2);
            let mut l = vec![0.0f32; 64];
            let mut r = vec![0.0f32; 64];
            let blocks = 4000;
            let t0 = std::time::Instant::now();
            for b in 0..blocks {
                for i in 0..64 {
                    let s = ((b * 64 + i) as f32 * 0.04).sin() * 0.35;
                    l[i] = s;
                    r[i] = s * 0.9;
                }
                block(&mut p, &mut l, &mut r);
            }
            let us = t0.elapsed().as_secs_f64() * 1e6 / blocks as f64;
            let budget = 64.0 / 48_000.0 * 1e6;
            println!("{name:28}: {us:6.1} us/block ({:4.1}% of one core)", 100.0 * us / budget);
        }
    }

    #[test]
    fn external_key_is_in_step_with_each_sections_audio() {
        // One section on at a time, the program as its key: External must match Internal bit for bit.
        // A section after others gets the key delayed by their latency, as it gets their audio.
        let n = 4096;
        let program: Vec<f32> = (0..n).map(|i| (i as f32 * 0.0654).sin() * if i < n / 2 { 0.01 } else { 0.5 }).collect();
        for key_name in ["gate", "comp", "deexp", "decomp"] {
            let run = |external: bool| -> Vec<f32> {
                let mut p = OpenMultiband::default();
                disable_all_dynamics(&mut p);
                p.set_param("bandCount", 0.0);
                p.set_param(&format!("b1.{key_name}.on"), 1.0);
                p.set_param(&format!("b1.{key_name}.threshold"), -20.0);
                p.set_param(&format!("b1.{key_name}.ratio"), 10.0);
                p.set_param(&format!("b1.{key_name}.keySource"), if external { 1.0 } else { 0.0 });
                p.prepare(48_000.0, 256, 2);
                let mut out = Vec::with_capacity(n);
                for chunk in program.chunks(256) {
                    let mut l = chunk.to_vec();
                    let mut r = l.clone();
                    let mut io: [&mut [f32]; 2] = [&mut l, &mut r];
                    if external {
                        p.process_buses(&mut io, Some(&[chunk, chunk]), chunk.len());
                    } else {
                        p.process_buses(&mut io, None, chunk.len());
                    }
                    out.extend_from_slice(&l);
                }
                out
            };
            assert!(run(true) == run(false), "{key_name}: the external key runs ahead of the section's audio");
        }
    }

    /// Stereo steady tones for the switch tests: a 1 kHz and an 80 Hz sine, `t0` samples in.
    fn tones(t0: usize, n: usize, amp: f32) -> (Vec<f32>, Vec<f32>) {
        let tau = std::f32::consts::TAU;
        let l: Vec<f32> = (0..n)
            .map(|i| {
                let t = (t0 + i) as f32 / 48_000.0;
                amp * (0.6 * (tau * 1000.0 * t).sin() + 0.4 * (tau * 80.0 * t).sin())
            })
            .collect();
        let r = l.iter().map(|v| v * 0.8).collect();
        (l, r)
    }

    /// The newest `n` samples of the pre-gain output (what a replay copies), per channel, in time order.
    fn last_pre_gain(p: &OpenMultiband, n: usize) -> [Vec<f32>; 2] {
        std::array::from_fn(|c| {
            let d = &p.out_hist[c];
            let len = d.buf.len();
            (0..n).map(|i| d.buf[(d.pos + len - n + i) % len]).collect()
        })
    }

    /// Zero Latency off: the output repeats the last `lat` samples, then the old chain resumes on its input
    /// `lat` late. Checked bit for bit against an instance that never switched: its output, `lat` late.
    #[test]
    fn zero_latency_off_replays_then_resumes_on_the_same_timeline() {
        let dip = ms_samples(DIP_MS, 48_000.0);
        for (n, look) in [(64usize, 0.0f32), (256, 0.0), (512, 0.0), (64, 10.0)] {
            let make = || {
                let mut p = OpenMultiband::default();
                disable_all_dynamics(&mut p);
                p.set_param("b1.comp.on", 1.0);
                p.set_param("b1.comp.threshold", -30.0);
                p.set_param("b1.comp.ratio", 10.0);
                p.set_param("b1.comp.lookahead", look);
                p.set_param("zeroLatency", 1.0);
                p.prepare(48_000.0, n, 2);
                p
            };
            let (mut sw, mut reference) = (make(), make());
            let t_switch = 24_000 / n * n;
            let (mut sw_out, mut ref_out) = (Vec::new(), Vec::new());
            // The sample at which the switch begins (the new stack is built over a few blocks before it).
            let mut begin = None;
            for t in (0..t_switch + 6_000).step_by(n) {
                if t == t_switch {
                    sw.set_param("zeroLatency", 0.0);
                }
                let (mut l, mut r) = tones(t, n, 0.3);
                block(&mut sw, &mut l, &mut r);
                sw_out.extend_from_slice(&last_pre_gain(&sw, n)[0]);
                if begin.is_none() && matches!(sw.trans, Some(tr) if tr.stage != Stage::Build) {
                    begin = Some(t);
                }
                let (mut l, mut r) = tones(t, n, 0.3);
                block(&mut reference, &mut l, &mut r);
                ref_out.extend_from_slice(&last_pre_gain(&reference, n)[0]);
            }
            let t0 = begin.expect("the switch must begin within the test");
            assert!(t0 >= t_switch, "the switch begins after the change");
            let lat = sw.latency();
            assert!(lat > 0 && reference.latency() == 0, "look {look}: latency {lat}");
            assert_eq!(sw.switches, 1);
            let warm = lat + ms_samples(RETOPO_SETTLE_MS, 48_000.0);
            for t in t0..t0 + dip {
                assert_eq!(sw_out[t].to_bits(), ref_out[t].to_bits(), "n {n} look {look}: dip sample {t}");
            }
            for t in t0 + dip..t0 + lat {
                assert_eq!(sw_out[t].to_bits(), sw_out[t - lat].to_bits(), "n {n} look {look}: replay sample {t}");
            }
            for t in t0 + dip..t0 + warm {
                assert_eq!(sw_out[t].to_bits(), ref_out[t - lat].to_bits(), "n {n} look {look}: resumed sample {t}");
            }
        }
    }

    /// Band count change with the same latency: the heard stack plays bit for bit until the new one has settled.
    #[test]
    fn band_count_switch_keeps_the_heard_stack_until_the_new_one_settles() {
        for n in [64usize, 256, 512] {
            let make = || {
                let mut p = OpenMultiband::default();
                p.prepare(48_000.0, n, 2);
                p
            };
            let (mut sw, mut reference) = (make(), make());
            let t_switch = 24_000 / n * n;
            let (mut sw_out, mut ref_out) = (Vec::new(), Vec::new());
            for t in (0..t_switch + 12_000).step_by(n) {
                if t == t_switch {
                    sw.set_param("bandCount", 2.0); // 4 -> 3 bands
                }
                let (mut l, mut r) = tones(t, n, 0.3);
                block(&mut sw, &mut l, &mut r);
                sw_out.extend_from_slice(&last_pre_gain(&sw, n)[0]);
                let (mut l, mut r) = tones(t, n, 0.3);
                block(&mut reference, &mut l, &mut r);
                ref_out.extend_from_slice(&last_pre_gain(&reference, n)[0]);
            }
            assert_eq!(sw.latency(), reference.latency(), "default settings keep the latency");
            assert_eq!(sw.chains[sw.cur].bands_active, 3);
            assert!(sw.trans.is_none(), "the switch has finished");
            let warm = sw.latency() + ms_samples(RETOPO_SETTLE_MS, 48_000.0);
            for t in t_switch..t_switch + warm {
                assert_eq!(sw_out[t].to_bits(), ref_out[t].to_bits(), "n {n}: heard stack sample {t}");
            }
        }
    }

    /// A change back to the heard topology while the other stack is still being built cancels the build: no switch,
    /// and the heard stack plays bit for bit as if nothing had been asked.
    #[test]
    fn a_change_back_during_the_build_cancels_it() {
        let n = 64usize;
        let make = || {
            let mut p = OpenMultiband::default();
            p.prepare(48_000.0, n, 2);
            p
        };
        let (mut sw, mut reference) = (make(), make());
        for t in (0..24_000).step_by(n) {
            if t == 12_000 {
                sw.set_param("bandCount", 2.0); // 4 -> 3 bands: the build starts
            }
            if t == 12_000 + 2 * n {
                assert!(matches!(sw.trans, Some(tr) if tr.stage == Stage::Build), "a build must be running");
                sw.set_param("bandCount", 3.0); // back to 4 bands before the build ends
            }
            let (mut l, mut r) = tones(t, n, 0.3);
            let (mut l2, mut r2) = (l.clone(), r.clone());
            block(&mut sw, &mut l, &mut r);
            block(&mut reference, &mut l2, &mut r2);
            assert!(l.iter().zip(&l2).all(|(a, b)| a.to_bits() == b.to_bits()), "block at sample {t}");
        }
        assert_eq!(sw.switches, 0, "the build was cancelled, so nothing switched");
        assert!(sw.trans.is_none());
        assert_eq!(sw.chains[sw.cur].bands_active, 4);
    }

    /// The issue 1 reproduction: after a band count, slope or Zero Latency switch the output must not sit at
    /// exact zero for the new chain's refill time. Every case must stay below 10 silent samples.
    #[test]
    fn switches_do_not_mute_the_output() {
        type Case = (&'static str, f32, f32, Option<(&'static str, f32)>);
        let cases: [Case; 5] = [
            ("bandCount", 3.0, 2.0, None),
            ("xoverSlope", 1.0, 2.0, None),
            ("zeroLatency", 1.0, 0.0, None),
            ("zeroLatency", 0.0, 1.0, None),
            ("zeroLatency", 1.0, 0.0, Some(("b1.comp.lookahead", 10.0))),
        ];
        for (param, before, after, look) in cases {
            for b in [64usize, 256, 512] {
                let mut p = OpenMultiband::default();
                if let Some((id, v)) = look {
                    p.set_param(id, v);
                }
                p.set_param(param, before);
                p.prepare(48_000.0, b, 2);
                let total = 96_000usize;
                let switch = 48_000 / b * b;
                let mut out = Vec::with_capacity(total);
                let mut t = 0usize;
                while t < total {
                    if t == switch {
                        p.set_param(param, after);
                    }
                    let mut l: Vec<f32> = (0..b).map(|i| (std::f64::consts::TAU * 1000.0 * (t + i) as f64 / 48_000.0).sin() as f32 * 0.25).collect();
                    let mut r = l.clone();
                    block(&mut p, &mut l, &mut r);
                    out.extend_from_slice(&l);
                    t += b;
                }
                let (mut run, mut longest) = (0usize, 0usize);
                for v in &out[switch..] {
                    run = if v.abs() < 1e-6 { run + 1 } else { 0 };
                    longest = longest.max(run);
                }
                assert!(longest < 10, "{param} {before} -> {after} (look {look:?}), block {b}: {longest} silent samples after the switch");
            }
        }
    }

    /// A switch while the limiter holds gain down must not step the output: the limiter keeps its gain across it.
    #[test]
    fn switch_while_the_limiter_reduces_gain_makes_no_step() {
        let n = 64;
        let mut p = OpenMultiband::default();
        disable_all_dynamics(&mut p);
        p.set_param("b1.gain", 12.0);
        p.set_param("limit.on", 1.0);
        p.set_param("limit.ceiling", -12.0);
        p.set_param("limit.attack", 0.0);
        p.prepare(48_000.0, n, 2);
        let t_switch = 24_000;
        let (mut prev, mut worst_before, mut worst_after, mut reduced) = (0.0f32, 0.0f32, 0.0f32, false);
        for t in (0..t_switch + 6_000).step_by(n) {
            if t == t_switch {
                p.set_param("bandCount", 2.0); // 4 -> 3 bands
            }
            let (mut l, mut r) = tones(t, n, 0.9);
            block(&mut p, &mut l, &mut r);
            reduced |= p.meters().reduction_db > 1.0;
            for v in l {
                let step = (v - prev).abs();
                prev = v;
                if t < t_switch {
                    worst_before = worst_before.max(step);
                } else if t < t_switch + 3_000 {
                    worst_after = worst_after.max(step);
                }
            }
        }
        assert!(reduced, "the limiter must be reducing gain at the switch");
        assert!(worst_after <= worst_before * 1.1, "step across the switch {worst_after} vs steady {worst_before}");
    }

    /// The sections of the new stack carry on from the old ones: started at rest, a slow compressor would be up to
    /// 9 dB too loud after a switch and a slow gate closed. One section at a time, with a steady tone in band 3, or in
    /// the range that goes from band 4 to the new band 5.
    #[test]
    fn a_switch_keeps_the_gain_of_every_section() {
        let n = 64;
        type Settings = &'static [(&'static str, f32)];
        let sections: [(&str, f32, Settings); 6] = [
            ("comp", 0.25, &[("threshold", -30.0), ("attack", 100.0)]),
            ("comp", 0.25, &[("threshold", -30.0), ("detector", 1.0), ("rmsWindow", 300.0)]),
            ("gate", 0.25, &[("attack", 100.0)]),
            ("gate", 0.25, &[("detector", 1.0), ("rmsWindow", 300.0), ("threshold", -20.0)]),
            ("deexp", 0.003, &[("attack", 100.0), ("floor", -90.0)]),
            ("decomp", 0.25, &[("attack", 100.0)]),
        ];
        for (section, amp, settings) in sections {
            for (param, from, to, khz) in [
                ("zeroLatency", 0.0, 1.0, 1.5),
                ("zeroLatency", 1.0, 0.0, 1.5),
                ("bandCount", 3.0, 5.0, 1.5),
                ("bandCount", 3.0, 5.0, 10.5),
                ("xoverSlope", 1.0, 2.0, 1.5),
            ] {
                let mut p = OpenMultiband::default();
                disable_all_dynamics(&mut p);
                for (id, v) in settings.iter().chain(&[("on", 1.0)]) {
                    for b in 1..=MAX_BANDS {
                        assert!(p.set_param(&format!("b{b}.{section}.{id}"), *v), "{section}.{id}");
                    }
                }
                p.set_param(param, from);
                p.prepare(48_000.0, n, 2);
                // Whole periods in every block, so each block reads the same level.
                let level = |p: &mut OpenMultiband| {
                    let mut l: Vec<f32> = (0..n).map(|i| amp * (std::f32::consts::TAU * khz * i as f32 / 48.0).sin()).collect();
                    let mut r = l.clone();
                    block(p, &mut l, &mut r);
                    10.0 * (l.iter().map(|v| v * v).sum::<f32>() / n as f32).max(1e-18).log10()
                };
                let before = (0..2250).map(|_| level(&mut p)).last().unwrap_or(0.0);
                p.set_param(param, to);
                let (mut high, mut low, mut settled) = (f32::MIN, f32::MAX, 0.0);
                for _ in 0..1500 {
                    settled = level(&mut p);
                    high = high.max(settled);
                    // The switch itself dips the level: only what follows it counts as too quiet.
                    if p.switches == 1 && p.trans.is_none() {
                        low = low.min(settled);
                    }
                }
                let what = format!("{section} {settings:?}, {khz} kHz, {param} {from} -> {to}: {before} dB before, {settled} dB in the end");
                assert!(high < before.max(settled) + 1.5, "{what}, up to {high} dB between");
                assert!(low > before.min(settled) - 1.5, "{what}, down to {low} dB between");
            }
        }
    }

    /// Latency that shrinks (4 -> 3 bands, the 10 ms look-ahead band goes): the heard stack plays bit for bit until
    /// the new one is warm, then the 5 ms dip. The reported latency and the output (`cur`) change in the same host
    /// block, and the output is never silent for more than a few samples. Checked at 64, 256 and 512 samples.
    #[test]
    fn a_shrinking_latency_switch_holds_the_heard_stack_until_the_new_one_is_warm() {
        let dip = ms_samples(DIP_MS, 48_000.0);
        for n in [64usize, 256, 512] {
            let make = || {
                let mut p = OpenMultiband::default();
                for b in 1..=3 {
                    p.set_param(&format!("b{b}.comp.lookahead"), 8.0);
                }
                p.set_param("b4.comp.lookahead", 10.0);
                p.prepare(48_000.0, n, 2);
                p
            };
            let (mut sw, mut reference) = (make(), make());
            let before = sw.latency();
            let t_switch = 24_000 / n * n;
            let (mut sw_out, mut ref_out) = (Vec::new(), Vec::new());
            let (mut lat, mut cur) = (before, sw.cur);
            let (mut lat_block, mut cur_block) = (None, None);
            for (k, t) in (0..t_switch + 16_000).step_by(n).enumerate() {
                if t == t_switch {
                    sw.set_param("bandCount", 2.0); // 4 -> 3 bands
                }
                let (mut l, mut r) = tones(t, n, 0.3);
                block(&mut sw, &mut l, &mut r);
                sw_out.extend_from_slice(&l);
                let (mut l, mut r) = tones(t, n, 0.3);
                block(&mut reference, &mut l, &mut r);
                ref_out.extend_from_slice(&l);
                if sw.latency() != lat {
                    lat = sw.latency();
                    lat_block.get_or_insert(k);
                }
                if sw.cur != cur {
                    cur = sw.cur;
                    cur_block.get_or_insert(k);
                }
            }
            let after = sw.latency();
            assert!(after < before, "n {n}: latency {before} -> {after}");
            assert_eq!(sw.switches, 1, "n {n}");
            assert!(lat_block.is_some(), "n {n}: the switch must finish within the test");
            assert_eq!(lat_block, cur_block, "n {n}: the latency and the output switch in different blocks");
            // The dip starts at least `dip + n` samples before the block that switches the output.
            let dip_start = cur_block.unwrap() * n;
            for t in t_switch..dip_start.saturating_sub(dip + n) {
                assert_eq!(sw_out[t].to_bits(), ref_out[t].to_bits(), "n {n}: heard stack sample {t}");
            }
            let (mut run, mut longest) = (0usize, 0usize);
            for v in &sw_out[t_switch..] {
                run = if v.abs() < 1e-6 { run + 1 } else { 0 };
                longest = longest.max(run);
            }
            assert!(longest <= 4, "n {n}: {longest} silent samples after the switch");
        }
    }

    /// While a switch runs, later requests only replace the wanted topology: five changes make at most one more switch.
    #[test]
    fn dragged_values_make_at_most_one_more_switch() {
        let n = 64;
        let mut p = OpenMultiband::default();
        p.prepare(48_000.0, n, 2);
        for k in 0..400 {
            let mut l: Vec<f32> = (0..n).map(|i| ((k * n + i) as f32 * 0.02).sin() * 0.3).collect();
            let mut r = l.clone();
            if k == 2 {
                for v in [0.0f32, 1.0, 2.0, 3.0, 4.0] {
                    p.set_param("bandCount", v); // five values while the first switch runs
                }
            }
            block(&mut p, &mut l, &mut r);
        }
        assert!(p.switches <= 2, "switches {}", p.switches);
        assert!(!p.topology_pending());
        assert_eq!(p.chains[p.cur].bands_active, 5);
    }

    /// Reset or prepare in the middle of a switch leaves the state of a fresh instance with the same settings.
    #[test]
    fn prepare_and_reset_mid_switch_render_like_a_fresh_instance() {
        let tone = |t0: usize, n: usize| -> (Vec<f32>, Vec<f32>) { tones(t0, n, 0.3) };
        let fresh = |sr: f32, n: usize, zero: bool, bands: Option<f32>| {
            let mut p = OpenMultiband::default();
            if let Some(b) = bands {
                p.set_param("bandCount", b);
            }
            p.set_param("zeroLatency", if zero { 1.0 } else { 0.0 });
            p.prepare(sr, n, 2);
            p
        };
        let render = |p: &mut OpenMultiband, n: usize, blocks: usize| -> Vec<f32> {
            let mut out = Vec::new();
            for b in 0..blocks {
                let (mut l, mut r) = tone(b * n, n);
                block(p, &mut l, &mut r);
                out.extend_from_slice(&l);
                out.extend_from_slice(&r);
            }
            out
        };
        // Renders whole blocks until the running switch is in `stage` (a switch builds its stack over a few blocks).
        let until = |p: &mut OpenMultiband, n: usize, stage: Stage| {
            for _ in 0..1000 {
                if matches!(p.trans, Some(t) if t.stage == stage) {
                    return;
                }
                render(p, n, 1);
            }
            panic!("the switch never reached {stage:?}");
        };
        // Reset while the other stack is still being built.
        let mut p = OpenMultiband::default();
        p.prepare(48_000.0, 128, 2);
        p.set_param("bandCount", 2.0);
        render(&mut p, 128, 2);
        assert!(matches!(p.trans, Some(t) if t.stage == Stage::Build), "a build must be running");
        p.reset();
        assert_eq!(render(&mut p, 128, 200), render(&mut fresh(48_000.0, 128, false, Some(2.0)), 128, 200), "reset mid-build");

        // Reset while a band-count change is still settling.
        let mut p = OpenMultiband::default();
        p.prepare(48_000.0, 128, 2);
        p.set_param("bandCount", 2.0);
        until(&mut p, 128, Stage::Warm);
        p.reset();
        assert_eq!(render(&mut p, 128, 200), render(&mut fresh(48_000.0, 128, false, Some(2.0)), 128, 200), "reset mid-warm-up");

        // Reset during a zero-latency-off replay (the latency has grown, the old chain is paused).
        let mut p = OpenMultiband::default();
        p.prepare(48_000.0, 128, 2);
        p.set_param("zeroLatency", 1.0);
        render(&mut p, 128, 12);
        assert!(p.trans.is_none(), "zero latency on must have settled");
        p.set_param("zeroLatency", 0.0);
        until(&mut p, 128, Stage::Replay);
        p.reset();
        assert_eq!(render(&mut p, 128, 200), render(&mut fresh(48_000.0, 128, false, None), 128, 200), "reset mid-replay");

        // Prepare at another rate and block size during the zero-latency dip.
        let mut p = OpenMultiband::default();
        p.prepare(48_000.0, 64, 2);
        p.set_param("zeroLatency", 1.0);
        until(&mut p, 64, Stage::Dip);
        p.prepare(96_000.0, 256, 2);
        assert_eq!(render(&mut p, 256, 80), render(&mut fresh(96_000.0, 256, true, None), 256, 80), "prepare mid-dip");

        // Prepare at another block size while the other stack is still being built.
        let mut p = OpenMultiband::default();
        p.prepare(48_000.0, 64, 2);
        p.set_param("bandCount", 2.0);
        render(&mut p, 64, 2);
        assert!(matches!(p.trans, Some(t) if t.stage == Stage::Build), "a build must be running");
        p.prepare(96_000.0, 256, 2);
        assert_eq!(render(&mut p, 256, 80), render(&mut fresh(96_000.0, 256, false, Some(2.0)), 256, 80), "prepare mid-build");
    }
}
