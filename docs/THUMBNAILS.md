# Catalog thumbnail pipeline

- Source implemented: PNG decoding and downscaling off the UI thread; bounded 96-request queue, 512-entry FIFO GPU texture/negative cache, 12 uploads per frame, 4096px/64MiB source limits and generation invalidation when refreshing the catalog or switching projects.
- Original aspect ratio retained; nearest filtering for display. Missing or invalid files use the existing type placeholder.
- No new dependencies. Three regression tests cover aspect ratio, decode limits, and stale result rejection.
- CI pending. Real Windows interaction, memory/latency benchmarks and viewport-level grid virtualization remain unverified/planned. This is not an on-disk thumbnail cache.
