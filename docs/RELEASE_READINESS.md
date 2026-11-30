# Release readiness / source-preview handoff

## Decision

The planned distribution-hardening engineering milestone is ready for handoff, not public release approval. Version remains **0.1.0**, channel **source-preview**. The unsigned x64 Windows CI artifact is suitable for controlled evaluation by the project owner, subject to the limitations below. Do not treat a successful CI job or checksum as permission to distribute, proof of a trusted publisher, or certification for all Minecraft versions. No release or tag is created by this handoff.

## Evidence baseline

- PR [#177](https://github.com/tharu8813/PacksmithRust/pull/177), exact tested head `fd664c4e9828031ccf868b28acc573ac98346375`, merged as `a5d03048d29b7175af85ffbfc6e0aa15b41c999e`.
- Push [CI #934](https://github.com/tharu8813/PacksmithRust/actions/runs/46364366731) and PR [CI #935](https://github.com/tharu8813/PacksmithRust/actions/runs/46364386911) succeeded. The detailed numbers below are from #935 job logs. The handoff documentation itself is not yet tested at the time of writing.
- [Windows job](https://github.com/tharu8813/PacksmithRust/actions/runs/46364386911/job/141666581365), [Linux native job](https://github.com/tharu8813/PacksmithRust/actions/runs/46364386911/job/141666581737), [GL smoke job](https://github.com/tharu8813/PacksmithRust/actions/runs/46364386911/job/141666581714).

| Area | Observed evidence | Scope |
|---|---|---|
| Rust | 542 passed, 0 failed, 4 ignored | Offline tests, including combined migration and update snapshot |
| Mojang integration | 4 passed, 0 failed | Pinned 1.20.1, 1.21.4, 1.21.9, 26.3 resource workflows; not game execution |
| Windows Mesa / Linux X11 | Required checks passed | Actual application, framebuffer, 10 command and 28 OS input stages, idle and clean exit |
| Linux idle | 1 interior update in 2024 ms | Welcome screen only, not CPU/GPU utilization |
| Windows ordinary hosted GL | OpenGL 2.0+ requirement error | Non-gating diagnostic failed; do not report as pass |
| Physical Windows | Earlier debug smoke on RTX 5060 at 8275027, documented by PR #175 | One machine/driver; not current release build or interactive acceptance |
| Installer | Real version upgrade, locked executable/manifest/notice refusal, directory conflict preservation, downgrade and missing payload repair passed | Disposable runner; no arbitrary interruption or historical version certification |
| Distribution | Unsigned preview checksum/signature policy passed; expected strict signature rejection and fresh report generation exercised | Not a signed release |
| License collection | 512 notice files, 0 packages without collected text, 0 packages with collection warnings | Collection coverage only, not legal compliance |
| Review | Copilot quota unavailable, no inline comments | Independent review not completed |

Artifact listing for #935 included PacksmithStudio-Windows (21,533,925 bytes), Windows-Native-Diagnostic, Windows-Software-GL-Diagnostic and PacksmithStudio-Linux-Native-Smoke. The Windows upload completed and listed release-verification.json. Artifact metadata and job logs were checked, not the downloaded archive contents independently.

## Engineering milestone

| Stage | Verified PR |
|---|---|
| Payload hashes and fresh verification report | #170 |
| Inventory and notice cross-checks | #171 |
| Allowlisted ZIP layout and bounded extraction | #172 |
| Installer preflight and repair | #173 |
| Update snapshot, checksum and redirect policy | #177 |
| Readiness handoff | This documentation change; CI pending |

Intervening #174 UI changes, #175 hardware evidence, and #176 notice supplementation are retained.

## Owner evaluation checklist

Use a disposable Windows account/project; back up real work. Do not run hosted-CI input injection on a personal desktop. Keep the exact source commit, CI run, artifact hashes and test results together.

1. Build or obtain the artifact from the intended exact-commit successful CI run. Verify the ZIP and installer SHA-256 sidecars before use. Inspect release-verification.json; compare hashes with the selected files. For local build output run `./scripts/verify_distribution.ps1`. It requires the matching checkout and Cargo.lock. The preview policy deliberately allows unsigned files.
2. Extract or install only in a dedicated test folder. Run the release executable with the system graphics driver and record renderer, version, DPI and actual interaction. See [UI_ACCEPTANCE.md](UI_ACCEPTANCE.md). Check Korean IME, native file dialogs, high-DPI/resize, model previews and real audio output.
3. Create, edit, save, close and reopen a disposable pack. Test texture/model/GLSL/sound edits, version comparison and migration, ZIP roundtrip, failed import and recovery, unsaved close and cancellation. Enable the exported pack in each intended real Minecraft client, reload and review logs. Keep original project unchanged.
4. Measure representative large catalogs, high-resolution images and idle editor workloads with process memory, CPU/GPU and update counts. Record baseline/after data; do not infer utilization from idle frames.
5. Record failures with the exact commit, OS, reproduction, expected/actual result and redacted diagnostic files. Fix defects before expanding the acceptance scope.

## Public-release gates (still open)

| Gate | Required evidence |
|---|---|
| Project license and third-party review | Owner's license decision (no root LICENSE at this baseline); check obligations, notices, bundled native code and upstream notice provenance. Zero collection gaps is not clearance. |
| Publisher trust | Owner-approved signing policy and actual trusted certificate if signed release is required; validate EXE and installer with expected thumbprint and timestamp. No private key in repository/CI logs. |
| Signed installer internals | Verify installed payload and uninstaller signing, not just the outer setup signature. |
| Physical acceptance | Current release-build tests on supported drivers/displays; accessibility, audio and file dialogs; see UI checklist. |
| Game acceptance | Real client use on supported versions and documented compatibility limits. |
| Live update/release | End-to-end official published asset and sidecar download with correct IDs, sizes and hashes. Test a controlled publication only with owner approval. |
| Release decision | Version/channel/tag, changelog, reviewed artifacts, known limitations, rollback/recovery instructions and explicit owner approval. |

Use the current strict policy command for signed artifacts only with a trusted certificate thumbprint:
```powershell
./scripts/verify_distribution.ps1 -RequireSigned -ExpectedThumbprint <trusted-thumbprint>
```
The report deliberately retains `public_release_approved=false`, `uninstaller_signature_verified=false`, `installer_payload_signature_verified=false` and `license_review=pending_manual_review`. Never edit those flags to simulate approval. A fresh verification failure invalidates the prior success report. This is not a publishing workflow.

## Next engineering priority

Complete the physical release-build and game acceptance checklist, prioritize reproducible defects and measured editor performance rather than adding unbounded features. Maintain all current CI gates. The current evidence does not establish a percentage of whole-product completion.
