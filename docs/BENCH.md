# Benchmarks

Measured on 2026-12-17 with `scripts/bench.sh`.

- Platform: Linux x86_64, Rust 1.99.1, release build
- Workspace for checkpoint test: 50,000 small files under `/tmp` (tmpfs)
- Changes: 10 files modified after the baseline checkpoint
- Wrapper overhead: median of 20 `git status --short` runs
- Idle measurement: small repository with one enrolled project, daemon settled for 3 s, CPU sampled over 2 s

| Metric | Target | Measured | Result |
|---|---:|---:|---|
| Wrapper overhead on safe commands | < 10 ms | 5.0 ms median (direct 2.4 ms, wrapper 7.4 ms) | Met |
| Checkpoint, 50k files, few changes | < 500 ms | 935.8 ms | Missed |
| Change saved after last write | < 1 s | 999.3 ms | Met |
| Idle CPU | ~ 0% | 0.0% | Met |
| Idle memory | < 100 MB | 3.7 MiB RSS | Met |

The 50k-file checkpoint missed its target in this environment. The benchmark includes the full scan, cache check, tree build, object writes, and snapshot commit.

The ext4 VM timing in [`REAL-TESTS.md`](REAL-TESTS.md) measured 10.179 ms median wrapper overhead, which also misses the < 10 ms target; the table above is the tmpfs benchmark.
