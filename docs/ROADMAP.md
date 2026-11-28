# Rust rewrite roadmap

Status vocabulary: **source implemented** means code was written, not that it compiled or passed runtime tests. **unverified** means execution is still required. **planned** means not implemented.

## R0 - Native foundation
- Source implemented: egui/eframe desktop shell, native dialogs, Korean font loading from local system, resource catalog, project file layout, worker threads, basic cancellation.
- Unverified: cargo check, cargo test, release build, Windows launch, Korean input and font rendering.
- Acceptance gate: Windows CI passes, lockfile checked in, local app starts, smoke-test new/open/close project.

## R1 - Base resource pipeline
- Source implemented: official Mojang manifest and client JAR, metadata/asset index, SHA-1 and size checks, versioned JAR cache, external asset object cache, optional eight-thread full asset retrieval, lazy retrieval, metadata fallback/manual override.
- Source implemented: pack overlay, safe relative paths, staging ZIP import, ZIP output with JSON/PNG checks, original separation.
- Unverified: actual network tests for old stable, recent stable, snapshot, cancelled/resumed downloads, corrupted cache, compatibility with Python projects. ZIP import is not a transaction across all final writes; interrupted import may leave a partial merge. Directory traversal checks are not a sandbox against malicious concurrent filesystem changes.

## R2 - Editor foundation
- Source implemented: category catalog, search/filter, thumbnail page, related files, tabs, saved/dirty state, undo/redo, recursive typed JSON forms, PNG editor, GLSL syntax/heuristic validation and completion, optional external glslang.
- Unverified: actual GUI interaction, performance with tens of thousands of assets, high-resolution images, compiler error mapping. Basic GLSL diagnostics are heuristics; not a full parser. Import preprocessing is approximate.
- Planned: fast asynchronous thumbnail queue, virtualized grid, persistent recent sessions, robust undo grouping, workspace-level autosave/backup and safe import rollback, rich JSON schemas per game version.

## R3 - Professional rendering and authoring
- Planned: textured 3D model rendering with GPU (evaluate wgpu vs existing Glow renderer), parent/model inheritance, UV editor, element transforms, blockstate variants, item model conditions, entity textures, animation timeline.
- Planned: shader language server or semantic parser, stage linking, version-aware Mojang preprocessor, GPU preview; compiler bundles only after license/release checks.
- Planned: layered texture editor, selections, copy/paste, palette management, effects, PBR texture workflow; sound playback and waveform tools; GUI/HUD visual editor; version migration and pack comparison.

## R4 - Distribution
- Planned: signed Windows installer, app icon, settings persistence, crash reports, integration smoke tests, Minecraft integration, accessibility, dependency notices, update system.

## Tests supplied (not executed)
- core: path rejection, resource pack version metadata, overlay and ZIP round trip.
- catalog: resource categorization.
- shader: basic brackets/comments and import path resolution.
