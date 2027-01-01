# OpenMultiband 1.0.2 release QA (2027-01-01)

Source: b451710 (version 1.0.2, OpenPluginSDK 6322633), branch `release-1.0.2`. The commit that brings this file changes
texts and one test, `column_fill_matches_the_polygon`. It failed now and then, because all tests share one screen scale
(beside the other window tests in 5 % of 11,492 repeats, now in none of 15,081). The curve fill therefore gets the scale
from its caller; 40 pictures of the editor, at five scales, have the same pixels as before.

The bundles are built from that code on the owner's Mac (Apple silicon, macOS 15): universal x86_64 + arm64, minimum 11.0,
all five formats, signed ad hoc. Windows x64 and Linux x86_64: GitHub Actions run 53169660743 on b451710. Its first try on
Linux stopped at that test, the second passed.

The REAPER part and the rows that name 1576395 come from that commit, before the repairs below. They have to be run again
with a build of b451710 or later.

Signing, notarization, the installers and the checks of the signed bundles follow when the owner releases it.

## What changed since 1.0.1

- The CLAP starts with the layout that has the sidechain, and lists it before plain stereo, because REAPER selects the first
  one that fits the track (OpenPluginSDK). REAPER 7.79 always selects number 0, so number 0 has the sidechain as well. The
  numbers 1 and 2 keep their meaning; plain stereo was 0 in 1.0.1 and is 3 now.
- The fixes merged since 1.0.1 (`CHANGELOG.md`): external key in step, no mute while band count, slope or Zero Latency
  changes, Key Boost, spectrum displays.
- OpenPluginSDK 247999b -> 5fd88a8 -> 6322633.
- The LV2's editor requires the engine, because REAPER gives it to no other; its meters and displays move (OpenPluginSDK).
- No parameter, parameter id, format id or state format changed.

## Repairs after the first QA

A second round of tests on the finished plug-in (7351b49, the same code as 1576395) and a review of the repairs found these.
1.0.1 has every one of them too. The first test in each row fails on the old code; the others guard the repair.

| What was wrong | Before -> now | Commit | Test |
|---|---|---|---|
| Auto Gain on: too loud after Solo, after a pause or after all bands were muted | all bands muted for 5 s: 7 dB, for 20 s: 21 dB; Solo: up to 6 dB -> at most 0.6 dB | a7c33dd | `holds_while_the_output_is_silent`, `solo_mute_and_pauses_do_not_turn_auto_gain_up`, `auto_gain_works_on_while_solo_hides_no_band` |
| Auto Gain on: the first moment after a start is too loud (measured with every section off) | up to 5.0 dB with the longest look-ahead, 3.4 dB at the default one -> 0.0 dB | b451710 | `auto_gain_leaves_an_unchanged_sound_alone` |
| Key Boost jumps from 10 kHz to 100 Hz with 6 dB: the section reacts to a level that is not there | Compressor 18 -> 1.9 dB, Gate 30 -> 8.3 dB (a 1 kHz tone) | a7c33dd | `a_frequency_jump_shows_no_level_that_is_not_there`, `endless_jumps_stay_bounded_and_settle`, `fixed_settings_match_the_biquad` |
| Key Boost turned to 0 dB while a loud tone plays, and up again later: the section reacts to that tone | 20 cases with quiet sound: Compressor 35 dB too quiet for up to 3.1 s, Gate open for up to 4.3 s, De-Expander 7 dB too quiet for up to 5.2 s -> 0.0 dB in all four sections | b451710 | `boosts_its_frequency_and_leaves_the_rest` |
| Zero Latency, band count or slope switched: every section starts again at rest | the 30 cases of the test: 2 to 39 dB off -> at most 1.0 dB; in 1.0.1 a Compressor was up to 10.3 dB too loud | a7c33dd | `a_switch_keeps_the_gain_of_every_section`, `zero_latency_write_during_a_band_grow_reports_inside_the_window` |
| The CLAP has no sidechain in REAPER 7.79 | number 0 is plain stereo -> has the sidechain | a7c33dd | `layout_numbers_stay` |
| The labels B1 to B6 can't be read while sound plays | contrast 1.6:1 in Light -> above 4.5:1 in all seven themes | 900cd06 | `band_tags_read_over_a_loud_spectrum` |
| A faded switch looks off when it is on | -> shows its value in grey | 900cd06 | `faded_switches_show_their_value` |
| VST3 and Audio Unit report no tail; the sound rings on for 16 ms, at low crossovers 490 ms | 0 and none -> 600 ms | 900cd06 | `every_build_passes_the_tail_on` |

