//! ST-9: host behaviour the conformance kit does not drive, plus NaN recovery and large-block dips.

use openmultiband::OpenMultiband;
use openplugin::prelude::*;

fn stereo(frames: usize, value: f32) -> Vec<Vec<f32>> {
    vec![vec![value; frames]; 2]
}

fn run(plugin: &mut OpenMultiband, buffers: &mut [Vec<f32>], frames: usize) {
    let mut io: Vec<&mut [f32]> = buffers.iter_mut().map(|c| c.as_mut_slice()).collect();
    plugin.process(&mut io, frames);
}

fn finite(buffers: &[Vec<f32>]) -> bool {
    buffers.iter().flatten().all(|s| s.is_finite())
}

#[test]
fn process_before_prepare_is_defined() {
    let mut plugin = OpenMultiband::default();
    let mut buffers = stereo(64, 0.5);
    run(&mut plugin, &mut buffers, 64);
    assert!(finite(&buffers));
}

#[test]
fn a_rate_change_without_a_reset_keeps_working() {
    let mut plugin = OpenMultiband::default();
    plugin.prepare(44100.0, 512, 2);
    run(&mut plugin, &mut stereo(512, 0.25), 512);
    plugin.prepare(96000.0, 512, 2); // a device switch: no reset in between
    for _ in 0..200 {
        let mut buffers = stereo(512, 0.25);
        run(&mut plugin, &mut buffers, 512);
        assert!(finite(&buffers));
    }
}

#[test]
fn every_frame_count_up_to_the_buffer_length_works() {
    let mut plugin = OpenMultiband::default();
    plugin.prepare(48000.0, 512, 2);
    for frames in [1usize, 2, 3, 7, 64, 333, 511, 512] {
        let mut buffers = stereo(512, 0.1);
        run(&mut plugin, &mut buffers, frames);
        assert!(finite(&buffers), "frames = {frames}");
    }
}

#[test]
fn nan_input_does_not_poison_crossover_or_autogain() {
    let mut plugin = OpenMultiband::default();
    plugin.set_param("autoGain", 1.0);
    plugin.prepare(48000.0, 256, 2);
    let mut bad = stereo(256, 0.2);
    bad[0][10] = f32::NAN;
    bad[1][20] = f32::INFINITY;
    run(&mut plugin, &mut bad, 256);
    assert!(finite(&bad));
    let mut good = vec![
        (0..512).map(|i| 0.25 * (i as f32 * 0.05).sin()).collect::<Vec<_>>(),
        (0..512).map(|i| 0.25 * (i as f32 * 0.05).sin()).collect::<Vec<_>>(),
    ];
    for _ in 0..8 {
        let mut blk = good.clone();
        run(&mut plugin, &mut blk, 512);
        assert!(finite(&blk));
        good = blk;
    }
    assert!(good[0].iter().any(|v| v.abs() > 0.01), "output silenced after NaN");
}

#[test]
fn zero_latency_switch_completes_inside_a_large_block() {
    let mut p = OpenMultiband::default();
    p.prepare(48_000.0, 4096, 2);
    let tone = |i: usize| 0.25 * (i as f32 * 0.05).sin();
    let mut bufs = vec![(0..4096).map(tone).collect::<Vec<_>>(), (0..4096).map(tone).collect::<Vec<_>>()];
    run(&mut p, &mut bufs, 4096);
    assert!(p.latency() > 0);
    p.set_param("zeroLatency", 1.0);
    let mut bufs = vec![(0..4096).map(tone).collect::<Vec<_>>(), (0..4096).map(tone).collect::<Vec<_>>()];
    run(&mut p, &mut bufs, 4096);
    assert_eq!(p.latency(), 0);
    let silent = bufs[0].iter().filter(|v| **v == 0.0).count();
    assert!(silent < 600 && bufs[0][3000..].iter().any(|v| v.abs() > 0.01), "{silent} silent samples");
}

/// One pass of quiet tone, in blocks of 512.
fn quiet_pass(plugin: &mut OpenMultiband) -> Vec<f32> {
    let mut out = Vec::new();
    for b in 0..20 {
        let tone: Vec<f32> = (0..512).map(|i| 0.02 * ((b * 512 + i) as f32 * 0.05).sin()).collect();
        let mut buffers = vec![tone.clone(), tone];
        run(plugin, &mut buffers, 512);
        out.append(&mut buffers[0]);
    }
    out
}

fn auto_gain_12_db_too_loud() -> OpenMultiband {
    let mut plugin = OpenMultiband::default();
    plugin.set_param("autoGain", 1.0);
    plugin.set_param("output", 12.0);
    plugin.prepare(48000.0, 512, 2);
    plugin
}

