# OpenMultiband 1.0.1 release QA (2026-11-28)

Scope: release of the bug fixes verified in `qa/2026-11-28-bugfixes` (commit 711df57).
The table below is the first release pass, on commit 7c63076 with OpenPluginSDK 1777483 (only the conformance kit changed
since 07f97e1). It was stopped before the AAX Validator and the Windows build finished, and its signed `.pkg` is superseded.

Port to OpenPluginSDK 247999b (AU effect starts with its sidechain element; macOS editor gets a move to (-1, -1) when the
pointer leaves): cargo test 112/112, clippy 0 warnings; unsigned build: auval PASS (2 input buses, bus 1 "Sidechain"),
pluginval strictness 10 AU PASS, clap-validator 34/34; REAPER AU suite on 2 parameters + load/render/state/editor PASS
(`reaper-AU-sdk247999b/report.md`). Signing, notarization, the other validators and the Windows/Linux builds are still to rerun.

| Check | Result |
|---|---|
| cargo test --release --workspace (macOS, clean tree at 7c63076) | PASS, 112 passed, 0 failed |
| Build: universal (arm64 + x86_64), macOS 11.0 minimum: VST3, AU, CLAP, LV2, AAX | PASS (`lipo`, `vtool`), bundle version 1.0.1 |
| PACE Eden signing (AAX, wrap GUID BD5F8E40-E806-11F1-8EC5-005056920FF7) | PASS (`wraptool verify`) |
| Developer ID signing, .pkg notarization and stapling | PASS: notarytool Accepted, stapler validate, spctl `Notarized Developer ID` |
| User manual PDF | builds, 15 pages, first page looked at |
| auval -v aufx OMbd Ogrd (signed AU, user folder) | PASS, component version 1.0.1 |
| clap-validator (signed CLAP) | PASS 34/34, 0 warnings, 10 skipped |
| pluginval strictness 10, signed VST3 and AU | PASS |
| AAX Validator (signed AAX) | see validators/aax |
| GitHub Actions run 46192660726 (7c63076): Windows x64 installer, Linux x86_64 archive | see report |
| REAPER suite | not rerun: same plugin code as `qa/2026-11-28-bugfixes/reaper` (9/9 VST3, CLAP, AU) |
| Pro Tools, OpenGrid9 | SKIPPED for 1.0.1 (tested with 1.0.0 Beta) |

## Final release pass (2026-11-29), commit 3057302, OpenPluginSDK 247999b

| Check | Result |
|---|---|
| Signing pre-flight (Developer ID, AC_NOTARY, wraptool, iLok) | PASS |
| Build: universal (arm64 + x86_64), macOS 11.0 minimum: VST3, AU, CLAP, LV2, AAX, clean tree | PASS (`lipo`, `vtool`) |
| PACE Eden signing (AAX) | PASS (`wraptool verify`) |
| `OpenMultiband-1.0.1-macos.pkg`: Developer ID, notarized, stapled | PASS: Accepted, `Notarized Developer ID`; 8,053,910 bytes, SHA-256 fae7f216bd84... |
| Installer size vs 1.0.0 Beta (14.6 MB) | VST3 / AU / AAX shells 9.1-9.5 MB -> 3.3-3.4 MB (`__TEXT` 3.1 MB -> 1.2 MB, now the CLAP's size plus the shell); CLAP, LV2 and docs unchanged. All formats load 595/596 parameters and pass below |
| auval (signed AU) | PASS, version 1.0.1, 2 input buses (bus 1 "Sidechain") |
| clap-validator (signed CLAP) | PASS 34/34, 0 warnings |
| pluginval strictness 10 (signed VST3, AU) | PASS |
| REAPER VST3 / CLAP / AU, 2-parameter suite (load, render, determinism, editor, state, reopen) | PASS 9/9 each; `lsof`: signed user-folder builds (`reaper-*-final/`) |
| AAX Validator 2024.6 (signed AAX) | PASS 6/6; one warning ("gaps between registered fields"), the same as the 1.0.0 Beta run (`validators-final/aax`, local only) |
| GitHub Actions run 46202492481 (3057302): Windows x64 tests + Inno Setup installer, Linux x86_64 tests + archive | PASS; `OpenMultiband-1.0.1-windows-x64-setup.exe` 2,854,636 bytes (4fc0aed604a7...), `OpenMultiband-1.0.1-linux-x86_64.tar.gz` 5,577,855 bytes (67f346de182c...), checksums verified after download |
| Full parameter sweep, Pro Tools, OpenGrid9, Windows / Linux DAWs | SKIPPED for 1.0.1 |
