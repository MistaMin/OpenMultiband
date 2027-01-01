# OpenMultiband 1.0.2

Update of **OpenMultiband**, the 1-to-6-band Linkwitz-Riley multiband dynamics processor by OpenGrid.
No parameters, defaults or saved-state formats changed: sessions made with 1.0.1 and 1.0.0 Beta open unchanged.

## What is new

- **CLAP with a sidechain:** the external key has its input from the start, also in REAPER, which had none. Until now a session with a key set to External used the section's own input there. It listens to the sidechain now, and hears silence while nothing is connected, as the VST3 does: set such a key to Internal to keep the old sound.
- **External key in step:** every section of a band reacts to the key at the right moment. A section after others reacted 4 to 8 ms early at the defaults. Sessions that use an external key with look-ahead on can sound different for that reason; the internal key is unchanged.
- **Renders in time:** a render that starts the moment a session opens (a render queue, the command line) is in time in the VST3, the CLAP and the Audio Unit with any setting of Zero Latency and Look-Ahead, and starts on the session's own settings. With Auto Gain on, the first seconds of a render can sound slightly different from 1.0.1 for that reason.
- **The end of a render:** the VST3 and the Audio Unit tell the host that they ring on for a moment after the sound has ended. A render could lose that moment: the last 16 ms, up to 0.5 s with a crossover at a very low frequency.
- **Changes while playing:** changing the band count, the crossover slope or Zero Latency no longer mutes the output for a moment, and every section carries on with the gain it had. Behind a Compressor at work the sound was up to 10 dB too loud until the attack had passed.
- **Key Boost:** a sudden jump in frequency no longer makes a section react to a level that is not there, or stop until a reset. Turned up again from 0 dB, it no longer starts with the level of the moment it was turned off. While Key Boost, Boost Freq or Boost Q move, a section can react differently from 1.0.1; fixed settings sound the same.
- **Auto Gain:** the sound no longer starts too loud, or comes back too loud after Solo, after a pause or after all bands were muted, and a soloed band is heard at its own level, where it was brought to the level of the whole sound. A session saved with Auto Gain on and a band soloed can therefore open much quieter or louder than in 1.0.1, by up to 24 dB, until Solo is off. Every export starts the same, where a second CLAP export began with the gain learned in the first.
- **Less work for the computer:** the audio needs about half the CPU of 1.0.1, the editor about a sixth while sound plays.
- **Spectrum displays:** sound that is only in the stereo sides is shown, where it was missing.
- **Editor:** it opens in its own colours on macOS, where it opened too dark; the LV2 shows its meters in REAPER, where they stood still; labels and values are easier to read in every theme; a faded switch shows which way it is set; the right size on scaled displays on Windows and Linux.

The full list is in `CHANGELOG.md`.

## Formats & requirements

- **macOS 11.0 or later (Universal `arm64` + `x86_64`):** VST3, Audio Unit (AU), CLAP, LV2, and PACE Eden-signed AAX (Pro Tools). Developer ID signed and Apple notarized `.pkg` installer.
- **Windows 10 or later (`x64`):** VST3, CLAP, and LV2 via the `OpenMultiband-1.0.2-windows-x64-setup.exe` installer (built by GitHub Actions; unsigned, SmartScreen may prompt).
- **Linux (`x86_64`, glibc 2.35+):** VST3, CLAP, and LV2 via `OpenMultiband-1.0.2-linux-x86_64.tar.gz` (built by GitHub Actions).

## Installation

- **macOS:** Run `OpenMultiband-1.0.2-macos.pkg` and pick the formats you want; the User Manual PDF and licence texts install into `/Library/Application Support/OpenMultiband`.
- **Windows:** Run `OpenMultiband-1.0.2-windows-x64-setup.exe` and choose VST3, CLAP and/or LV2.
- **Linux:** Extract `OpenMultiband-1.0.2-linux-x86_64.tar.gz` (`usr/lib/vst3`, `usr/lib/clap`, `usr/lib/lv2`, `usr/share/doc/openmultiband`).

## Verification passed

- **Automated tests:** the Rust workspace tests (DSP, layout, readability, text entry, Band Link and a new test for each fix) pass on macOS, Windows x64 and Linux x86_64, with 0 clippy warnings; the SDK conformance, soak (200 seeds) and fuzz runs pass, and the bench holds its baseline.
- **Format validators (macOS):** `auval` (`aufx OMbd Ogrd`), `clap-validator`, `pluginval` (strictness 10, VST3, AU & LV2) and `AAX Validator`.
- **Hosts tested (macOS):** REAPER, beside 1.0.1, in VST3, CLAP, Audio Unit and LV2: the same parameters; the sidechain input; every section reacts to an external key as it does to the same sound on its own input; renders from the command line and from the render queue are in time; sessions saved by 1.0.1 open with every value and, once the start is past and with Auto Gain off, sound the same. OpenGrid9, in VST3, Audio Unit and LV2: every control acts, and a saved session comes back with every value.

## Known limits

- **Windows & Linux host testing:** Windows and Linux binaries are built by GitHub Actions and verified by the automated Rust test suite only, not yet in a Windows or Linux DAW.
- **Windows code signing:** The Windows installer is not code-signed, so SmartScreen may ask before running.
- **No standalone app:** plugin formats only.
- **REAPER with no audio device open:** the VST3, the CLAP and the Audio Unit learn of a changed Zero Latency or Look-Ahead only during the next render. That one render is shifted by the difference (10 ms for Zero Latency at the defaults); the next is in time. With an audio device open, every render is in time.
- **Host not retested for 1.0.2:** Pro Tools was tested with 1.0.0 Beta, not again with 1.0.2.
- **Untested macOS hosts:** Logic Pro and Studio One were not tested.

## Release files

- `OpenMultiband-1.0.2-macos.pkg` (+ `.sha256`): signed, notarized universal macOS installer (VST3, AU, CLAP, LV2, AAX, manual & licences)
- `OpenMultiband-1.0.2-windows-x64-setup.exe` (+ `.sha256`): Windows x64 installer (VST3, CLAP, LV2)
- `OpenMultiband-1.0.2-linux-x86_64.tar.gz` (+ `.sha256`): Linux x86_64 archive (VST3, CLAP, LV2)
- `OpenMultiband-User-Manual.pdf`: full user manual and parameter reference
- `opengrid-manifest.json`: OpenGrid Plugin Manager manifest (schema 2)
