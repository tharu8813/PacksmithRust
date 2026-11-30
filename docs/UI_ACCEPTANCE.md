# UI acceptance and outstanding checks

## Verified baseline

Source: PR [#160](https://github.com/tharu8813/PacksmithRust/pull/160), exact head `f3ca6f88a552a5d5d045a337bf032730107cf296`, merged as `bb2b051b22c71a8462b8194c3942c25db294a083`. Push CI [#866](https://github.com/tharu8813/PacksmithRust/actions/runs/46318378130) and PR CI [#867](https://github.com/tharu8813/PacksmithRust/actions/runs/46318394450) succeeded. Evidence below comes from #867 job logs, not a physical desktop.

| Check | Evidence | Status |
|---|---|---|
| Windows Rust tests | 518 passed, 0 failed, 4 ignored | Pass |
| Linux pinned real Minecraft integration | 4 passed | Pass |
| Required Windows Mesa and Linux X11 GUI | 10 command stages + 28 OS input stages, framebuffer and clean exit | Pass |
| Welcome idle Windows | 1 update in 2019 ms | Pass |
| Welcome idle Linux | 1 update in 2014 ms | Pass |
| GL smoke | Required job passed | Pass |
| Windows system OpenGL | egui_glow requires opengl 2.0+ | Failed (non-gating diagnostic) |
| Copilot review | Quota unavailable; no inline review comments | Not performed |

Idle counts exclude boundary updates after 3 s settling; at most 20 interior updates in the 2–5 s accepted sample. They are not FPS, utilization, battery, or a before/after benchmark. The native smoke fixtures verify state, not every visual pixel or every editor operation.

## Automated coverage

The original 12 input steps cover search, editing, save/close and import recovery. Steps 13–14 verify the compact 960×640 logical viewport and keyboard tab activation. Steps 15–22 verify cyclic document shortcuts, JSON inspector toggles, cancellation of dirty close, saved bytes and clean close. Steps 23–28 verify pixel and GLSL inspector toggles and preservation of clean pixel/source/diagnostic state. Fixture creation is programmatic; input actions use native events. Command-level workflow is separate. No physical keyboard or audio-device claim.

## Physical desktop evidence

| Date | Commit | Environment | Steps | Result |
|---|---|---|---|---|
| 2026-11-30 | `8275027` (debug build) | Windows 11 Home 10.0.26300, NVIDIA GeForce RTX 5060, system driver OpenGL 3.3.0 NVIDIA 621.01, 1440×900 smoke window | `scripts/test_native_gui.ps1 -Executable target/debug/packsmith-studio.exe` (no `-SoftwareGl`, no input injection) | Pass: renderer reported as above, 10 editor command steps, framebuffer validated (224 sampled colors), clean exit |

This covers startup and rendering on one hardware driver only. It is not a release build and does not cover DPI scaling, resizing, or interactive input; those rows below remain outstanding.

## Manual acceptance checklist (outstanding unless noted above)

Use a disposable project and back up real projects before testing. Record commit, OS, driver/renderer, resolution, DPI, steps, expected/actual result and evidence. Do not run hosted-CI input injection on a user's desktop.

| Area | Reproduction / pass criteria |
|---|---|
| Windows hardware GL | Launch using system driver, record actual renderer and version; no blank screen or startup failure. Partially verified on one NVIDIA driver (see above); other vendors and release builds outstanding. |
| DPI and resize | At 100/125/150/200% scaling, resize and maximize; header actions reachable, tab scroll works, long names readable, dialogs stay in viewport. |
| Inspector geometry | Resize JSON/pixel panels then shrink window; reopen panels and check canvas space, control accessibility and unchanged data. |
| Keyboard/accessibility | Tab/Shift+Tab, Enter, Ctrl+S/Shift+S/W/PageUp/PageDown, text entry and Korean IME; visible focus, no unintended edits, screen reader naming and ordering. |
| Model | Open wide/compact workbench; orbit, pan, zoom, select elements, change UV, toggle lighting, confirm dirty draft handling and actual GPU output. |
| Sound | On real audio device, analyze, seek, A-B loop, edit, scroll to encoding/recovery/export; save and reopen disposable OGG. |
| Performance | Measure idle welcome, library and each editor separately; record process CPU, GPU, memory and update counts over repeated comparable runs. |
| Game compatibility | Export and manually enable disposable pack in each intended Minecraft version; reload, inspect logs and compare model/texture/shader/sound behavior. |
| File dialogs | Native open/save/import/export and cancellation; verify no unintended changes. |

## Handoff

Automated UI implementation and regression milestone is accepted for the above environments. Physical release acceptance remains open. Prioritize version-specific resource-pack compatibility, migration preflight/export integrity and tests next. Keep 28 input stages, idle budget, framebuffer and clean-exit gates mandatory; do not lower checks to hide regressions. Reopen UI tasks when manual evidence identifies defects.
