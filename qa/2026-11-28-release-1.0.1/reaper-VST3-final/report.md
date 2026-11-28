# Plugin QA: VST3: OpenMultiband (OpenGrid)

| Check | Status | Detail |
|---|---|---|
| loads | PASS | VST3: OpenMultiband (OpenGrid), 596 parameters |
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
| 1 | Output Gain |  | ok (-0.6 dB) | ok (4.294%) |
| 49 | B1 Comp Threshold |  | ok (-15.6 dB) | ok (4.504%) |
