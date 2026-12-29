//! Worst case of the switch window: a Zero Latency write during a band count grow, at 48 kHz with 2048-sample blocks.
//! The latency change must start inside the 50 ms window (2400 samples). The worst case measured for this setup is
//! 2048 samples after the write, a margin of 352 samples (7.3 ms). A change that pushes it past the window fails here.

use openmultiband::OpenMultiband;
use openplugin::prelude::*;

const SR: f32 = 48_000.0;
const BLOCK: usize = 2048;
/// 50 ms at 48 kHz: the window a latency change must start in after the write that causes it.
const WINDOW: usize = 2400;
/// The band count grows at this block; the Zero Latency write follows `gap` blocks later.
const BAND_BLOCK: usize = 40;

/// Three bands with look-ahead, then a band count grow: the case the sweep found the tightest margin in.
fn grow_setup(p: &mut OpenMultiband) {
    for b in 1..=3 {
        p.set_param(&format!("b{b}.comp.lookahead"), 8.0);
    }
    p.set_param("b4.comp.lookahead", 10.0);
    p.set_param("bandCount", 2.0);
}

fn tone(n0: usize, n: usize) -> (Vec<f32>, Vec<f32>) {
    let mut l = vec![0.0f32; n];
    let mut r = vec![0.0f32; n];
    for i in 0..n {
        let t = (n0 + i) as f32 / SR;
        let s = (std::f32::consts::TAU * 220.0 * t).sin() * 0.25;
        l[i] = s;
        r[i] = 0.9 * s;
    }
    (l, r)
}

/// Offsets, from the Zero Latency write, of every latency change at or after it. A change is seen at the start of the
/// block that first carries it, the same measure the conformance kit uses for its window.
fn offsets_after_zero_latency_write(gap: usize) -> Vec<usize> {
    let mut p = OpenMultiband::default();
    grow_setup(&mut p);
    p.prepare(SR, BLOCK, 2);
    let zl_block = BAND_BLOCK + gap;
    let total = zl_block + (SR as usize / 4) / BLOCK + 2;
    let mut last = p.latency();
    let mut changes = Vec::new();
    let mut n0 = 0usize;
    for k in 0..total {
        if k == BAND_BLOCK {
            p.set_param("bandCount", 3.0);
        }
        if k == zl_block {
            p.set_param("zeroLatency", 1.0);
        }
        let (mut l, mut r) = tone(n0, BLOCK);
        let mut io: [&mut [f32]; 2] = [&mut l, &mut r];
        p.process(&mut io, BLOCK);
        n0 += BLOCK;
        let lat = p.latency();
        if lat != last {
            changes.push(k * BLOCK);
            last = lat;
        }
    }
    let write = zl_block * BLOCK;
    changes.into_iter().filter(|&at| at >= write).map(|at| at - write).collect()
}

#[test]
fn zero_latency_write_during_a_band_grow_reports_inside_the_window() {
    // Gaps of 0 to 4 blocks: the same gaps the switch window probe uses at this block size. Gap 1 is the worst, at 2048.
    for gap in 0..=4 {
        let offsets = offsets_after_zero_latency_write(gap);
        assert!(!offsets.is_empty(), "gap {gap} blocks: Zero Latency never reported a latency change");
        let worst = offsets.iter().copied().max().unwrap_or(0);
        assert!(
            worst <= WINDOW,
            "gap {gap} blocks: the latency change came {worst} samples after the write, the window is {WINDOW} samples"
        );
    }
}
