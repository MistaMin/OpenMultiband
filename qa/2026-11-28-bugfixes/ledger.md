# OpenMultiband bug-fix QA (2026-11-28), commit 711df57

Scope: the fixes from an outside code review (findings 1-3, 5-10, 15). Not in scope (owner not asked yet):
duplicate DSP parts across crates (12), dead UI code (13), lazy static layer (14).

| # | Item | Code | Evidence | Status |
|---|---|---|---|---|
| 1 | Empty process call no longer drops the mono scratch | src/lib.rs process_buses | `mono_after_an_empty_call_works` (fails on the old code: index panic) | verified |
| 2 | NaN/Inf sidechain does not freeze or silence a band | crates/dynamics/src/detector.rs | `bad_sidechain_samples_do_not_freeze_a_band` (fails on the old code) | verified |
| 3 | reset() snaps Auto Gain, dip, Delta, solo/mute fades, key hold | src/lib.rs snap_glides | `a_pass_after_reset_matches_a_fresh_instance_with_auto_gain` (fails on the old code) | verified |
| 4 | Dimmed controls after a toggle click | none: not reproducible | `clicking_a_toggle_updates_dimmed_controls` passes on the old and new code | no change needed |
| 5 | Crossed crossover handle grabbed where drawn | src/ui/mod.rs xovers_by_freq | `a_crossed_crossover_is_grabbed_where_it_is_drawn` (fails on the old code); 6-band screenshot | verified |
| 6 | Focus loss / close mid-drag ends linked gestures | src/ui/mod.rs focus_changed, Drop | `focus_loss_mid_drag_ends_linked_gestures` (fails on the old code) | verified |
| 7 | History keeps peaks on 60/120 Hz ticks | src/ui/mod.rs tick | code read; `meters_read_and_fall_as_specified` passes | unverified on a real 60/120 Hz display |
| 8 | Auto Gain denormal flush | src/autogain.rs | Auto Gain unit tests pass | verified (no x86 CPU measurement) |
| 9 | Crossover coefficients shared per sample | src/crossover.rs | crossover null tests pass (same output) | no measurable gain, see perf |
| 10 | FFT twiddles hoisted | src/ui/analyser.rs | spectrum tests and screenshots | verified |
| 15 | Max latency from the real chain | src/lib.rs max_latency_samples | 48 kHz: 2048 >= worst case 2023; 8 kHz: 368 >= 363 | verified by arithmetic |

## Checks

| Check | Result |
|---|---|
| cargo test --release --workspace | PASS |
| openplugin commit tester full tier (lint, clippy, test, soak, fuzz, bench) on the same tree | PASS 6/6 |
| clippy --all-targets | PASS, 0 warnings |
| Build: universal (arm64 + x86_64) VST3, AU, CLAP, LV2, AAX | PASS |
| auval -v aufx OMbd Ogrd | PASS |
| clap-validator | PASS 34/34, 0 warnings |
| pluginval strictness 10, VST3 and AU | PASS |
| Editor frame cost @2x, min of 4 interleaved runs, old/new | 12.37/12.19, 14.11/14.04, 14.15/14.15, 8.14/8.15 ms: unchanged |
| DSP cost, min of 8 interleaved runs, old/new | 4 bands 26.3/27.4 us, 6 bands all on 112.7/114.9 us per 64-sample block; load average 60-89 from another session's link jobs: within noise, no gain |
| Screenshots (8 pages, 1x) | looked at: no regressions |
| GitHub Actions Windows x64 / Linux x86_64 (run 46130834615, 711df57) | PASS (tests + packaging; not tested in a Windows or Linux DAW) |
| REAPER 7 suite, VST3 / CLAP / AU, the 2026-11-24 55-parameter selection + same exceptions | PASS 9/9 checks each, 0 DEAD / SILENT / NOT SHOWN; lsof: user-folder builds loaded (reaper/*-final) |
| Full 596-parameter REAPER sweep | SKIPPED: background runs lost file access when the session went idle; a partial run reached 188 parameters before it stopped; its results were not read |
| AAX Validator, Pro Tools | SKIPPED: needs PACE signing and a system install (owner approval) |
