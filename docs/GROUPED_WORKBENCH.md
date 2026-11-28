# Grouped block and item workbench

- Block and Item categories default to exact namespace + relative ID groups. Individual-file mode remains available, with the existing catalog and editors.
- Group detail lists matching texture, animation metadata, model, blockstate or item definition and opens each in its existing editor tab. Search and file-type filters select groups; detail displays all members.
- Groups are built on catalog refresh and kept separate for block/item and namespace. Nested IDs are preserved; no unsafe underscore-prefix merging.
- Scope: exact-name grouping only. Shared/variant textures, arbitrary model parent chains and referenced resources with different IDs are not automatically resolved yet; reference-graph navigation is planned. No new dependencies.
- Three regression tests authored; Windows CI and manual GUI smoke test pending.
