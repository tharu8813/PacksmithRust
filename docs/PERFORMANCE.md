# Performance measurement

Run the deterministic CPU diagnostic benchmarks with the release profile (four tests, five workload records):

```powershell
cargo test --release --locked perf_benchmark_ -- --ignored --nocapture --test-threads=1
```

The tests emit one PACKSMITH_PERF JSON record per workload. Windows CI collects them in PacksmithStudio-Performance with the raw log, commit and run ID. Ordinary cargo test skips these explicit benchmarks; the separate pinned Mojang tests remain unchanged.

| Workload | Reference path | Optimized path |
|---|---|---|
| 50,000 resource entries, 10,000 matches | 16 category scans, case-insensitive search and all match clones | Warm query/count cache, 72 page clones |
| 2048x2048 RGBA, two layers, 16x16 edit | Full composition | Regional composition into existing buffer |
| 4096 faces, 6 vertices/face, 24 floats/vertex | Allocate/serialize vertex bytes | Exact bulk byte comparison and reuse |
| Same 4096 faces, unchanged | PR #182 per-float exact comparison | Bulk slice equality |
| Same 4096 faces, alternating modified inputs | PR #182 per-float comparison and serialization | Bulk slice comparison and copy |

Both paths use the same deterministic input. Correctness is checked before measurement and where applicable afterward. Warm up both paths; use seven samples, alternating reference-first and optimized-first, and report median/min/max wall-clock nanoseconds per sample. Each sample repeats the workload a fixed number of times; divide by iterations_per_sample for per-operation time. Black-box results to discourage dead-code removal. These are isolated CPU microbenchmarks, not archived binaries of old releases. The vertex test does not measure a real GL buffer upload; the pixel test does not measure brush input, GPU transfer or history. Catalog measures an unchanged warm search, not initial search or refresh. No threshold on elapsed time or speed ratio: shared CI hardware and load vary. Correctness and presence of all expected records are required.

## First measured baseline (PR #184)

Exact head `46b241a95560f468b626c31b07b83cbf651e8999`, Windows x64 Release, [CI #964](https://github.com/tharu8813/PacksmithRust/actions/runs/46379847457), 7 samples each. The original three diagnostic tests passed, as did all required jobs. [CI #963](https://github.com/tharu8813/PacksmithRust/actions/runs/46379813376) independently passed with the same direction of effect.

| CPU operation (per iteration) | Reference median | Optimized median |
|---|---:|---:|
| Repeated warm catalog query | 9.23873 ms | 0.00872 ms |
| Full/16x16 regional image composition | 31.19755 ms | 0.002975 ms |
| Unchanged vertex serialization/reuse | 0.786 ms | 0.263683 ms |

These are the original #184 measurements, not results of the bulk-comparison follow-up. The three original workloads remain comparable; two additional workloads directly compare the prior per-float cache implementation against the new bulk implementation in the same run, including alternating modified input. Actual GL uploads and complete frame times are not measured. New CI pending.

## Bulk vertex comparison follow-up

PR #185 exact head `c28fdd3e555c816d65531edf5df8111caabed086`, [CI #968](https://github.com/tharu8813/PacksmithRust/actions/runs/46382280453), Windows x64 Release. All 556 offline tests, four explicit diagnostics and five workload records passed. Per-iteration medians:

| CPU operation | Reference | Optimized |
|---|---:|---:|
| Previous cache vs bulk unchanged compare | 0.232087 ms | 0.159547 ms |
| Previous cache vs bulk alternating changed copy | 0.387553 ms | 0.155660 ms |
| Original serialization vs bulk unchanged cache | 0.987350 ms | 0.157800 ms |

These are paired microbenchmarks, not end-to-end GPU performance.

## Physical acceptance remains open

Record exact commit, release build, GPU/driver, OS/DPI, workload and repeatable baseline. Measure catalog first search and scrolling, 2048/4096 brush edits, model orbit and static PBR, working set and CPU/GPU use, preview switching, and editor idle behavior. Use real projects and actual Minecraft clients. The existing idle repaint test is separate; microbenchmarks do not prove end-to-end latency or memory improvements. Follow-up timing values are not claimed before its CI completes.

## Retained edit-history budgets

Ordinary JSON and 3D model document edits share the same history push helper: at most 32 snapshots and 32 MiB of compact serialized JSON per undo or redo direction per document. A counting writer stops at the remaining limit without allocating a serialized output buffer. Retain only a contiguous newest suffix; an oversized incoming snapshot clears the destination history rather than jumping over a missing edit. This deliberately limits undo depth for very large documents. It does not bound total document memory, parsed tree overhead, the temporary before-edit clone, or process RSS. Pixel history retains the existing 32-step/128 MiB logical budget per direction. New deterministic tests exercise 1,000 JSON edits and 80 pixel strokes with undo/redo; not a multi-hour physical soak test. CI pending.
