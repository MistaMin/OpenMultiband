//! Worst case of the switch window: a Zero Latency write during a band count grow. The latency change must start inside
//! the 50 ms window. The worst case is 48 kHz with 2048-sample blocks: 2048 samples after the write, a margin of 352
//! samples (7.3 ms). Low rates with small blocks come next, because the new stack is built one band per callback:
//! 37.7 ms at 22.05 kHz and 30.5 ms at 44.1 kHz with 64 samples. A change that pushes it past the window fails here.

use openmultiband::OpenMultiband;
use openplugin::prelude::*;

/// The window a latency change must start in after the write that causes it.
const WINDOW_MS: f32 = 50.0;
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

fn tone(sr: f32, n0: usize, n: usize) -> (Vec<f32>, Vec<f32>) {
    let mut l = vec![0.0f32; n];
    let mut r = vec![0.0f32; n];
    for i in 0..n {
        let t = (n0 + i) as f32 / sr;
        let s = (std::f32::consts::TAU * 220.0 * t).sin() * 0.25;
        l[i] = s;
        r[i] = 0.9 * s;
    }
    (l, r)
}

/// Offsets, from the Zero Latency write, of every latency change at or after it. A change is seen at the start of the
/// block that first carries it, the same measure the conformance kit uses for its window.
fn offsets_after_zero_latency_write(sr: f32, block: usize, gap: usize) -> Vec<usize> {
    let mut p = OpenMultiband::default();
    grow_setup(&mut p);
    p.prepare(sr, block, 2);
    let zl_block = BAND_BLOCK + gap;
    let total = zl_block + (sr as usize / 4) / block + 2;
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
        let (mut l, mut r) = tone(sr, n0, block);
        let mut io: [&mut [f32]; 2] = [&mut l, &mut r];
        p.process(&mut io, block);
        n0 += block;
        let lat = p.latency();
        if lat != last {
            changes.push(k * block);
            last = lat;
        }
    }
    let write = zl_block * block;
    changes.into_iter().filter(|&at| at >= write).map(|at| at - write).collect()
}

#[test]
fn zero_latency_write_during_a_band_grow_reports_inside_the_window() {
    // Gaps up to the end of the band count switch. At 2048 samples gap 1 is the worst.
    for (sr, block, gaps) in [(48_000.0, 2048, 4), (44_100.0, 64, 40), (22_050.0, 64, 30)] {
        for gap in 0..=gaps {
            let offsets = offsets_after_zero_latency_write(sr, block, gap);
            assert!(!offsets.is_empty(), "{sr} Hz, gap {gap} blocks: Zero Latency never reported a latency change");
            let worst = offsets.iter().copied().max().unwrap_or(0) as f32 / sr * 1e3;
            assert!(worst <= WINDOW_MS, "{sr} Hz, gap {gap} blocks: the latency change came {worst} ms after the write");
        }
    }
}
