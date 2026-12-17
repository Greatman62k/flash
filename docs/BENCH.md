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

## Investigative controlled tests (2026-12-17)

These are direct same-host comparisons, not replacements for the official benchmark above. Each test
used a fresh throwaway repository and `FLASH_HOME`. The first performance pass was measured before
object-verification caching and event-path incremental reconciliation; the final pass includes both.

| Test | First pass | Final pass |
|---|---:|---:|
| 500 identical files, ext4 baseline | 0.239 s | 0.178 s |
| 500 unique files, ext4 baseline | 1.552 s | 1.485 s |
| 500-file guarded clean + undo | 1.456 s | 0.781 s |
| 10,000 unique files, ext4 baseline | not measured at this scope | 29.628 s |
| One-file event save in 10,000-file workspace | not measured at this scope | 384.0 ms |
| 50k duplicate-content checkpoint (`bench.sh`) | 1,921.4 ms | 1,413.5 ms |
| Watcher save after one write (`bench.sh`) | 1,900.9 ms | 1,424.0 ms |

The 10,000-file undo measured 15.560 s after the first pass; it was not rerun in the final pass. A
12-second idle watcher run left HEAD and the snapshot-object count unchanged. All SHA-256 recovery
comparisons matched. These tests did not cover the original VM environment.

## Latest host benchmark run (current build)

Run with `scripts/bench.sh` after the persistent verified-object cache and event-path watcher changes:
wrapper overhead **2.6 ms** median, 50k duplicate-content checkpoint **1,404.9 ms**, change saved after
last write **1,490.9 ms** (missed the 1 s target on this run), idle CPU **0.0%**, idle RSS **4.3 MiB**.