/// A CLAP host renders on the instance that played before: the export must not start with the gain
/// learned from playback or from the export before it. Not every host resets, or goes back to real time.
#[test]
fn every_export_starts_as_a_fresh_instance_with_auto_gain() {
    let export = |plugin: &mut OpenMultiband| {
        plugin.set_offline(true);
        plugin.reset();
        quiet_pass(plugin)
    };
    let first = export(&mut auto_gain_12_db_too_loud());
    let mut plugin = auto_gain_12_db_too_loud();
    quiet_pass(&mut plugin);
    assert!(export(&mut plugin) == first, "after playback");
    assert!(export(&mut plugin) == first, "again, still offline");
    plugin.set_offline(false);
    plugin.reset();
    quiet_pass(&mut plugin);
    assert!(export(&mut plugin) == first, "after an export and playback");

    let mut plugin = auto_gain_12_db_too_loud();
    quiet_pass(&mut plugin);
    plugin.set_offline(true);
    // The delay still holds the tone from before, 12 dB up (0.08) as long as nothing is learned.
    let peak = quiet_pass(&mut plugin)[..64].iter().fold(0.0f32, |m, v| m.max(v.abs()));
    assert!(peak > 0.06, "without a reset: {peak}, the learned gain gives 0.02");
}

/// Hosts reset at every start of playback and every seek: what Auto Gain learned by then stays.
#[test]
fn playback_keeps_what_auto_gain_has_learned() {
    let mut plugin = auto_gain_12_db_too_loud();
    for _ in 0..5 {
        quiet_pass(&mut plugin);
    }
    for start in 1..=3 {
        plugin.reset();
        let peak = quiet_pass(&mut plugin).iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(peak < 0.04, "start {start}: {peak}, the input has 0.02 and without the learned gain it is 0.08");
    }
}

/// A new sample rate measures again; switching Auto Gain off and on does not, it only stops applying the gain.
#[test]
fn a_new_rate_forgets_what_auto_gain_has_learned_and_the_switch_does_not() {
    let peak = |plugin: &mut OpenMultiband| quiet_pass(plugin).iter().fold(0.0f32, |m, v| m.max(v.abs()));
    let mut plugin = auto_gain_12_db_too_loud();
    for _ in 0..5 {
        quiet_pass(&mut plugin);
    }
    for (on, low, high) in [(0.0, 0.07, 0.09), (1.0, 0.01, 0.04)] {
        plugin.set_param("autoGain", on);
        quiet_pass(&mut plugin); // the 50 ms glide
        plugin.reset();
        let peak = peak(&mut plugin);
        assert!(peak > low && peak < high, "Auto Gain {on}: {peak}");
    }
    let mut fresh = auto_gain_12_db_too_loud();
    for p in [&mut plugin, &mut fresh] {
        p.prepare(44100.0, 512, 2);
        p.reset();
    }
    assert!(quiet_pass(&mut plugin) == quiet_pass(&mut fresh), "after a change of sample rate");
}

/// Four tones, one in each band, for `blocks` blocks of 512. The level of the output, dB.
fn four_tones(plugin: &mut OpenMultiband, amp: f32, blocks: usize) -> f32 {
    let mut power = 0.0f64;
    for _ in 0..blocks {
        // Whole periods in a block, so blocks join without a step.
        let tone = |i: usize| [1.0, 4.0, 16.0, 64.0].iter().map(|k| amp * (std::f32::consts::TAU * k * i as f32 / 512.0).sin()).sum();
        let mut buffers = vec![(0..512).map(tone).collect::<Vec<f32>>(); 2];
        run(plugin, &mut buffers, 512);
        power += buffers[0].iter().map(|v| f64::from(v * v)).sum::<f64>();
    }
    10.0 * (power / (blocks * 512) as f64 + 1e-30).log10() as f32
}

/// Solo, Mute and a pause are not processing that Auto Gain has to match: the sound comes back as loud as it was,
/// and a soloed band is heard at its own level.
#[test]
fn solo_mute_and_pauses_do_not_turn_auto_gain_up() {
    let mutes = ["b1.mute", "b2.mute", "b3.mute", "b4.mute"];
    for (what, ids, amp) in [("Solo", &["b4.solo"][..], 0.05), ("Mute", &mutes[..], 0.05), ("a pause", &[][..], 0.0)] {
        let mut plugin = OpenMultiband::default();
        plugin.set_param("autoGain", 1.0);
        plugin.prepare(48000.0, 512, 2);
        four_tones(&mut plugin, 0.05, 600);
        let before = four_tones(&mut plugin, 0.05, 20);
        ids.iter().for_each(|id| assert!(plugin.set_param(id, 1.0), "{id}"));
        four_tones(&mut plugin, amp, 1000);
        let during = four_tones(&mut plugin, amp, 20);
        ids.iter().for_each(|id| assert!(plugin.set_param(id, 0.0), "{id}"));
        let after = four_tones(&mut plugin, 0.05, 20);
        assert!((after - before).abs() < 1.0, "{what}: {after} dB after 10 s, {before} dB before");
        // One of four equal tones: 6 dB less than all of them.
        assert!(what != "Solo" || (during - before + 6.0).abs() < 1.0, "soloed band: {during} dB, all four {before} dB");
    }
}

/// Solo on every band hides nothing, so Auto Gain goes on matching.
#[test]
fn auto_gain_works_on_while_solo_hides_no_band() {
    let mut plugin = auto_gain_12_db_too_loud();
    for b in 1..=4 {
        assert!(plugin.set_param(&format!("b{b}.solo"), 1.0));
    }
    for _ in 0..5 {
        quiet_pass(&mut plugin);
    }
    let peak = quiet_pass(&mut plugin).iter().fold(0.0f32, |m, v| m.max(v.abs()));
    assert!(peak < 0.04, "{peak}, the input has 0.02 and without the learned gain it is 0.08");
}
