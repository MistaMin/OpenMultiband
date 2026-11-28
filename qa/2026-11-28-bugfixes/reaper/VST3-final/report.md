# Plugin QA: VST3: OpenMultiband (OpenGrid)

| Check | Status | Detail |
|---|---|---|
| loads | PASS | VST3: OpenMultiband (OpenGrid), 596 parameters |
| finite output | PASS | peak -7.2 dBFS |
| not silent | PASS | rms -19.6 dBFS |
| deterministic render | PASS | repeat differs by -240.0 dB |
| editor opens | PASS | 1080x821, 5.7% animates by itself |
| every parameter changes the sound | PASS |  |
| every parameter is shown in the GUI | PASS |  |
| state survives save and reopen | PASS |  |
| editor reopens | PASS | 5 close/open cycles |

| # | Parameter | Context | Audio | Visual |
|---|---|---|---|---|
| 0 | Input Gain |  | ok (-2.4 dB) | ok (3.981%) |
| 1 | Output Gain |  | ok (-0.6 dB) | ok (4.564%) |
| 2 | Zero Latency |  | ok (-6.6 dB) | ok (3.629%) |
| 3 | Auto Gain |  | ok (-6.7 dB) | ok (4.222%) |
| 4 | Delta |  | ok (-4.0 dB) | ok (4.431%) |
| 5 | Bands |  | ok (-6.4 dB) | ok (8.856%) |
| 6 | Crossover Slope |  | ok (-1.4 dB) | ok (4.626%) |
| 7 | Crossover 1 |  | ok (-4.3 dB) | ok (4.594%) |
| 8 | Crossover 2 |  | ok (-3.5 dB) | ok (3.828%) |
| 9 | Crossover 3 |  | ok (-5.2 dB) | ok (4.232%) |
| 10 | Crossover 4 | Bands=0.8 | ok (-6.0 dB) | excused (4.184%) |
| 11 | Crossover 5 | Bands=1 | ok (-5.4 dB) | excused (4.790%) |
| 12 | Limiter On |  | ok (-9.3 dB) | excused (4.125%) |
| 13 | Limiter Threshold |  | ok (-2.2 dB) | excused (3.812%) |
| 14 | Limiter Ceiling |  | ok (-7.9 dB) | excused (3.587%) |
| 15 | Limiter Attack | Limiter Threshold=0.5 | ok (-7.9 dB) | excused (5.386%) |
| 16 | Limiter Release | Limiter Clean=0, Limiter Threshold=0.5 | ok (-7.7 dB) | excused (4.737%) |
| 17 | Limiter Stereo Link |  | ok (-25.5 dB) | ok (4.002%) |
| 18 | Limiter Clean | Limiter Threshold=0.5 | ok (-17.6 dB) | excused (6.220%) |
| 19 | Limiter Bass Hold | Limiter Clean=1, Limiter Threshold=0.5 | ok (-26.4 dB) | excused (4.615%) |
| 20 | Limiter Auto Attack |  | ok (-1.9 dB) | ok (4.194%) |
| 21 | Limiter Auto Release |  | ok (-2.0 dB) | ok (4.094%) |
| 22 | Band 1 Gain |  | ok (-0.5 dB) | ok (5.689%) |
| 23 | Band 1 Solo |  | ok (-2.0 dB) | ok (3.946%) |
| 24 | Band 1 Mute |  | ok (-2.0 dB) | ok (7.659%) |
| 25 | Band 1 Bypass |  | ok (-1.9 dB) | ok (3.804%) |
| 26 | B1 Gate On |  | ok (-2.0 dB) | excused (3.668%) |
| 27 | B1 Gate Mode | B1 Gate On=1, B1 Gate Threshold=0.9 | ok (-16.8 dB) | excused (2.764%) |
| 28 | B1 Gate Threshold | B1 Gate On=1 | ok (-15.2 dB) | excused (2.288%) |
| 30 | B1 Gate Range | B1 Gate On=1, B1 Gate Threshold=0.9 | ok (-15.2 dB) | excused (2.502%) |
| 48 | B1 Comp On |  | ok (-1.9 dB) | ok (2.702%) |
| 49 | B1 Comp Threshold |  | ok (-1.9 dB) | ok (4.346%) |
| 50 | B1 Comp Ratio |  | ok (-1.9 dB) | ok (3.973%) |
| 51 | B1 Comp Knee |  | ok (-2.0 dB) | excused (4.173%) |
| 52 | B1 Comp Attack |  | ok (-2.0 dB) | ok (4.034%) |
| 53 | B1 Comp Release |  | ok (-2.0 dB) | ok (4.031%) |
| 56 | B1 Comp Look-Ahead |  | ok (-2.0 dB) | excused (4.260%) |
| 61 | B1 Comp Make-Up |  | ok (-0.5 dB) | ok (5.714%) |
| 62 | B1 Comp Mix |  | ok (-1.9 dB) | ok (4.498%) |
| 68 | B1 DeExp On |  | ok (-2.0 dB) | excused (3.452%) |
| 69 | B1 DeExp Threshold | B1 DeExp On=1 | ok (-8.8 dB) | excused (3.196%) |
| 70 | B1 DeExp Ratio | B1 DeExp On=1 | ok (-49.1 dB) | excused (3.592%) |
| 71 | B1 DeExp Range | B1 DeExp On=1 | ok (-52.3 dB) | excused (3.525%) |
| 90 | B1 DeComp On |  | ok (-2.0 dB) | excused (4.014%) |
| 91 | B1 DeComp Threshold | B1 DeComp On=1 | ok (-20.1 dB) | excused (3.401%) |
| 92 | B1 DeComp Ratio | B1 DeComp On=1 | ok (-20.0 dB) | excused (3.723%) |
| 93 | B1 DeComp Range | B1 DeComp On=1 | ok (-19.6 dB) | excused (3.224%) |
| 117 | Band 2 Gain |  | ok (-0.5 dB) | excused (4.500%) |
| 144 | B2 Comp Threshold |  | ok (-2.0 dB) | excused (4.174%) |
| 212 | Band 3 Gain |  | ok (-0.5 dB) | excused (4.434%) |
| 239 | B3 Comp Threshold |  | ok (-2.0 dB) | excused (4.149%) |
| 307 | Band 4 Gain |  | ok (-0.6 dB) | excused (3.972%) |
| 334 | B4 Comp Threshold |  | ok (-1.9 dB) | excused (3.725%) |
| 402 | Band 5 Gain | Bands=0.8 | ok (-0.2 dB) | excused (4.386%) |
| 429 | B5 Comp Threshold | Bands=0.8 | ok (-16.8 dB) | excused (3.931%) |
| 497 | Band 6 Gain | Bands=1 | ok (-0.5 dB) | excused (4.712%) |
| 524 | B6 Comp Threshold | Bands=1 | ok (-17.2 dB) | excused (4.022%) |
| 595 | Delta |  | ok (-1.0 dB) | ok (4.469%) |
