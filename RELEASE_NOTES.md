# OpenMultiband 1.0.1

Bug-fix release of **OpenMultiband**, the 1-to-6-band Linkwitz-Riley multiband dynamics processor by OpenGrid.
No parameters, defaults or saved-state formats changed: sessions made with 1.0.0 Beta open unchanged.

## Fixes

- A host call with no audio channels no longer breaks the next mono call.
- A sidechain signal holding NaN or infinite samples no longer freezes or silences a band.
- Reset (transport restart, offline bounce) now also settles Auto Gain, Delta, the Solo / Mute fades and the key hold, so a bounce after a reset matches a fresh instance.
- Where two crossover handles have crossed, clicking grabs the handle drawn under the mouse.
- Closing the editor or losing focus during a Band Link drag ends the host gestures of every linked band.
- The level history keeps short peaks on 60 Hz and 120 Hz displays.
- Auto Gain flushes denormal numbers, so long silences cost no extra CPU on Intel Macs.
- The latency buffer is sized from the real processing chain, so it is long enough at every sample rate.
- The Audio Unit offers its sidechain input from the start, so a host that only reads the input count shows it.
- On macOS, a control's hover highlight clears when the pointer leaves the editor.

## Formats & requirements

- **macOS 11.0 or later (Universal `arm64` + `x86_64`):** VST3, Audio Unit (AU), CLAP, LV2, and PACE Eden-signed AAX (Pro Tools). Developer ID signed and Apple notarized `.pkg` installer.
- **Windows 10 or later (`x64`):** VST3, CLAP, and LV2 via the `OpenMultiband-1.0.1-windows-x64-setup.exe` installer (built by GitHub Actions; unsigned, SmartScreen may prompt).
- **Linux (`x86_64`, glibc 2.35+):** VST3, CLAP, and LV2 via `OpenMultiband-1.0.1-linux-x86_64.tar.gz` (built by GitHub Actions).

## Installation

- **macOS:** Run `OpenMultiband-1.0.1-macos.pkg` and pick the formats you want; the User Manual PDF and licence texts install into `/Library/Application Support/OpenMultiband`.
- **Windows:** Run `OpenMultiband-1.0.1-windows-x64-setup.exe` and choose VST3, CLAP and/or LV2.
- **Linux:** Extract `OpenMultiband-1.0.1-linux-x86_64.tar.gz` (`usr/lib/vst3`, `usr/lib/clap`, `usr/lib/lv2`, `usr/share/doc/openmultiband`).

## Verification passed

- **Automated tests:** the Rust workspace tests (DSP, layout, readability, text entry, Band Link and a new test for each fix) pass with 0 clippy warnings on macOS, Windows x64 and Linux x86_64; the SDK conformance, soak and fuzz runs pass.
- **Format validators (macOS, final signed bundles):** `auval` (`aufx OMbd Ogrd`), `clap-validator`, `pluginval` (strictness 10, VST3 & AU) and `AAX Validator`.
- **Hosts tested (macOS):** REAPER (VST3, CLAP, Audio Unit: audio sweep, state round-trip, deterministic render, editor lifecycle) on the fixed plugin code.

## Known limits

- **Windows & Linux host testing:** Windows and Linux binaries are built by GitHub Actions and verified by the automated Rust test suite only, not yet in a Windows or Linux DAW.
- **Windows code signing:** The Windows installer is not code-signed, so SmartScreen may ask before running.
- **No standalone app:** plugin formats only.
- **Hosts not retested for 1.0.1:** Pro Tools and OpenGrid9 were tested with 1.0.0 Beta, not again with 1.0.1.
- **Untested macOS hosts:** Logic Pro and Studio One were not tested.

## Release files

- `OpenMultiband-1.0.1-macos.pkg` (+ `.sha256`): signed, notarized universal macOS installer (VST3, AU, CLAP, LV2, AAX, manual & licences)
- `OpenMultiband-1.0.1-windows-x64-setup.exe` (+ `.sha256`): Windows x64 installer (VST3, CLAP, LV2)
- `OpenMultiband-1.0.1-linux-x86_64.tar.gz` (+ `.sha256`): Linux x86_64 archive (VST3, CLAP, LV2)
- `OpenMultiband-User-Manual.pdf`: full user manual and parameter reference
- `opengrid-manifest.json`: OpenGrid Plugin Manager manifest (schema 2)
