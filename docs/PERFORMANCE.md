# Performance measurement

Run the three deterministic CPU diagnostic benchmarks with the release profile:

```powershell
cargo test --release --locked perf_benchmark_ -- --ignored --nocapture --test-threads=1
```

The tests emit one PACKSMITH_PERF JSON record per workload. Windows CI collects them in PacksmithStudio-Performance with the raw log, commit and run ID. Ordinary cargo test skips these explicit benchmarks; the separate pinned Mojang tests remain unchanged.

| Workload | Reference path | Optimized path |
|---|---|---|
| 50,000 resource entries, 10,000 matches | 16 category scans, case-insensitive search and all match clones | Warm query/count cache, 72 page clones |
| 2048x2048 RGBA, two layers, 16x16 edit | Full composition | Regional composition into existing buffer |
| 4096 faces, 6 vertices/face, 24 floats/vertex | Allocate/serialize vertex bytes | Exact byte comparison and reuse |

Both paths use the same deterministic input. Correctness is checked before measurement and where applicable afterward. Warm up both paths; use seven samples, alternating reference-first and optimized-first, and report median/min/max wall-clock nanoseconds per sample. Each sample repeats the workload a fixed number of times; divide by iterations_per_sample for per-operation time. Black-box results to discourage dead-code removal. These are isolated CPU microbenchmarks, not archived binaries of old releases. The vertex test does not measure a real GL buffer upload; the pixel test does not measure brush input, GPU transfer or history. Catalog measures an unchanged warm search, not initial search or refresh. No threshold on elapsed time or speed ratio: shared CI hardware and load vary. Correctness and presence of all expected records are required.

## Physical acceptance remains open

Record exact commit, release build, GPU/driver, OS/DPI, workload and repeatable baseline. Measure catalog first search and scrolling, 2048/4096 brush edits, model orbit and static PBR, working set and CPU/GPU use, preview switching, and editor idle behavior. Use real projects and actual Minecraft clients. The existing idle repaint test is separate; microbenchmarks do not prove end-to-end latency or memory improvements. No timing values claimed before CI completes.
