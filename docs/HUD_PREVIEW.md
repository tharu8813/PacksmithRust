# Composite HUD scene

Merged in PR #82; Windows and Mesa GL CI passed. GUI/HUD catalog's collapsed preview explicitly loads saved effective minecraft textures using bounded project reads on a single cancellable worker. Select modern individual sprites if hotbar or heart container sprite is catalogued, otherwise conventional legacy widgets/icons atlas; never mix missing modern parts with legacy. Each PNG capped at 16 MiB compressed and 4M pixels; cropped/retained texture data capped at 16 MiB; legacy atlas decoded once per file. Missing/malformed parts reported and omitted. Nearest GPU textures, 320x180 logical layout, configurable health/food/armor 0–20, XP progress/level, selected hotbar slot and crosshair; half icons and partial XP UV crop. Clicking a drawn part opens the underlying PNG. Refresh clears pending/old scene; no implicit writes. Uses saved files only (not other open unsaved PNGs), not exact per-version rendering, no item icons, game fonts, attack indicator, status effects, nine-slice, sprite metadata or game/world simulation. Conventional coordinates and names require real version/GUI validation. Three CPU tests authored. Physical GUI validation pending.

Container scene preview follows in docs/CONTAINER_PREVIEW.md; it is separate from the HUD.

Modern static sprite scaling is applied before XP cropping (CI pending); legacy atlas unchanged.
