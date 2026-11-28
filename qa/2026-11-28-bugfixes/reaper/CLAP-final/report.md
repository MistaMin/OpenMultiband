# Plugin QA: CLAP: OpenMultiband (OpenGrid)

| Check | Status | Detail |
|---|---|---|
| loads | PASS | CLAP: OpenMultiband (OpenGrid), 595 parameters |
| finite output | PASS | peak -7.2 dBFS |
| not silent | PASS | rms -19.6 dBFS |
| deterministic render | PASS | repeat differs by -240.0 dB |
| editor opens | PASS | 1080x821, 2.5% animates by itself |
| every parameter changes the sound | PASS |  |
| every parameter is shown in the GUI | PASS |  |
| state survives save and reopen | PASS |  |
| editor reopens | PASS | 5 close/open cycles |

| # | Parameter | Context | Audio | Visual |
|---|---|---|---|---|
| 0 | Input Gain |  | ok (-2.4 dB) | ok (3.975%) |
| 1 | Output Gain |  | ok (-0.6 dB) | ok (5.806%) |
| 2 | Zero Latency |  | ok (-6.6 dB) | ok (4.844%) |
| 3 | Auto Gain |  | ok (-6.7 dB) | ok (3.988%) |
| 4 | Delta |  | ok (-4.0 dB) | ok (3.747%) |
| 5 | Bands |  | ok (-6.4 dB) | ok (5.309%) |
| 6 | Crossover Slope |  | ok (-1.4 dB) | ok (4.943%) |
| 7 | Crossover 1 |  | ok (-4.3 dB) | ok (4.354%) |
| 8 | Crossover 2 |  | ok (-3.5 dB) | ok (4.023%) |
| 9 | Crossover 3 |  | ok (-5.2 dB) | ok (4.763%) |
| 10 | Crossover 4 | Bands=0.8 | ok (-6.0 dB) | excused (5.211%) |
| 11 | Crossover 5 | Bands=1 | ok (-5.4 dB) | excused (4.071%) |
| 12 | Limiter On |  | ok (-9.3 dB) | excused (4.369%) |
| 13 | Limiter Threshold |  | ok (-2.2 dB) | excused (3.759%) |
| 14 | Limiter Ceiling |  | ok (-7.9 dB) | excused (3.741%) |
| 15 | Limiter Attack | Limiter Threshold=0.5 | ok (-7.9 dB) | excused (5.346%) |
| 16 | Limiter Release | Limiter Clean=0, Limiter Threshold=0.5 | ok (-7.7 dB) | excused (4.163%) |
| 17 | Limiter Stereo Link |  | ok (-25.5 dB) | ok (3.872%) |
| 18 | Limiter Clean | Limiter Threshold=0.5 | ok (-17.6 dB) | excused (5.531%) |
| 19 | Limiter Bass Hold | Limiter Clean=1, Limiter Threshold=0.5 | ok (-26.4 dB) | excused (5.019%) |
| 20 | Limiter Auto Attack |  | ok (-1.9 dB) | ok (5.019%) |
| 21 | Limiter Auto Release |  | ok (-2.0 dB) | ok (4.690%) |
| 22 | Band 1 Gain |  | ok (-0.5 dB) | ok (5.015%) |
| 23 | Band 1 Solo |  | ok (-2.0 dB) | ok (3.992%) |
| 24 | Band 1 Mute |  | ok (-2.0 dB) | ok (7.201%) |
| 25 | Band 1 Bypass |  | ok (-1.9 dB) | ok (3.212%) |
| 26 | B1 Gate On |  | ok (-2.0 dB) | excused (3.290%) |
| 27 | B1 Gate Mode | B1 Gate On=1, B1 Gate Threshold=0.9 | ok (-16.8 dB) | excused (2.701%) |
| 28 | B1 Gate Threshold | B1 Gate On=1 | ok (-15.2 dB) | excused (3.056%) |
| 30 | B1 Gate Range | B1 Gate On=1, B1 Gate Threshold=0.9 | ok (-15.2 dB) | excused (3.497%) |
| 48 | B1 Comp On |  | ok (-1.9 dB) | ok (3.288%) |
| 49 | B1 Comp Threshold |  | ok (-1.9 dB) | ok (4.022%) |
| 50 | B1 Comp Ratio |  | ok (-1.9 dB) | ok (4.044%) |
| 51 | B1 Comp Knee |  | ok (-2.0 dB) | excused (3.784%) |
| 52 | B1 Comp Attack |  | ok (-2.0 dB) | ok (4.148%) |
| 53 | B1 Comp Release |  | ok (-2.0 dB) | ok (4.569%) |
| 56 | B1 Comp Look-Ahead |  | ok (-2.0 dB) | excused (4.230%) |
| 61 | B1 Comp Make-Up |  | ok (-0.5 dB) | ok (4.133%) |
| 62 | B1 Comp Mix |  | ok (-1.9 dB) | ok (4.051%) |
| 68 | B1 DeExp On |  | ok (-2.0 dB) | excused (4.097%) |
| 69 | B1 DeExp Threshold | B1 DeExp On=1 | ok (-8.8 dB) | excused (4.516%) |
| 70 | B1 DeExp Ratio | B1 DeExp On=1 | ok (-49.1 dB) | excused (5.261%) |
| 71 | B1 DeExp Range | B1 DeExp On=1 | ok (-52.3 dB) | excused (3.358%) |
| 90 | B1 DeComp On |  | ok (-2.0 dB) | excused (3.915%) |
| 91 | B1 DeComp Threshold | B1 DeComp On=1 | ok (-20.1 dB) | excused (3.707%) |
| 92 | B1 DeComp Ratio | B1 DeComp On=1 | ok (-20.0 dB) | excused (4.231%) |
| 93 | B1 DeComp Range | B1 DeComp On=1 | ok (-19.6 dB) | excused (4.130%) |
| 117 | Band 2 Gain |  | ok (-0.5 dB) | excused (5.102%) |
| 144 | B2 Comp Threshold |  | ok (-2.0 dB) | excused (4.262%) |
| 212 | Band 3 Gain |  | ok (-0.5 dB) | excused (4.476%) |
| 239 | B3 Comp Threshold |  | ok (-2.0 dB) | excused (4.864%) |
| 307 | Band 4 Gain |  | ok (-0.6 dB) | excused (4.044%) |
| 334 | B4 Comp Threshold |  | ok (-1.9 dB) | excused (3.899%) |
| 402 | Band 5 Gain | Bands=0.8 | ok (-0.2 dB) | excused (4.665%) |
| 429 | B5 Comp Threshold | Bands=0.8 | ok (-16.8 dB) | excused (4.312%) |
| 497 | Band 6 Gain | Bands=1 | ok (-0.5 dB) | excused (5.011%) |
| 524 | B6 Comp Threshold | Bands=1 | ok (-17.2 dB) | excused (4.200%) |
| 594 | Delta |  | ok (-0.8 dB) | ok (3.963%) |
