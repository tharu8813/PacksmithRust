# File-based model resolution

Merged in PR #5; Windows CI passed. Resolve a current model snapshot with local saved parent files (pack overlay first). Parent chain limit 64; parent JSON 2 MiB each; alias depth 64; up to 4096 texture variables and inspected faces. No download or writes. Cancel between parents and entries.

Inheritance: nearest child overrides texture keys, replaces elements when explicitly present (including empty arrays), replaces complete display contexts, and overrides ambientocclusion/gui_light. Missing or cyclic parents yield a partial result. Texture aliases are evaluated after merging the chain and per face. Builtin generated/entity/missing are recognized markers, not rendered geometry. Texture IDs are validated; catalog presence is checked by the editor, not file decode. Scope is conventional Java file-based model JSON, not a full version-specific Minecraft baking engine. No UV transforms, generated item geometry, render preview, special model renderer or blockstate rotations yet. Six regression tests passed in Windows CI; manual GUI and in-game compatibility unverified.

Format reference: https://minecraft.wiki/w/Model
