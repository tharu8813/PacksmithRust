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

## Recent automated revalidation

PR [#177](https://github.com/tharu8813/PacksmithRust/pull/177) exact head `fd664c4e9828031ccf868b28acc573ac98346375`, CI [#935](https://github.com/tharu8813/PacksmithRust/actions/runs/46364386911), passed all three required jobs. Windows Rust tests: 542 passed, 0 failed, 4 ignored; Linux pinned live Minecraft tests: 4 passed. Linux X11 report: 960×640, 394 frames, 288 sampled colors, 10 editor command and 28 native input stages, clean exit, 1 interior update in 2024 ms. The required Windows Mesa input/idle checks passed; the ordinary hosted system OpenGL diagnostic again logged the OpenGL 2.0+ requirement error. The non-gating workflow step's success does not mean that the diagnostic application launched successfully. Earlier physical desktop evidence below remains limited to its recorded commit and debug build.

## Native preview lifecycle extension (verified)

Initial #975/#976 failed at stage 12 in both required native GUI jobs because the renderer used the legacy GL_DEPTH_BITS query in a core context. Correct the production query to the actual draw framebuffer's depth attachment size; retain the minimum 16 bits and all 16 command/28 OS input checks. Corrected exact-head CI #977/#978 passed; #978 Windows Mesa report had 16 command and 28 input stages, Linux X11 report had 16 command and 28 input stages, 533 frames, 960×640, 236 sampled colors, clean exit and 1 interior idle update in 2014 ms.

The command-level native fixture now adds six stages after the original ten: open a generated local cube model with a 16x16 texture, request its real background preview, wait for a nonempty vertex snapshot produced by the actual Glow callback, close the window via its open flag, verify the session and GL state are retired, reopen and draw, then close the clean model tab and verify retirement again. The original clean language tab is restored before the unchanged 28 OS input stages. Windows and Linux report validators require 16 command stages. This is not an OS click on the window close button, a framebuffer comparison of the model, a VRAM measurement, or physical hardware acceptance. Existing historical 10-stage evidence is retained below.

## Project isolation extension (pending CI)

Extend the native command workflow to 25 stages with two isolated projects sharing the same model and PNG paths but different geometry and texture dimensions. Observe the original real GL draw and square thumbnail, start another actual preview worker, switch via the normal clean-project path while its receiver is still occupied, verify CPU session/caches cleared and GL state retired, drain the old generation, open and draw the second model, check half-width geometry and 8x16 texture with tall thumbnail, return to the first project and verify the original saved language tab and catalog. This verifies dimensions and identities, not framebuffer color comparison or physical memory use. Blockstate/item empty-session checks do not exercise actual blockstate/item draws. Keep existing 28 OS input steps and idle/framebuffer/time limits. Corrected CI pending.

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

Automated UI implementation and regression milestone is accepted for the above environments. Physical release acceptance remains open. The planned version-compatibility and distribution-hardening implementation stages have been exercised by CI through PR #177. See [release readiness](RELEASE_READINESS.md) for remaining public-release blockers. Prioritize physical release-build acceptance, real client tests, accessibility and measured performance next. Keep 28 input stages, idle budget, framebuffer and clean-exit gates mandatory; do not lower checks to hide regressions. Reopen UI tasks when manual evidence identifies defects.

## Keyboard focus handshake hardening (pending CI)

PR #189 initial push #985 timed out in Windows Mesa input stage 13 after 25 command stages. Same head #986 passed all jobs. Tab and focus were observed but activation did not complete. To avoid an outstanding Tab racing a stale focus acknowledgment, both drivers now wait for a numbered acknowledgment of each actual Tab release and current widget focus before retrying traversal or sending Enter. Maximum 16 attempts, three seconds per acknowledgment within unchanged overall deadlines. The next stage still requires actual active document state, no programmatic focus or activation. Timeout diagnostics record live focus, observed Enter and tab click. This addresses a plausible timing race; the precise original missed activation mechanism is not proven. Corrected CI pending.

## Repeated model lifecycle extension (pending CI)

The native command workflow now requires 37 stages. After the previously verified 25 stages (PR #188 and subsequent CI #998), reopen the original model and run three additional real worker and Glow draw/window-close cycles. Require correct mesh and texture dimensions, a populated allocated renderer on each draw, and fully retired renderer, texture and CPU session state on each close. Verify the model remains clean, no worker remains running, and the final tab close restores the saved language document. This exercises application-managed GL creation and destruction on CI software GL, not physical VRAM measurement or individual driver handle lifetime. All 28 OS input stages, idle, framebuffer, clean exit and original timeouts remain mandatory.
