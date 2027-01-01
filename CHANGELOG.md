# Changelog

## 1.0.2 (unreleased)

- CLAP: the sidechain input for the external key is there from the start, also in REAPER, which had none. Until now a
  session with a key set to External used the section's own input there; it listens to the sidechain now, and hears
  silence while nothing is connected, as the VST3 does. Set such a key to Internal to keep the old sound.
- External key: every section of a band reacts in step with the key. A section after others reacted early, by their delay
  (4 to 8 ms at the defaults, nothing with Zero Latency on). The internal key is unchanged.
- Changing the band count, the crossover slope or Zero Latency during playback no longer mutes the output for a moment: the
  old and the new setting cross-fade, and where the plugin's latency changes, the sound dips for 10 ms.
- After such a change every section carries on with the gain it had, where it started again at rest: behind a Compressor at
  work the sound was up to 10 dB too loud until the attack had passed, and a Gate with a slow attack closed for a moment.
- VST3, CLAP and Audio Unit: a render that starts the moment a session opens (a render queue, the command line) is in time
  with any setting of Zero Latency and Look-Ahead. It was shifted by the difference from the defaults (10 ms with Zero
  Latency on, in the VST3 more), and in the Audio Unit it could jump into place in the middle.
- Key Boost: a sudden jump in frequency (such as 10 kHz to 100 Hz with 6 dB of boost) no longer makes a section react to
  a level that is not there, and fast jumping no longer stops the section until it is reset. Turned up again from 0 dB, it
  no longer starts with the level of the moment it was turned off, which could keep a Compressor at work or a Gate open
  for seconds. Fixed settings sound the same. While Key Boost, Boost Freq or Boost Q move, a section can react differently
  from 1.0.1.
- Audio Unit, AAX and LV2: the first moment of playback or a render runs on the session's settings, where it could run on
  the defaults.
- Audio Unit: a change made before the host starts the audio is kept in the saved session.
- AAX: the external key stays in step in host blocks over 2048 samples.
- VST3: a value sent at the first sample of playback or a render is in place from that sample, where the first
  moments could run on the previous value.
- An offline render no longer lets a block through unprocessed when the host saves in a loop on a busy machine.
- macOS: the editor opens in its own colours. It opened too dark and jumped to them within a second; the LV2 stayed dark
  until something in it was drawn again.
- Windows: the editor keeps its size when it moves to a display with another scale.
- Linux: the editor opens at the right size on high-resolution screens, following the host's scale.
- LV2: the editor shows its meters in REAPER, which gives the engine handle only to an editor that requires it.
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
- The labels of the bands on the spectrum are easy to read in every theme, also while sound plays, and a curve no longer
  covers the threshold label.
- A faded switch shows which way it is set, such as the limiter's Auto Release while Clean is on. It always looked off.
- VST3 and Audio Unit: the plugin tells the host that it rings on for a moment after the sound has ended. A render could
  lose that moment: the last 16 ms, up to 0.5 s with a crossover at a very low frequency.
- With Auto Gain on, playback keeps the gain it has learned from one start to the next, where every press of play
  started measuring again. Every export still starts the same, whatever was played before it.
- With Auto Gain on, the sound no longer comes back too loud after Solo (up to 6 dB), after a pause, or after all bands
  were muted (up to 7 dB after 5 s, 21 dB after 20 s), and the first moment after a start is no longer too loud (up to
  5 dB). While a band is soloed the gain holds, so that band is heard at its own level, where it was brought to the level of
  the whole mix. In a session opened with a band soloed the gain is 0 dB until Solo is off, so that band can be up to 24 dB
  quieter or louder than in 1.0.1.
- The audio processing needs about 1.9 times less CPU than 1.0.1, on average over the settings measured on an Apple M1.
  The sound, the meters and the latency do not change with it.
- The editor needs about 6 times less CPU than 1.0.1 while sound plays. With no sound playing, it needs about 75 times
  less while the pointer moves over buttons or a band's gain changes. The picture does not change with it.
- With no sound playing and nothing moving, the editor no longer redraws, where it drew every frame. Two open editors at
  different window scales still redraw.
- The spectrum displays show the louder of the two channels at each frequency. Sound that is only in the stereo sides was
  missing from them, and sound in one channel read 6 dB low. Mono and centred sound reads as before, wide stereo sound reads
  higher (about 4 dB when the channels have nothing in common). The sound of the plugin is unchanged.
- Builds against OpenPluginSDK 6322633. Parameters and saved state are unchanged.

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
