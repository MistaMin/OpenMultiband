# Changelog

## Unreleased

- Key Boost: a large, sudden jump down in frequency (such as 10 kHz to 100 Hz with 6 dB of boost) no longer
  makes a section react to a level that is not there, and fast jumping no longer stops the section until it is
  reset. Fixed settings sound exactly the same. Fast sweeps down across most of the range can sound different
  too, as can smaller jumps down at very high boost and large jumps down with a cut.
- Builds against OpenPluginSDK 5fd88a8. The sound, the parameters and saved sessions are unchanged, except as listed below.
- VST3: a value sent at the first sample of playback or a render is in place from that sample, where the first
  moments could run on the previous value.
- An offline render no longer lets a block through unprocessed when the host saves in a loop on a busy machine.
- Linux: the editor opens at the right size on high-resolution screens, following the host's scale.
- Linux LV2: the editor shows its meters in REAPER, which gives the engine handle only to an editor that requires it.
- Windows: a tooltip hides when the wheel or a key changes the value, and the next one shows the new value.
- VST3: an offline render starts on the session's settings, where the first moments could run on the defaults, and no
  raw input gets into a render.
- CLAP: automating Zero Latency or Look-Ahead no longer lets raw input into a render. In an offline render the host
  learns of the new latency only after the render, so the sound after the change stays shifted by the difference
  (10 ms for Zero Latency, up to 8 ms for Look-Ahead) until its end.
- VST3 on Linux: closing the editor or removing the plugin while the parameter menu is open no longer crashes REAPER,
  and Escape no longer opens a second menu.
- Windows and Linux: a control's hover highlight clears when the pointer leaves the editor.
- Times below 1 ms show two decimals.
- With Auto Gain on, playback keeps the gain it has learned from one start to the next, where every press of play
  started measuring again. Every export still starts the same, whatever was played before it.
- The audio processing needs about 1.9 times less CPU than 1.0.1, on average over the settings measured on an Apple M1.
  The sound, the meters and the latency do not change with it.
- The editor needs about 6 times less CPU than 1.0.1 while sound plays. With no sound playing, it needs about 75 times
  less while the pointer moves over buttons or a band's gain changes. The picture does not change with it.
- With no sound playing and nothing moving, the editor no longer redraws, where it drew every frame. Two open editors at
  different window scales still redraw.
- The spectrum displays show the louder of the two channels at each frequency. Sound that is only in the stereo sides was
  missing from them, and sound in one channel read 6 dB low. Mono and centred sound reads as before, wide stereo sound reads
  higher (about 4 dB when the channels have nothing in common). The sound of the plugin is unchanged.

## 1.0.1 (2026-11-29)

Bug-fix release; no parameters, defaults or saved-state formats changed, so 1.0.0 Beta sessions open unchanged.

- A host call with no audio channels no longer breaks the next mono call.
- A sidechain signal holding NaN or infinite samples no longer freezes or silences a band.
- Reset (transport restart, offline bounce) now also settles Auto Gain, Delta, the Solo / Mute fades and the key hold,
  so a bounce after a reset matches a fresh instance.
- Where two crossover handles have crossed, clicking grabs the handle drawn under the mouse.
- Closing the editor or losing focus during a Band Link drag ends the host gestures of every linked band.
- The level history keeps short peaks on 60 Hz and 120 Hz displays.
- Auto Gain flushes denormal numbers, so long silences cost no extra CPU on Intel Macs.
- The latency buffer is sized from the real processing chain, so it is long enough at every sample rate.
- The Audio Unit offers its sidechain input from the start, so a host that only reads the input count shows it.
- On macOS, a control's hover highlight clears when the pointer leaves the editor.
- Builds against OpenPluginSDK 247999b, which carries GoodLookin DRI in its own tree; the separate GoodLookin DRI
  checkout is no longer needed.

## 1.0.0 Beta (2026-11-25)

First public release.

- 1-to-6-band minimum-phase all-pass-matched Linkwitz-Riley crossover (12, 24 or 48 dB/oct), default 4 bands (120 Hz, 750 Hz, 3.00 kHz).
- Four pure-gain dynamics sections inside every band in signal order: Decompressor, Gate / Expander, Compressor and De-Expander, with automatic per-band latency alignment before summing.
- Per-band Gain (-24 to 24 dB), click-free Bypass, Solo and Mute, plus **Band Link** to adjust matching controls across all active bands together from any band.
- Global post-sum broadband Master Limiter (with Clean mode and Bass Hold), Input / Output Gain, Zero Latency, BS.1770 Auto Gain and phase-matched Delta listening mode.
- Full-band sidechain filtering (internal or external key through simultaneous high-pass, low-pass and bell filters) and look-ahead / auto timing on every per-band section.
- Hardware-accelerated software-rastered editor (1080 x 768 logical, 2x Retina): interactive crossover spectrum with draggable split handles, static transfer curve inside a 4-second level history, 3D spectrum view, collapsible slider panels and seven themes.
- 592 host parameters with whole-dB and whole-ratio readouts matching between editor and host.
- macOS 11 or later, universal (`arm64` + `x86_64`): VST3, Audio Unit, CLAP, LV2 and PACE Eden-signed AAX. Windows x64 and Linux x86_64: VST3, CLAP and LV2.