Builds of a7c33dd to 13cac2c have a fault of their own, which b451710 repairs: with Auto Gain on, short sounds after a
silence came out too quiet, by 16 dB with a decay of 5 ms and by 2.7 dB with 30 ms.

Left as it is:

- With only some bands muted, Auto Gain matches what is left, because a muted band can be part of a session's sound. When
  three of four bands come back after 20 s, the sound is up to 6 dB too loud for a moment (one band: up to 1.7 dB), as
  before.
- With fewer bands, the band that takes over the range of removed bands starts from its own gain. Behind a Compressor with an
  attack of 100 ms the sound is up to 6.6 dB too loud for a moment (at the default attack not at all; in 1.0.1 8.8 dB).
- When Zero Latency is switched during a change of band count or slope, the delay the host sees changes late: after up to
  41 ms at the default look-aheads, and after up to 93 ms (at 48 kHz 65 ms) when one band has the longest look-ahead and
  the others have none. The test kit allows 50 ms. It is the same in 7351b49; 1.0.1 mutes the output and takes 5 ms.

## Checks

| Check | Result |
|---|---|
| Test list on b451710: lint, clippy, tests, soak over 24 seeds, strict fuzz, bench | PASS, 6 of 6 |
| Soak over 200 seeds on b451710 | PASS |
| `cargo test --release --workspace` on macOS (Apple silicon), Windows x64, Linux x86_64 | 176 passed, 0 failed, 7 ignored on each |
| 400 settings at random, 7351b49 against b451710, without Auto Gain, Key Boost and switches while playing (44.1, 48, 96 kHz, with and without a sidechain) | the same bit for bit, 400 of 400 |
| Auto Gain on steady noise, every section off, 225 states at random (Mute, Solo, bands, crossovers, slope, gains, Zero Latency): the gain it settles at, 13cac2c against b451710 | at most 0.002 dB apart |
| Auto Gain while Zero Latency, band count or slope switch, every section off | noise and a tone: at most 0.01 dB off; hits of 5 ms: 0.2 dB when one falls on the switch of Zero Latency |
| Key Boost in 240 fixed settings, the old filter against the new one, sample by sample | less than -140 dBFS apart |
| Finished bundles: five formats, both slices, minos 11.0, version 1.0.2, signatures whole | PASS |
| Tail the finished bundles report: VST3, Audio Unit, CLAP | 600 ms each (7351b49: 0, none, 600 ms) |
| Layouts of the finished CLAP, by number: channels of the sidechain | 0: 2, 1: 2, 2: 1, 3: none; it starts with 0 |
| auval | 1576395: PASS, 615 checks; 7 warnings of the two known kinds (Tail Time; a default of -0.000000) |
| pluginval strictness 10 without its window tests | finished bundles: PASS for VST3 and LV2. 1576395: PASS for the AU, which warns "Disabling non-main buses failed", as 1.0.1 does |
| clap-validator, finished bundle | 34 passed, 0 failed, 10 skipped |
| AAX Validator, finished bundle | 6 of 6; known warning (gaps between registered fields) |
| Pictures in the manual | 8 of 8 made again from today's editor |

## In REAPER, beside 1.0.1

1576395 in REAPER 7.80, hidden, 48 kHz, no audio device (for the last two rows a silent virtual one). 1.0.1 came from
its installer. Which file was loaded was read from the process.

