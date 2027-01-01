# OpenMultiband 1.0.2 release QA (2027-01-01)

Source: 1576395 (version 1.0.2, OpenPluginSDK 6322633), branch `release-1.0.2`; later commits change text only. Built on the
owner's Mac (Apple silicon, macOS 15): universal x86_64 + arm64, minimum 11.0, all five formats, signed ad hoc. Windows x64
and Linux x86_64: GitHub Actions run 53128797415 on the same commit.

Signing, notarization, the installers and the checks of the signed bundles follow when the owner releases it.

## What changed since 1.0.1

- The CLAP starts with the layout that has the sidechain, and lists it before plain stereo, because REAPER selects the first
  one that fits the track (OpenPluginSDK). Every layout id keeps its meaning.
- The fixes merged since 1.0.1 (`CHANGELOG.md`): external key in step, no mute while band count, slope or Zero Latency
  changes, Key Boost, spectrum displays.
- OpenPluginSDK 247999b -> 5fd88a8 -> 6322633.
- The LV2's editor requires the engine, because REAPER gives it to no other; its meters and displays move (OpenPluginSDK).
- No parameter, id or state format changed.

## Checks

| Check | Result |
|---|---|
| Test list on 1576395: lint, clippy, tests, soak over 200 seeds, strict fuzz, bench | PASS, 6 of 6 |
| `cargo test --release --workspace` on macOS (Apple silicon), Windows x64, Linux x86_64 | 167 passed, 0 failed, 7 ignored on each |
| Build: five formats, both slices, minos 11.0, version 1.0.2, signatures whole | PASS |
| auval | PASS, 615 checks; 7 warnings of the two known kinds (Tail Time; a default of -0.000000) |
| pluginval strictness 10 without its window tests: VST3, AU, LV2 | PASS; the AU warns "Disabling non-main buses failed", as 1.0.1 does |
| clap-validator | 34 passed, 0 failed, 10 skipped |
| AAX Validator | 6 of 6; known warning (gaps between registered fields) |
| Pictures in the manual beside today's editor, 2x | 8 of 8 alike; at most 0.08 % of the pixels differ |

## In REAPER, beside 1.0.1

REAPER 7.80, hidden, 48 kHz, no audio device (for the last two rows a silent virtual one). 1.0.1 came from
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

## Known

- With no audio device open, REAPER passes a changed Zero Latency or Look-Ahead to the VST3, the CLAP and the AU only in the
  next render. That render is shifted by the difference, the one after it is in time; the LV2 is in time in both. With an
  audio device open, the delay shown changes at once and every render is in time (VST3, CLAP, AU).

## Not run here

- The sweep over every parameter (heard and shown), save and reopen, editor open and close in REAPER; OpenGrid9: a QA run of
  its own on this branch.
- Pro Tools (1.0.0 Beta was checked there), Logic Pro (not installed), any host on Windows and Linux.
