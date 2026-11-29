# Rust rewrite roadmap

Status vocabulary: **source implemented** means code was written, not that it compiled or passed runtime tests. **unverified** means execution is still required. **planned** means not implemented.

## R0 - Native foundation
- Source implemented: VS Code Windows MSVC debug launch/attach, Cargo tasks and recommended extensions; local F5 and breakpoints unverified.
- Source implemented: egui/eframe desktop shell, native dialogs, Korean font loading from local system, resource catalog, project file layout, worker threads, basic cancellation.
- Verified: Windows cargo check, cargo test, release build and artifact upload through PR #34. Unverified: Windows launch, Korean input and font rendering.
- Acceptance gate: Windows CI passes, lockfile checked in, local app starts, smoke-test new/open/close project.

## R1 - Base resource pipeline
- Source implemented: official Mojang manifest and client JAR, metadata/asset index, SHA-1 and size checks, versioned JAR cache, external asset object cache, optional eight-thread full asset retrieval, lazy retrieval, metadata fallback/manual override.
- Source implemented: pack overlay, safe relative paths, staging ZIP import, ZIP output with JSON/PNG checks, original separation.
- Unverified: actual network tests for old stable, recent stable, snapshot, cancelled/resumed downloads, corrupted cache, compatibility with Python projects. ZIP import now stages a complete merged pack before swapping directories and attempts rollback on rename failure (PR #1 merged; Windows CI passed). An interrupted swap can leave `.packsmith-import-backup`; project opening refuses until the user inspects it. Directory traversal checks are not a sandbox against malicious concurrent filesystem changes.

## R2 - Editor foundation
- Source implemented: category catalog, search/filter, thumbnail page, related files, tabs, saved/dirty state, undo/redo, recursive typed JSON forms, PNG editor, GLSL syntax/heuristic validation and completion, optional external glslang.
- Unverified: actual GUI interaction, performance with tens of thousands of assets, high-resolution images, compiler error mapping. Basic GLSL diagnostics are heuristics; not a full parser. Import preprocessing is approximate.
- Merged with Windows CI passing: asynchronous thumbnail queue (#2), grouped block/item catalog (#3), typed JSON reference graph (#4).
- Planned: virtualized grid, persistent recent sessions, robust undo grouping, workspace-level autosave/backup and guided import recovery, rich JSON schemas per game version.

## R3 - Professional rendering and authoring
- Merged (PR #5, Windows CI passed): bounded file-parent resolution, texture alias resolution, inherited element/texture/display data and face texture inspection. See docs/MODEL_RESOLUTION.md.
- Merged (PR #6, Windows CI passed): CPU cuboid mesh generation, default and explicit UVs, UV rotation, element rotation/rescale, material metadata, partial diagnostics. See docs/MESH_BAKING.md.
- Merged (PR #7, Windows CI passed): interactive orthographic textured preview using existing egui/Glow GPU rasterization, CPU projection and painter ordering. See docs/MODEL_VIEWPORT.md.
- Merged (PR #8, Windows CI passed): debounced live model/texture preview with open-document snapshots, single background worker and generation gating. See docs/LIVE_PREVIEW.md.
- Merged (PR #9, Windows CI passed): native Glow depth-tested preview with alpha cutout and legacy fallback. See docs/DEPTH_VIEWPORT.md.
- Merged (PR #10, Windows CI passed): automatic alpha classification, separate opaque and translucent passes, triangle depth ordering, cutout toggle. See docs/TRANSLUCENT_PREVIEW.md.
- Merged (PR #11, Windows CI passed): alpha-aware orthographic element picking, element selector and GPU/fallback selection highlight. See docs/ELEMENT_PICKING.md.
- Merged (PR #12, Windows CI passed): transactional local element transform inspector, XYZ constrained drag and translation ghost, undo integration. See docs/ELEMENT_TRANSFORM.md.
- Merged (PR #13, Windows CI passed): direct XYZ arrow picking, rotation inspector and baked geometry draft wireframe. See docs/GIZMO_ROTATION.md.
- Merged (PR #14, Windows CI passed): move/resize/rotate tool modes, positive-bound resize handles and projected single-axis rotation ring with snapping. See docs/RESIZE_ROTATE_GIZMOS.md.
- Merged (PR #15, Windows CI passed): local element list, add/duplicate/reorder/delete, stale-safe selection after rebake. See docs/ELEMENT_MANAGEMENT.md.
- Merged (PR #16, Windows CI passed): per-face UV/texture draft inspector, texture canvas, region drag/resize, mirror and rotation. See docs/UV_EDITOR.md.
- Merged (PR #17, Windows CI passed): face management and batch texture, UV reset/full and rotation operations; preserve selection across verified element edits. See docs/FACE_MANAGEMENT.md.
- Merged (PR #18, Windows CI passed): shared visual texture browser with search, category/namespace/modified filters, alias preference and asynchronous cached thumbnails. See docs/TEXTURE_BROWSER.md.
- Merged (PR #19, Windows CI passed): responsive floating model workbench with independent inspector tabs, width control and root-targeted save/undo/redo. See docs/MODEL_WORKBENCH.md.
- Merged (PR #20, Windows CI passed): bounded blockstate rule analysis, inferred state properties, condition matching, weighted model choices and original model workbench navigation. See docs/BLOCKSTATE_INSPECTOR.md.
- Merged (PR #21, Windows CI passed): seeded weighted blockstate choice, X/Y quarter-turn mesh composition and read-only snapshot viewport. See docs/STATE_PREVIEW.md.
- Merged (PR #22, Windows CI passed): face-frame UV lock correction for conventional rotated blockstate cuboids, including cropped/mirrored UV coordinates. See docs/UV_LOCK.md.
- Merged (PR #23, Windows CI passed): transactional variant condition/candidate forms, model catalog selection, rotation/weight/UV lock, overlap and stale-edit checks. See docs/VARIANTS_EDITOR.md.
- Merged (PR #24, Windows CI passed): nested multipart condition and candidate forms, rule duplication/order/delete, stale-array checks. See docs/MULTIPART_EDITOR.md.
- Merged (PR #25, Windows CI passed): independent debounced state preview worker, live selection and document/dependency invalidation, stale-result gating. See docs/LIVE_STATE_PREVIEW.md.
- Merged (PR #26, Windows CI passed): modern item definition branch inspector, manual condition/select/range inputs and original-model navigation. See docs/ITEM_DEFINITION.md.
- Merged (PR #27, Windows CI passed): generated item sprite layer flattening, alpha boundary extrusion and preview-only texture integration. See docs/GENERATED_ITEM.md.
- Merged (PR #28, Windows CI passed): display context form editing and fixed-origin transformed mesh preview. See docs/DISPLAY_TRANSFORM.md.
- Merged (PR #29, Windows CI passed): transactional item definition tree and node forms, wrapping, replacement, list authoring and shared model picker. See docs/ITEM_EDITOR.md.
- Merged (PR #30, Windows CI passed): live item leaf composition, display-context selection/transform and independent debounced preview. See docs/LIVE_ITEM_PREVIEW.md.
- Merged (PR #31, Windows CI passed): item tint source previews, manual RGB, generated layer and cuboid face color multiplication. See docs/ITEM_TINT.md.
- Merged (PR #32, Windows CI passed): bounded texture animation metadata parser and standalone PNG playback, frame navigation and preview interpolation. See docs/TEXTURE_ANIMATION.md.
- Merged (PR #33, Windows CI passed): animated cuboid textures in model/state/item views, tint source integration and bounded playback controls. See docs/ANIMATED_MODEL_TEXTURES.md.
- Merged (PR #34, Windows CI passed): visual animation timeline, metadata draft editing and unsaved sidecar creation. See docs/ANIMATION_EDITOR.md.
- Planned: order-independent transparency, game lighting, UV editor, element transforms, blockstate variants, item model conditions, entity textures, animation timeline.
- Planned: shader language server or semantic parser, stage linking, version-aware Mojang preprocessor, GPU preview; compiler bundles only after license/release checks.
- Merged (PR #35, Windows CI passed): in-memory pixel layer stack, alpha composition, layer properties and stack-wide undo. See docs/PIXEL_LAYERS.md.
- Merged (PR #36, Windows CI passed): project-local versioned layer storage, integrity checks and restoration. See docs/LAYER_STORAGE.md.
- Merged (PR #37, Windows CI passed): active-layer rectangle selection, project-session clipboard, bounded move and transform, brush/fill clipping. See docs/PIXEL_SELECTION.md.
- Merged (PR #38, Windows CI passed): pixel-aligned line, rectangle and ellipse tools with scanline preview and single-operation history. See docs/PIXEL_SHAPES.md.
- Merged (PR #39, Windows CI passed): project-local RGBA palette, recent colors, sampled color extraction and selection-aware replacement. See docs/PIXEL_PALETTE.md.
- Merged (PR #40, Windows CI passed): canvas-focused keyboard commands, Shift aspect/angle constraints and bounded 1–16px outline width. See docs/PIXEL_SHORTCUTS.md.
- Merged (PR #41, Windows CI passed): active-layer image adjustments and bounded before/after preview. See docs/PIXEL_EFFECTS.md.
- Merged (PR #42, Windows CI passed): exact non-mutating selection move composite preview with bounded fallback. See docs/PIXEL_MOVE_PREVIEW.md.
- Merged (PR #43, Windows CI passed): alpha-aware spatial filters, exact native-resolution cached preview and bounded application. See docs/PIXEL_FILTERS.md.
- Merged (PR #44, Windows CI passed): RGB median-cut/project palette quantization, Floyd–Steinberg and Bayer dithering. See docs/PIXEL_QUANTIZE.md.
- Merged (PR #45, Windows CI passed): fixed-grid animation source frame selection, copy/swap/clear and native layer editing. See docs/PIXEL_SHEET.md.
- Merged (PR #46, Windows CI passed): explicit paired animation save with checksummed recovery journal and guarded project mutations. See docs/ANIMATION_PAIR_SAVE.md.
- Merged (PR #47, Windows CI passed): bounded structural sheet insert/duplicate/delete with immediate paired save and history reset. See docs/ANIMATION_STRUCTURE.md.
- Merged (PR #48, Windows CI passed): bounded session-local structural pair undo/redo, conservative stale-state and saved-baseline checks. See docs/ANIMATION_HISTORY.md.
- Merged (PR #49, Windows CI passed): individual frame PNG import/export with explicit resize, preview and undo. See docs/ANIMATION_FRAME_IO.md.
- Merged (PR #50, Windows CI passed): multi-PNG sheet assembly with explicit order, frame dimensions/timing and paired structural history. See docs/ANIMATION_BATCH.md.
- Merged (PR #51, Windows CI passed): bounded frame ZIP batch export in physical or playback order with timing manifest. See docs/ANIMATION_BATCH_EXPORT.md.
- Merged (PR #52, Windows CI passed): paginated physical-slot thumbnail navigation, source/target selection and live cache invalidation. See docs/ANIMATION_THUMBNAILS.md.
- Merged (PR #53, Windows CI passed): bounded generic PBR height/normal map generator, preview and safe external PNG export. See docs/PBR_MAPS.md.
- Merged (PR #54, Windows CI passed): LabPBR 1.3 normal/specular packing with material controls, channel inspection and no-clobber external export. See docs/LABPBR.md.
- Merged (PR #55, Windows CI passed): binary per-pixel LabPBR specular material mask, rectangle/single pixel/color selection, independent alternate material, and mask preview. See docs/LABPBR_MASKS.md.
- Merged (PR #56, Windows CI passed): freehand binary mask brush, bounded independent undo/redo and strict external black/white PNG mask I/O. See docs/LABPBR_MASK_EDIT.md.
- Merged (PR #57, Windows CI passed): separate normal-map AO/height override mask with independent history and PNG exchange; preserves base XY. See docs/LABPBR_NORMAL_MASK.md.
- Merged (PR #58, Windows CI passed): versioned project-local LabPBR settings and binary masks, explicit atomic save/restore, source fingerprint validation and bounded JSON. See docs/LABPBR_STORAGE.md.
- Merged (PR #59, Windows CI passed): direct new project PBR companion creation, exact RGBA read-only inspection, source revision and no-clobber guards. See docs/LABPBR_COMPANIONS.md.
- Merged (PR #60, Windows CI passed): guarded existing PBR override replacement, exact inspected-byte comparison and editor-only version backups. See docs/LABPBR_COMPANION_UPDATE.md.
- Merged (PR #61, Windows CI passed): metadata-aware frame-local generic and LabPBR normal sampling, preserved physical sheet layout and masks, external PNG export. See docs/PBR_ANIMATION.md.
- Merged (PR #62, Windows CI passed): new animated PBR companion PNG + exact source metadata publication with recoverable pair journal and no-clobber guards. See docs/PBR_ANIMATION_PUBLICATION.md.
- Merged (PR #63, Windows CI passed): guarded existing animated PBR pair replacement with exact inspected baselines, pair backups and recoverable journal. See docs/PBR_ANIMATION_UPDATE.md.
- Merged (PR #64, Windows CI passed): standalone CPU LabPBR material sphere with interactive light, normal/AO/roughness/F0/metal/emission response and flat comparison. See docs/PBR_MATERIAL_PREVIEW.md.
- Merged (PR #65, Windows CI passed): bounded raw static LabPBR companion preparation and channel inspector shared by model/state/item viewports. See docs/PBR_VIEWPORT_MATERIALS.md.
- Merged (PR #66, Windows CI passed): opt-in static GPU LabPBR direct lighting, raw RGBA8 textures, tangent basis and independent shader fallback. See docs/PBR_GPU_PREVIEW.md.
- Merged (PR #67, Windows CI passed): animated LabPBR material synchronization with albedo frame publication, matching metadata and tagged-channel interpolation guards. See docs/PBR_VIEWPORT_ANIMATION.md.
- Merged (PR #68, Windows CI passed): optional analytic environment reflection presets, roughness response, porosity wetness and subsurface backlight approximation. See docs/PBR_ENVIRONMENT.md.
- Merged (PR #69, Windows CI passed): optional bounded parallax occlusion preview from LabPBR normal A, per-face UV bounds and original alpha coverage. See docs/PBR_PARALLAX.md.
- Merged (PR #70, Windows CI passed): per-channel GPU texture reuse/subimage updates, single-pass packed animation sampling and disabled-effect shader guards. See docs/PBR_GPU_OPTIMIZATION.md.
- Merged (PR #71, Windows and Mesa GL CI passed): shared production GLSL files, desktop/ES shader validation and Mesa EGL framebuffer smoke checks. See docs/PBR_GL_SMOKE.md.
- Merged (PR #72, Windows and Mesa GL CI passed): bounded asynchronous Ogg Vorbis analysis, per-channel waveform and audio metadata, read-only document preview. See docs/SOUND_WAVEFORM.md.
- Merged (PR #73, Windows and Mesa GL CI passed): explicit default-device mono/stereo OGG playback, pause/resume/stop, volume, playhead and tab lifecycle guards. See docs/SOUND_PLAYBACK.md.
- Merged (PR #74, Windows and Mesa GL CI passed): shared PCM clip source, waveform/slider seek, full and A-B loop, loop-aware playhead and paused seek. See docs/SOUND_TRANSPORT.md.
- Merged (PR #75, Windows and Mesa GL CI passed): bounded waveform zoom/pan, frame-aligned drag selection and selection-to-loop controls. See docs/SOUND_WAVEFORM_SELECTION.md.
- Merged (PR #76, Windows and Mesa GL CI passed): separate bounded PCM draft, asynchronous trim/delete/silence/gain/normalize/fade, undo/redo, edited playback and dirty guards. See docs/SOUND_PCM_EDIT.md.
- Merged (PR #77, Windows and Mesa GL PR CI passed): native bounded Vorbis encoding, independent decode verification and guarded normal project save. See docs/SOUND_OGG_SAVE.md.
- Merged (PR #78, Windows and Mesa GL CI passed): sounds.json event and sound-entry editor with resource picker, typed properties, direct OGG navigation and catalog diagnostics. See docs/SOUND_EVENT_EDITOR.md.
- Merged (PR #79, Windows and Mesa GL CI passed): bounded recursive sound event resolution and weighted audition with volume/pitch multipliers, cycle/missing resource guards and tab lifecycle. See docs/SOUND_EVENT_PREVIEW.md.
- Merged (PR #80, Windows and Mesa GL CI passed): explicit project-local lossless PCM checkpoints with source binding, checksum, bounded restore and atomic publication. See docs/SOUND_DRAFT_RECOVERY.md.
- Merged (PR #80): opt-in debounced automatic checkpoint, separate manual/auto recovery and confirmed current-source deletion.
- Merged (PR #81, Windows and Mesa GL CI passed): GUI texture atlas inspector, legacy container/hotbar region presets, screen placement preview and pixel selection bridge. See docs/GUI_ATLAS.md.
- Merged (PR #82, Windows and Mesa GL CI passed): bounded multi-texture HUD scene with modern/legacy resource resolution, heart/hunger/armor/XP state and hotbar selection. See docs/HUD_PREVIEW.md.
- Merged (PR #83, Windows and Mesa GL CI passed): inventory/chest/crafting/furnace/hopper scene preview with bounded background and sample item textures, slot inspection, click navigation. See docs/CONTAINER_PREVIEW.md.
- Merged (PR #84, Windows and Mesa GL CI passed): furnace, blast furnace and smoker progress sprites, manual fuel/cook state, looped animation and legacy/modern resolution. See docs/CONTAINER_PROGRESS.md.
- Merged (PR #85, Windows and Mesa GL CI passed): GUI sprite scaling metadata creation/editing, stretch/tile/nine-slice preview and bounded render validation. See docs/GUI_SCALING.md.
- Merged (PR #86, Windows and Mesa GL CI passed): project-local GUI layout workspace, sprite placement and metadata-aware scaling, bounded asset cache and explicit scene save/load. See docs/GUI_WORKSPACE.md.
- Merged (PR #87, Windows and Mesa GL CI passed): bounded workspace history, drag coalescing, canvas alignment, layer duplication and grid snapping. See docs/GUI_WORKSPACE.md.
- Merged (PR #88, Windows and Mesa GL CI passed): shared bounded static sprite metadata and scaling in HUD/furnace overlays; preserve native stretch pixels and bounded HD density for tile/nine-slice. See docs/GUI_SCALING.md.
- Merged (PR #89, Windows and Mesa GL CI passed): bounded open-document GUI overlays and dependency revision refresh for HUD, containers and workspace. See docs/GUI_LIVE.md.
- Merged (PR #90, Windows and Mesa GL CI passed): revision-keyed decoded resource cache for HUD, containers and workspace; bounded retention, explicit reload bypass, read/reuse counters. See docs/GUI_LIVE.md.
- Merged (PR #91, Windows and Mesa GL CI passed): exact-pixel GUI texture reuse and bounded partial egui updates, texture transfer counters for HUD/container/workspace. See docs/GUI_TEXTURE_POOL.md.
- Merged (PR #92, Windows and Mesa GL CI passed): target vanilla catalog GUI compatibility audit, orphan/PNG/metadata diagnostics, bounded pages and editor navigation. See docs/GUI_COMPAT.md.
- Merged (PR #93, Windows and Mesa GL CI passed): GUI stability pass, conventional container slot coordinates and chest atlas split, busy-worker refresh retry and empty-workspace cache release. See docs/GUI_STABILITY.md.
- Merged (PR #94, Windows and Mesa GL CI passed): offline vanilla version comparison, bounded content fingerprinting, six change states, project override flags, filtering and source navigation. See docs/VERSION_COMPARE.md.
- Merged (PR #95, Windows and Mesa GL CI passed): removed-to-added migration candidates, exact hash/size, directory rules, filename fallback, ambiguity and occupied-target diagnostics. See docs/VERSION_COMPARE.md.
- Merged (PR #96, Windows and Mesa GL CI passed): conservative legacy HUD atlas split into target-validated PNG fragments, preview, no-clobber ZIP export. See docs/ATLAS_MIGRATION.md.
- Merged (PR #97, Windows and Mesa GL CI passed): six furnace-family atlas regions, selective fragment export, vanilla comparison preview, case-insensitive path conflicts and one-source atlas retention. See docs/ATLAS_MIGRATION.md.
- Merged (PR #98, Windows and Mesa GL CI passed): typed model/blockstate/item JSON reference rewrite drafts with unique hash evidence, unresolved reference guards and selective no-clobber ZIP fragments. See docs/JSON_MIGRATION.md.
- Merged (PR #99, Windows and Mesa GL CI passed): conservative static legacy item model/modern definition pair bridge, parent-chain checks and selective ZIP. See docs/ITEM_SCHEMA_MIGRATION.md.
- Merged (PR #100, Windows and Mesa GL CI passed): target-only pack.mcmeta conversion draft, legacy/modern format fields, preserved descriptions/custom attributes, overlay guard and no-clobber export. See docs/PACK_FORMAT_MIGRATION.md.
- Merged (PR #101, Windows and Mesa GL CI passed): integrated saved-pack migration preflight, converter output conflict checks, conservative path statuses and diagnostics. See docs/MIGRATION_PREFLIGHT.md.
- Merged (PR #102, Windows and Mesa GL CI passed): grouped converter proposal selection, explicit recheck and cross-source collision propagation; original files retained. See docs/MIGRATION_PREFLIGHT.md.
- Merged (PR #103, Windows and Mesa GL CI passed): explicit PNG/OGG copy mapping, snapshot-bound decision file save/load, bounded saved-pack content hash. See docs/MIGRATION_PREFLIGHT.md.
- Merged (PR #104, Windows and Mesa GL CI passed): add eligible inferred rename candidates directly to the shared mapping draft, retain explicit conflict recheck and original files. See docs/MIGRATION_PREFLIGHT.md.
- Merged (PR #105, Windows and Mesa GL CI passed): background combined review ZIP export, selected converter output materialization, exact saved bytes fingerprint, no-clobber publication and original retention. See docs/MIGRATION_PREFLIGHT.md.
- Merged (PR #106, Windows and Mesa GL CI passed): bounded final-output typed direct reference audit against final pack paths and target vanilla catalog, last-ZIP diagnostics. See docs/MIGRATION_PREFLIGHT.md.
- Merged (PR #107, Windows and Mesa GL CI passed): bounded offline traversal of referenced target vanilla JSON, final-pack override precedence, iterative model-parent cycle detection and incomplete-scan diagnostics. See docs/MIGRATION_PREFLIGHT.md.
- Merged (PR #108, Windows and Mesa GL CI passed): bounded effective model texture alias resolution, inherited face aliases, missing/cycle/incomplete review diagnostics. See docs/MIGRATION_PREFLIGHT.md.
- Merged (PR #109, Windows and Mesa GL CI passed): bounded layered sound-event audit, file/event references, iterative cycle diagnostics and incomplete offline documents. See docs/MIGRATION_PREFLIGHT.md.
- Merged (PR #110, Windows and Mesa GL CI passed): bounded shader import and legacy vertex/fragment stage dependency audit, offline target traversal, cycle warnings and final ZIP diagnostics. See docs/MIGRATION_PREFLIGHT.md.
- Merged (PR #111, Windows and Mesa GL CI passed): direct staged target-version project generation sharing the ZIP conversion and audits, explicit new folder name, no-clobber reservation, manifest-last publication. See docs/MIGRATION_PREFLIGHT.md.
- Merged (PR #112, Windows and Mesa GL CI passed): actual output-byte diff, path/byte accounting guard, paginated searchable results and explicit bounded JSON review report with audit counters. See docs/MIGRATION_PREFLIGHT.md.
- Merged (PR #113, Windows and Mesa GL CI passed): independent manual game test directory, exact staged pack, launcher instructions and bounded local game log review. Actual Minecraft runs remain planned. See docs/MIGRATION_PREFLIGHT.md.
- Merged (PR #114, Windows and Mesa GL CI passed, 460 tests): staged output readback and SHA-1 integrity snapshot, cancellable post-publication ZIP/pack verification, three-mode tamper regression coverage. See docs/MIGRATION_PREFLIGHT.md.
- Planned: Windows hardware GUI integration, measured performance; layered-pack sound event semantics and integration validation, historical checkpoint management; version-specific game verification and measured scene rebuild performance; explicit migration mapping selection, resource conversion, conflict resolution, safe publication and pack comparison.

## R4 - Distribution
- Merged (PR #115, CI #492 passed, 461 tests and preview packaging): Cargo-derived app version, original procedural window and PE icon, Windows MSVC VERSIONINFO resources without new dependencies, preview ZIP packaging with PE architecture, executable version validation, SHA-256 manifest and archive readback/checksum. Local build and CI packaging integrated. No signed installer/public release yet.
- CI #486 lockfile failure resolved in #115; CI #492 generated a successful 481-package lockfile. Merged (PR #116, CI #502 passed): reconstruct all 32 Cargo.lock diff hunks from that CI and verify Git blob checksum (95d4cc227d64e7a4557046ed2a887e61b7575c31), commit it, restore --locked in CI and local scripts, reject CI lockfile drift. Include resolved target Cargo dependency metadata (declared licenses, missing-license count, repository, source kind), Cargo.lock and SHA-256 manifest references in preview archive, verify extracted inventory and lock. Includes build/dev graph; no complete third-party notices, runtime SBOM, or legal clearance.
- Merged (PR #117, CI #511 passed): collect exact upstream license/notice bytes from target Cargo graph sources, including explicit in-package license files and nested conventional notice filenames. Bound traversal/file/byte counts, skip reparse entries and out-of-package explicit paths, retain per-package warnings and missing-text counts, hash-index every collected file, verify ZIP readback. Fixture tests discovery, nested/explicit files, outside-root rejection and same-size tamper. No legal clearance or project license selection.
- Merged (PR #118, CI #520 passed): versioned local settings.json, bounded read and atomic save, periodic coalesced saves plus clean exit flush, window size/maximize, card/group and download/snapshot preferences, recent project menu with explicit open/remove/clear and existing unsaved-change guard. Invalid or newer schema is preserved read-only for the session. No auto-open or external compiler path persistence. Three regression tests authored.
- Merged (PR #119, CI #530 passed): local diagnostic ring of 128 fixed-label events, Rust panic hook (source basename/line only), native startup error and error-session exit reports, manual snapshots and explicit local report view/delete. Atomic no-clobber publication, 256 KiB/file and 24 reports per process-guarded directory limit; existing reports preserved at capacity. No telemetry, raw error/panic payload, project data or settings collection. Native access violations, forced termination, OOM and multi-instance races not covered. Four regression tests authored.
- Merged (PR #120, CI #540 passed including installer lifecycle): unsigned x64 Inno Setup 6.3+ preview installer from verified portable package, per-user mode, configurable dedicated destination, previous-install reuse, reject user-data overlap, reparse ancestors and unrelated nonempty first-install directories. Start Menu registration, optional desktop shortcut and launch, standard uninstaller without recursive user-data deletion. CI compile and disposable-account install/reinstall/uninstall smoke with payload hashes, registry/shortcut and user-file sentinel checks. Not a signed or public release; only x64, no automated cross-version upgrade/downgrade policy or physical GUI verification.
- Merged (PR #121, CI #549 passed, 472 tests): explicit latest stable GitHub release check, semver comparison, strict expected x64 asset/checksum pairing, HTTPS host/redirect restrictions, cancellable background download with bounded lengths and progress, SHA-256 verification (also GitHub digest if supplied), no-clobber temporary publication in user-selected folder outside active project/app data. Existing locked ring and semver exposed as direct dependencies. Four offline regression tests authored. No startup polling, prerelease channel, automatic execution, replacement, signing or release publication. Live release end-to-end test requires a published release.
- Merged (PR #122, CI #566 passed): opt-in persisted once-per-session automatic release check (default off), polling even with update window closed, header update availability indicator, cancellation on disabling automatic checks, manual retry. Inno installer validates stable numeric versions, checks registered DisplayVersion and existing executable version, rejects downgrade/unknown registered version, retains same-version repair. CI adds simulated newer registration rejection with executable/user-file hash preservation; offline opt-in policy regression test. No automatic install/rollback, signed publisher trust or real cross-version upgrade verification.
- CI #561 failed in installer script parsing: the previous version-validation edit expanded the replacement token for the original file suffix, truncating the regex and duplicating the remaining script. Restore the last working installer builder and insert separate stable numeric-format and component-range checks. Add early PowerShell AST parsing of every scripts/*.ps1 file before Cargo compilation. Rust tests, release build, portable packaging and Mesa GL had passed; installer lifecycle/downgrade validation subsequently passed in CI #566.
- Merged (PR #123, CI #574 passed): refuse locked/linked installed executable before writing files, disable installer automatic application closure, explicit repair guidance. CI builds a second real executable with a higher patch version from identical sources, checks installed PE and registry versions and hashes, locked-file refusal, upgrade, real downgrade rejection, missing-executable repair and user-data preservation through uninstall. Fixture artifacts isolated from dist; Cargo.toml/Cargo.lock restored byte-for-byte. Not historical release compatibility or transactional rollback; races after preflight, interruption and power-loss recovery remain unverified.
- Merged (PR #124, CI #586 passed): shared Windows Authenticode status, certificate thumbprint and timestamp inspection; explicit local SignTool signing of a separate no-clobber EXE copy using an existing CurrentUser certificate and HTTPS RFC3161 timestamp server. Preview packaging records observed signature; final distribution gate verifies exact sidecar names/hashes, standalone/ZIP executable agreement, metadata/notice hashes, and optional expected-signer valid timestamped signature requirement. CI policy fixtures and unsigned strict rejection; report explicitly denies public release approval. No certificate supplied, no real signing, uninstaller verification, signed installer payload validation or automatic publishing.
- Source implemented (CI pending): three offline cross-module project workflows with generated disk cache and assets: create, JSON/GLSL document dirty-state/encode/save/reopen, catalog, model inheritance/reference graph and mesh, PBR companion, shader include analysis, exact override-only ZIP round trip, animation pair save/reopen/CPU preview, malformed import rejection and existing export preservation. No network, native GUI, actual game assets, hardware rendering or real Minecraft validation; existing Cargo test CI runs these.
- Planned: manual license review, native/bundled asset notice completeness and project license decision (no root LICENSE observed), real certificate signing and signed uninstaller/payload validation, historical release upgrade compatibility and transactional failure recovery, native GUI integration smoke, Minecraft integration, accessibility, signed update trust/automation, physical Windows GUI verification.

## Initial regression tests (Windows CI passed through PR #124)
- core: path rejection, resource pack version metadata, overlay and ZIP round trip.
- catalog: resource categorization.
- shader: basic brackets/comments and import path resolution.

## ZIP import recovery
- Close Packsmith before inspecting the project folder.
- If `pack` is missing but `.packsmith-import-backup` exists, rename the backup to `pack` to restore the original.
- If both exist, compare and copy them to a safe location before choosing which to retain; remove or move the backup only after verifying the chosen pack. Backup cleanup may have partially completed after a successful swap.
- Staging needs additional disk space. Concurrent external edits and power-loss durability are not guaranteed; a guided recovery UI remains planned.
- Added regression tests for unrelated overrides, directory/file conflicts, and unresolved backups. Windows CI passed in PR #1.