| Check | VST3 | CLAP | AU | LV2 |
|---|---|---|---|---|
| Parameters: place, id, name, default, steps | 596, all the same | 595, all the same | 595, all the same | 596, all the same |
| Inputs on a track with four channels | 4 | 4 | 4 | 4 |
| A tone on the sidechain for one second, Compressor with external key: level before, during, after (the VST3's ratio control has another curve, so the same position is a lower ratio) | 0.0, -27.2, 0.0 dB | 0.0, -31.9, 0.0 dB | 0.0, -31.9, 0.0 dB | 0.0, -31.9, 0.0 dB |
| External key = internal key when both get the same sound: Decompressor, Gate, Compressor, De-Expander | -212 dB or better | -212 dB or better | -212 dB or better | -212 dB or better |
| Opened and rendered at once, and from the render queue: defaults, Zero Latency on, Look-Ahead 10 ms | in time, 6 of 6 | in time, 6 of 6 | in time, 6 of 6 | in time, 6 of 6 |
| Four sessions of 1.0.1 with settings at random: values that come back | all | all | all | all |
| The same sessions, opened and rendered: how far off in time, 1.0.1 -> 1.0.2 | up to 1481 samples -> 0 | up to 989 samples -> 0 | up to 989 samples -> 0 | 0 -> 0 |
| The same sessions, Auto Gain off and the start past: difference from 1.0.1 | -221, -222, -221, -215 dB | -221, -222, -225, -219 dB (external keys set to Internal) | -221, -222, -221, -219 dB | -221, -222, -221, -219 dB |
| The editor's first pictures (from 0.1 to 1.9 s after it opens) beside a later one: pixels in another colour, 1.0.1 -> 1.0.2 | 94 % -> 0 % | 94 % -> 0 % | 94 % -> 0 % | 94 %, and it stays -> 0 % |
| Noise plays while the editor is open: how much of its picture moves, 1.0.1 -> 1.0.2 | 17 % -> 17 % | 17 % -> 17 % | 17 % -> 17 % | 0 % -> 17 % |
| While it plays: the window closed and opened five times, the plug-in switched offline and back, and removed, with its window open | PASS | PASS | PASS | PASS |

In time means one sample, which the crossover adds in every build. Times below 1 ms show two decimals now, so 13 defaults
read differently (`0.00 ms` for `0.0 ms`); the values are the same.

In 1.0.1 the same external key test failed for the sections after the first: -47, -20 and -43 dB.

## Different from 1.0.1, on purpose

- **The start of a render.** 1.0.1 began every render on its default settings, and early or late when the delay was not the
  default one; the AU could jump into place in the middle. Auto Gain learned from that start, so a render differs at first:
  at worst 12 dB below the sound in the first half second, 48 dB in the second, 60 dB in the fifth.
- **External key with nothing connected.** In REAPER, such a section of the 1.0.1 CLAP used its own input. It hears silence
  now, as in the VST3 of both versions. Set to Internal, such keys sound as in 1.0.1 (each section alone and all four
  together, -211 dB or better).
- **Auto Gain at the start.** The first moment after a start is as loud as the rest; it was up to 5 dB too loud with
  every section off.
- **Auto Gain with Solo, pauses and all bands muted.** The gain holds while nothing is heard and while Solo hides a band. A
  soloed band is therefore quieter than in 1.0.1: by 2.5 to 6 dB in noise, after 5 to 20 s of Solo. In a session opened with
  a band soloed, and in a render of it, the gain is 0 dB until Solo is let go.
- **Key Boost while it moves.** A section can react differently while Key Boost, Boost Freq or Boost Q move, and after Key
  Boost comes back from 0 dB.
- **The moment after a switch** of Zero Latency, band count or slope: the sections keep their gain.
- **The end of a render.** The VST3 and the Audio Unit report 600 ms of tail, so a host can render that much longer.

## Known

- With no audio device open, REAPER passes a changed Zero Latency or Look-Ahead to the VST3, the CLAP and the AU only in the
  next render. That render is shifted by the difference, the one after it is in time; the LV2 is in time in both. With an
  audio device open, the delay shown changes at once and every render is in time (VST3, CLAP, AU).

## Not run here

- The sweep over every parameter (heard and shown), save and reopen, editor open and close in REAPER; OpenGrid9: a QA run of
  its own on this branch.
- On the finished bundles: REAPER, auval, and pluginval for the Audio Unit, which need the plug-in installed.
- Pro Tools (1.0.0 Beta was checked there), Logic Pro (not installed), any host on Windows and Linux.
