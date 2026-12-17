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

These are direct comparisons on the same host after the performance pass, not replacements for the
official benchmark above. Each test used a fresh throwaway repository and `FLASH_HOME` on local ext4.

| Test | Before | After |
|---|---:|---:|
| 500 identical files, baseline | 0.239 s | 0.185 s |
| 500 unique files, baseline | 1.552 s | 1.494 s |
| 500-file guarded clean + undo | 1.456 s | 0.834 s |

After the change, a separate 10,000 unique-file test measured 29.747 s for baseline and 15.560 s for
undo, with all SHA-256 hashes matching. A 12-second idle watcher run left HEAD and the snapshot-object
count unchanged. These tests did not cover the original VM environment, and cache-hit blobs are still
fully rehashed.
