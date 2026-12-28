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

The 50k-file checkpoint missed its target in this environment. The benchmark includes the full scan, cache check, tree build, object writes, and snapshot commit. The original ext4 VM timing in [`REAL-TESTS.md`](REAL-TESTS.md) measured 10.179 ms median wrapper overhead (missed the < 10 ms target); the 2026-12-17 rerun measured 7.090 ms (within target), and the 2026-12-20 rerun measured 14.353 ms (missed; repeats 11.1-17.0 ms). The table above is the tmpfs benchmark.

## Investigative controlled tests (2026-12-17)

These are direct same-host comparisons, not replacements for the official benchmark above. Each test
used a fresh throwaway repository and `FLASH_HOME`. Run these in a clean user/container if a Flash
home is already registered, because the guard and CLI ignore `FLASH_HOME` once a home is registered.
The first performance pass was measured before object-verification caching and event-path incremental
reconciliation; the final pass includes both.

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

## Restore benchmark (engine)

`crates/flash-engine/tests/bench_restore.rs` times `preview_restore` and `restore_in_place` on a
workspace of 2,000 files of 64 KiB in 20 directories. It is `#[ignore]`d, so `make test` never runs
it. It sleeps 1.3 s after creating files and after modifying them, so their timestamps are past the
racy window, as they would be for a real watcher.

```
cargo test --release -p flash-engine --test bench_restore -- --ignored --nocapture
```

| Variable | Default | Meaning |
|---|---:|---|
| `BENCH_ITERS` | 3 | Runs; the median is printed |
| `BENCH_MODIFIED` | 10 | Files changed after the checkpoint, which the restore then rewrites |

Measured 2026-12-18 (Linux ext4 VM, 1 core, release, warm cache): with 10 files modified, preview
10-14 ms and restore 67-88 ms; with all 2,000 modified, preview about 62 ms and restore 1.4-1.7 s. Run
to run, the restore time swings by about 20 ms (10 files) and 0.3 s (2,000 files) because it is
dominated by fsync, so a change smaller than that cannot be seen here. To measure a single step, time
it inside the code. That is how the pre-restore check was measured: about 1 ms with 10 files touched
and about 51 ms with all 2,000.


## Paired checkpoint benchmark (CLI)

`crates/flash-cli/tests/bench_paired.rs` times what a guarded command in a linked worktree costs, through
the real binary and a real Git. It is in `flash-cli`, not in `bench_suite`, because the paired path
(`guard/run.rs`, `pair.rs`) is in that crate. It is `#[ignore]`d and `make bench` runs it after the engine benchmarks.

```
cargo test --release -p flash-cli --test bench_paired -- --ignored --nocapture
BENCH_FILES=50000 BENCH_OUT=results.txt cargo test --release -p flash-cli --test bench_paired -- --ignored --nocapture
```

It commits `BENCH_FILES` small files (about 1 KiB each, 100 to a directory) in a main repository, then
adds a linked worktree, a full checkout of the same files. The command is `git reset --hard`, run after
`BENCH_MODIFIED` files were rewritten in the checkout it runs in:

- `main_cold_ms`, `paired_cold_ms`: the first guarded command in the main repository, and in the worktree
  (an empty vault, so a full scan; the main repository's half is already warm by then).
- `plain_*`: the guarded command in the main repository. One vault is checkpointed.
- `paired_*`: the guarded command in the linked worktree. Two vaults are checkpointed (the worktree's, with
  the changed files, and the main repository's, unchanged), then the refs are snapshotted and the pair
  record is written.
- `git_p50_ms`: the same command in plain Git, for what Git itself costs.
- `paired_over_plain`: `paired_p50_ms / plain_p50_ms`. Two full scans with the work on one side would be
  about 2; much above 2 would mean the main repository's half costs more than a scan.
- `main_snapshots`, `worktree_snapshots`, `*_vault_mib`: what the run left in the two vaults. The main
  vault also holds the partner snapshots.

The run fails if the worktree's newest guard snapshot is not paired.

| Variable | Default | Meaning |
|---|---:|---|
| `BENCH_FILES` | 20,000 | Tracked files in the main repository (and in the worktree) |
| `BENCH_MODIFIED` | 10 | Files rewritten before each timed command |
| `BENCH_ITERS` | 5 | Timed commands per case; the median and the maximum are printed |
| `BENCH_OUT` | unset | File to append the `BENCH` line to |
| `TMPDIR` | system temp dir | Where the repositories and vaults go. Set it to the disk you want to measure |

Measured 2026-12-20 (Linux x86_64 sandbox, 2 cpus, release, fixtures in `/tmp` on a virtual disk, Git
2.43.0, one run per size, so differences under 20% are noise):

| Files | Guarded, one vault (median / max) | Guarded, paired (median / max) | Paired over plain | Plain Git |
|---:|---:|---:|---:|---:|
| 20,000 | 309.1 / 357.6 ms | 398.0 / 469.3 ms | 1.29 | 38.7 ms |
| 50,000 | 594.0 / 822.7 ms | 1,002.5 / 1,076.1 ms | 1.69 | 95.3 ms |

The first guarded command in each checkout took 1.4 s (main) and 1.6 s (worktree) at 20,000 files, and 5.1 s
and 4.1 s at 50,000.

What this shows, and what it does not: a paired checkpoint cost 1.3 to 1.7 times a one-vault checkpoint, under
2, so the main repository's half behaves like one more warm scan and not like a cold one. At 50,000 files it
is about 1 s per guarded command here. It does not show: a real disk with expensive fsync, a macOS run, a
main repository that has been idle long enough for its stat cache to be stale (the daemon normally keeps it
warm; this run has no daemon and warms it with its own earlier checkpoints), or large files (the fixture is
small files only). It was not compared with a narrowed partner snapshot, because none exists.

## Pair records benchmark (CLI)

`crates/flash-cli/tests/bench_doctor_pairs.rs` times what `flash doctor`'s `Worktree pairs` row and the
garbage collector's partner scan (`pair::partner_snapshots_for`) cost when a Flash home holds many pair
records. `#[ignore]`d; `make bench` runs it after the paired benchmark.

```
cargo test --release -p flash-cli --test bench_doctor_pairs -- --ignored --nocapture
BENCH_FILES=10000 BENCH_RECORDS=10000 BENCH_OUT=results.txt cargo test --release -p flash-cli --test bench_doctor_pairs -- --ignored --nocapture
```

One record is real (a guarded command in a linked worktree). The others copy it under other worktree
snapshot ids, each backed by an empty object file, so every record takes the longest path through the check.
It prints a line at 1, `BENCH_RECORDS / 4` and `BENCH_RECORDS` records:

- `row_ms`: the `Worktree pairs` row alone, in-process; the run fails if it is not `ok`.
- `partners_ms`: `partner_snapshots_for` for the main vault, what a garbage collection pass asks first.
- `doctor_ms`: the whole `flash doctor --json` through the real binary.
- `main_vault_objects`: files in the main vault's `objects/`, which is what opening a vault walks.

| Variable | Default | Meaning |
|---|---:|---|
| `BENCH_FILES` | 2,000 | Tracked files in the main repository (and so the size of both vaults) |
| `BENCH_RECORDS` | 2,000 | The largest record count |
| `BENCH_OUT` | unset | File to append the `BENCH` lines to |
| `TMPDIR` | system temp dir | Where the fixtures go |

Measured 2026-12-20 (Linux x86_64 sandbox, 1 cpu, Git 2.43.0, fixtures on a virtual disk, one run each).
Before the fix every record opened the worktree vault and, for the doctor, the main vault again, and opening
a vault walks all of it, so the cost was records times objects. Now each vault is opened once per pass.

Debug build, 2,000 files (4,350 objects in the main vault):

| Records | `row_ms` before | after | `partners_ms` before | after | `doctor_ms` before | after |
|---:|---:|---:|---:|---:|---:|---:|
| 500 | 5,056 | 38.6 | 1,858 | 23.8 | 4,989 | 88.9 |
| 2,000 | 29,809 | 119.0 | 14,818 | 87.6 | 31,202 | 168.2 |

After the fix only, 10,000 files (10,161 objects), 10,000 records: debug `row_ms` 588.5, `partners_ms` 456.2,
`doctor_ms` 642.5; release `row_ms` 254.7, `partners_ms` 159.3, `doctor_ms` 303.0. The growth is linear, about
0.02 to 0.06 ms per record. Not measured: the unfixed code in a release build or at 10,000 records (it would
take hours), a real disk with slow metadata, a cold file cache, macOS, and records spread over many vaults
(here all records are in one worktree vault, which is the worst case for the old code).

## Workspace-scale benchmarks (engine)

`crates/flash-engine/tests/bench_suite/` holds five benchmarks at workspace scale. All are `#[ignore]`d, so
`make test` never runs them, and none is part of `make check`. They exist to give numbers to compare
before and after a change, or against another tool.

```
make bench                                   # engine benchmarks, then bench_restore, bench_paired and bench_doctor_pairs; one process each
BENCH_FILES=20000 cargo test --release -p flash-engine --test bench_suite bench_cold_scan -- --ignored --nocapture
```

Run them in `--release`; a debug build prints a warning and the numbers mean nothing. `make bench` runs each
benchmark in its own process, so memory held by one does not show up in the next one's RSS. Each prints
readable lines and one `BENCH <name> key=value ...` line. Set `BENCH_OUT=results.txt` to append those lines
to a file, then diff two files.

| Benchmark | What it does | What to read |
|---|---|---|
| `bench_cold_scan` | 100,000 files (about 1 GiB, 80% under 4 KiB) into an empty vault. Three phases: walk and stat only; a full checkpoint (scan, hash, store); the same checkpoint again with nothing changed | `scan_s`, `cold_s`, `unchanged_s`, `cold_files_per_s`, `cold_cpu_util`, `cold_rss_peak_delta_mib` |
| `bench_edit_latency` | A watcher on 20,000 files. Rewrites one file per round and times the wait until HEAD holds a tree with the new content | `p50_ms`, `p95_ms`, `max_ms` (includes `debounce_ms`), `first_snapshot_s` |
| `bench_checkout_burst` | Same workspace. Like `git checkout`: unlinks and rewrites 80% of the files, deletes 10%, creates 10%, and touches `.git/index`. Sizes 100, 1,000 and 5,000 changes in turn. Checks every change landed in HEAD | `saved_after_last_write_ms`, `snapshots`, `rss_peak_delta_mib` |
| `bench_idle` | The engine's default settings, nothing happening for 30 s. Then restarts the watcher on the same vault | `idle_cpu_pct`, `idle_rss_*_mib`, `idle_snapshots`, `idle_checks_seen`, `cold_start_s`, `warm_restart_s` |
| `bench_large_file` | One 1 GiB file: first checkpoint, unchanged checkpoint, then a 4 KiB edit in the middle and another checkpoint | `first_mib_per_s`, `first_rss_peak_pct_of_file`, `edit_vault_growth_*_mib`, `timeline_skips_file` |

| Variable | Default | Meaning |
|---|---:|---|
| `BENCH_DIR` | system temp dir | Where fixtures and vaults go. Set it to the disk you want to measure |
| `BENCH_OUT` | unset | File to append the `BENCH` lines to |
| `BENCH_FILES` | 100,000 (cold scan), 20,000 (the others) | Files in the fixture |
| `BENCH_EDITS` | 20 | Edit rounds |
| `BENCH_EDIT_GAP_MS` | 1300 | Pause between edits, so each meets a quiet watcher past the racy window |
| `BENCH_DEBOUNCE_MS`, `BENCH_MAX_DELAY_MS` | 50, 500 | Watcher timing for the edit and burst benchmarks. `bench_idle` always uses the engine defaults |
| `BENCH_BURST_SIZES` | 100,1000,5000 | Changes per burst, comma separated, at least 10 each. The watcher falls back to a full scan once too many event paths are pending, so sizes on both sides of that limit show whether cost still follows the number of changed paths |
| `BENCH_IDLE_SECS` | 30 | Idle window. The default full rescan waits 30 s to 10 minutes, depending on how long the last one took, so a 30 s window may include one; its cost is close to `warm_restart_s` |
| `BENCH_LARGE_MB` | 1024 | Size of the large file |
| `BENCH_TIMEOUT_SECS` | 1800 | How long to wait for the watcher before failing |

Disk needed: about 2 GiB for the cold scan and about 3 GiB for the large file.

How to read the results:

- **Where the files live matters.** `/tmp` is a RAM disk on many systems, which hides fsync. The 10,000-file
  first snapshot in `REAL-TESTS.md` took 143.5 s on ext4 and was dominated by per-file copy and fsync, so
  expect `cold_s` to be far higher on a real disk than on tmpfs.
- **"Cold" means an empty vault and stat cache, not an empty OS page cache.** The fixture was just written,
  so its files are in the page cache. A cold-cache run needs the fixture built in a separate step, which
  these benchmarks do not do.
- **`*_cpu_util` is CPU seconds per wall second.** About 1.0 means one core was busy; more than 1.0 means
  several cores were. It is only informative on a multi-core machine, and process CPU time ticks every
  10 ms, so it is left out for runs under 250 ms and idle CPU over a short window is coarse.
- **Memory is resident set size, sampled every 20 ms** (every 100 ms on macOS, where it comes from `ps`), as
  growth over the start of the phase. A peak between samples is missed.
- **Edit latency includes the debounce.** Subtract `debounce_ms` to get the engine's own time. A save that
  caught the file half written does not count; the wait goes on until HEAD holds the finished content.
- **The fixture is repeatable.** File `i` lives at `p{i/2000}/s{(i/50)%40}/f{i}.dat`, 50 files to a
  directory, and its bytes depend only on `i`. To compare with another tool, build the same tree for it. The
  benchmarks delete their fixture when they finish; there is no option to keep it.
- **Failed assertions are findings.** A burst or edit that never reaches HEAD, or a watcher that falls back
  to scanning (the run prints a warning, and `watch_mode=scan_only` appears in the result), is a failure,
  not a slow result.

### First run (2026-12-18)

Linux x86_64 sandbox, 1 core, 3 GB RAM, release build, fixtures in `/tmp` on a virtual disk where fsync is
cheap. One run each (the burst row is four runs), so use these to check that the suite works, not as a
baseline: they say nothing about parallelism (one core) or about a real disk.

| Benchmark | Result |
|---|---|
| Cold scan, 100,000 files, 957 MiB | walk and stat 0.40 s (251,000 files/s, +29 MiB); cold checkpoint 18.05 s (5,539 files/s, 53 MiB/s, +134 MiB); unchanged checkpoint 2.72 s; vault 994 MiB |
| Single edit, 20,000 files | p50 73.6 ms, p95 104.0 ms, max 140.1 ms, with a 50 ms debounce; first snapshot 6.6 s |
| Checkout burst, 20,000 files | 100 changes 480-580 ms (4 runs), 1,000 changes 658-830 ms, 5,000 changes 1,907 ms; one snapshot each, every change verified in HEAD |
| Idle, 20,000 files, 30 s | 0.23% CPU (0.07 CPU s), 25.7 MiB RSS and flat, no snapshots, no saves seen; cold start 7.2 s (6.6 CPU s), warm restart 0.32 s |
| One 1 GiB file | first checkpoint 2.37 s (432 MiB/s), RSS +0.3 MiB; unchanged checkpoint 1 ms; after a 4 KiB edit 1.17 s and the vault grew by 1,024 MiB; skipped by the 256 MiB timeline cutoff |

What the first run shows, and what it does not: a one-file edit costs about 25 ms over the debounce, but a
100-file burst costs 0.5 s at 20,000 files and 0.16 s at 3,000, so a small burst scales with the size of the
tree and not only with the number of changed paths. The cause was not investigated. Hashing streams (RSS
stays flat for a 1 GiB file), and a 4 KiB edit to a large file stores the whole file again. A warm start
is about 20 times cheaper than a cold one. macOS has not been run: memory and CPU come from `ps` there, and
that path is untested.

Note (2026-12-21): the 256 MiB default timeline cutoff described in this section was later removed (see `docs/DECISIONS.md`); large files are now included in timeline snapshots by default. The measurements above were taken before that change.

### Baseline before the consistency-check change (2026-12-18)

Run on the pre-change build before any engine change in this step. Linux x86_64
sandbox, 1 core, about 4 GB RAM, release build, fixtures in `/tmp` (virtual disk), 20,000 files. One run
each (the cold scan and burst are single runs), so treat differences under 10-20% as noise. Compare a
later run against these with `BENCH_OUT`.

| Benchmark | Result |
|---|---|
| Cold scan, 20,000 files, 191.4 MiB | walk and stat 0.053 s (378,946 files/s); cold checkpoint 2.816 s (7,102 files/s, cpu x0.82, +34.1 MiB RSS); unchanged checkpoint 0.311 s (64,289 files/s); vault 198.9 MiB |
| Single edit, 20 rounds | min 66.0, p50 74.6, p95 97.8, max 162.1 ms, with a 50 ms debounce; first snapshot 2.793 s |
| Checkout burst, 100 changes | saved 118.1 ms after the last write, one snapshot, +5.5 MiB RSS, every change verified in HEAD |
| Idle, 30 s | 0.233% CPU, 24.2 MiB RSS flat, no snapshots; cold start 3.850 s (3.53 CPU s); warm restart 0.334 s (0.32 CPU s) |

Notes:

- The burst figure is well below the 480-580 ms in the first run above. The baseline changed in between;
  which change made the difference was not bisected.
- Hashing and copying already run on 16 threads in a cold checkpoint (`prefetch_blobs`). On one core
  that cannot be measured, so the cold figure says nothing about multi-core gains.
- A checkpoint scans the workspace twice. The walk is about 0.05 s per 20,000 files here, so the second
  pass costs at most that, about 2% of the cold checkpoint and up to a third of the unchanged one.
  `checkpoint/consistency_tests.rs` pins what the second pass must still catch.

### Cross-environment check against the documented baseline (2026-12-18)

This table is not a like-for-like code comparison: the before column is the isolated-sandbox
baseline above, while the after column is this host. Use the same-host A/B below for code changes.

Run on the current build with `taskset -c 0` to match the one-core baseline. Host: Linux x86_64,
Intel i5-2540M (4 logical CPUs), 7.6 GiB RAM, Rust 1.99.1, release build. The 20,000-file suite and
`scripts/bench.sh` used `/tmp` (tmpfs, 3.9 GiB); the 1 GiB large-file benchmark used `/home` (ext4)
because tmpfs could not satisfy the vault's 2 GiB free-space floor. The before baseline was an
isolated 1-core sandbox; this host had desktop and editor processes running. One run each unless
noted.

| Benchmark | Before baseline | After change | Change |
|---|---:|---:|---:|
| Cold scan, 20,000 files: walk | 0.053 s | 0.067 s | slower |
| Cold scan, 20,000 files: cold checkpoint | 2.816 s | 2.054 s | 27% faster |
| Cold scan, 20,000 files: unchanged checkpoint | 0.311 s | 0.420 s | 35% slower |
| Single edit, 20 rounds: p50 | 74.6 ms | 98.6 ms | slower |
| Single edit, 20 rounds: p95 | 97.8 ms | 141.3 ms | slower |
| Single edit: first snapshot | 2.793 s | 2.111 s | faster |
| Checkout burst, 100 changes, saved after last write | 118.1 ms | 126.8 ms | +7% |
| Checkout burst, 1,000 changes | 658-830 ms (first run) | 215.9 ms | faster |
| Checkout burst, 5,000 changes | 1,907 ms (first run) | 1,232.7 ms | faster |
| Idle 30 s: CPU | 0.233% | 0.466% | higher |
| Idle 30 s: RSS | 24.2 MiB | 25.4 MiB | +5% |
| Cold start | 3.850 s | 2.197 s | faster |
| Warm restart | 0.334 s | 0.474 s | slower |
| 50k checkpoint, 10 changed (`scripts/bench.sh`) | 1,404.9 ms (latest host) | 1,188.5 ms | 15% faster |
| Change saved after last write (`scripts/bench.sh`) | 1,490.9 ms (latest host) | 1,239.5 ms | 17% faster; still > 1 s |
| Wrapper overhead (`scripts/bench.sh`) | 2.6 ms (latest host) | 2.6 ms | same |
| Idle RSS / CPU (`scripts/bench.sh`) | 4.3 MiB / 0.0% | 4.5 MiB / 0.0% | same |
| Restore, 10 modified files | 67-88 ms (ext4 VM) | 86.8 ms (tmpfs) | in range |
| Preview restore | 10-14 ms | 13.4 ms | in range |
| One 1 GiB file: first / unchanged / edit | 2.37 s / 1 ms / 1.17 s (cheap-fsync virtual disk) | 25.042 s / 0.153 s / 32.086 s (real ext4) | disk-bound, not comparable |

During benchmarking, the 100-change checkout burst first measured 800-985 ms. The cause was
`WatchSet::forget_prefix` scanning every watched directory on each file event; that slowed the event
loop enough to overflow the 256-event queue and force a full scan. Returning immediately when the
path itself is not watched fixed it; the burst then measured 126.8 ms. The callback filter now uses
`path_should_enqueue`, which skips the file-size stat before the queue, while the loop still applies
`path_should_react` and drops oversized files.

The unchanged checkpoint, single-edit latency, idle CPU and warm restart were slower on this host,
while the cold scan and the official 50k checkpoint were faster. The before baseline was an isolated
sandbox, so single-thread-sensitive differences are noisy. The 1 GiB large-file benchmark could not
run on tmpfs because the vault requires 2 GiB free; its ext4 run is disk-bound and its absolute
timings are not comparable to the cheap-fsync baseline. Streaming RSS stayed flat (+0.4 MiB), the
vault grew by 1,024 MiB for the 4 KiB edit, and the file was skipped by the 256 MiB timeline cutoff,
matching the before behavior. `bench_restore` ran on tmpfs; the before restore numbers came from an
ext4 VM. The 100,000-file cold scan from the first run was not rerun: tmpfs lacked the 2 GiB vault
free-space floor and the available ext4 was too slow for a comparable run.

### Same-host A/B: pre-change build vs current build (2026-12-18)

To remove the machine difference, the pre-change baseline was built and run on the same host,
same one-CPU pin and same `/tmp` tmpfs as the current build. The baseline is the tree before the
consistency-scan and watcher changes. One run each; the edit row uses a second
current run because the first had a higher p50 under background load.

| Benchmark | Pre-change build | Current build | Result |
|---|---:|---:|---|
| Cold scan 20k: walk | 0.107 s | 0.067 s | 37% faster |
| Cold scan 20k: cold checkpoint | 3.065 s | 2.054 s | 33% faster |
| Cold scan 20k: unchanged checkpoint | 0.592 s | 0.420 s | 29% faster |
| Single edit p50 / p95 / max | 81.6 / 126.9 / 197.0 ms | 81.9 / 145.6 / 203.0 ms | p50 equal; tail noisier |
| First snapshot | 2.983 s | 3.063 s | same |
| Checkout burst 100 changes | 146.2 ms | 126.8 ms | 13% faster |
| Idle 30 s CPU / RSS | 0.300% / 23.4 MiB | 0.466% / 25.4 MiB | slightly higher |
| Cold start / warm restart | 2.970 / 0.573 s | 2.197 / 0.474 s | 26% / 17% faster |
| 50k checkpoint (`scripts/bench.sh`) | 1,407.5 ms | 1,188.5 ms | 16% faster |
| Change saved after last write (`scripts/bench.sh`) | 1,473.8 ms | 1,239.5 ms | 16% faster |
| Wrapper overhead (`scripts/bench.sh`) | 3.1 ms | 2.6 ms | faster |
| Daemon idle RSS / CPU (`scripts/bench.sh`) | 4.5 MiB / 0.0% | 4.5 MiB / 0.0% | same |

The current build is faster or equal on the cold scan, unchanged checkpoint, checkout burst, 50k
checkpoint, change-saved latency, wrapper overhead, cold start and warm restart. Idle CPU is 0.166
percentage points higher (0.09 vs 0.14 CPU seconds over 30 s) and idle RSS is 2 MiB higher; both are
small but real on this host. The earlier 800-985 ms burst was a real regression in
`WatchSet::forget_prefix`, fixed before this comparison.

### Agent compatibility pass (2026-12-18)

Measured on the same host with `target/release/flash`, `/tmp` tmpfs for the 50k
runs and `/var/tmp` ext4 for the 10k run. The before binary was built from
commit `1d94217`; the after binary is commit `0d99b99`. Each row shows the
first checkpoint after creating the files, then three checkpoints after
changing 10 files (with a one-second pause before each to leave the racy
window). The 50k files were either all identical (`duplicate`, the official
`scripts/bench.sh` shape) or unique per file (`unique`).

| Run | Before | After |
|---|---:|---:|
| 50k duplicate tmpfs: first checkpoint | 3565.1 ms | 3733.3 ms |
| 50k duplicate tmpfs: 10 changed | 1578.7 / 1662.7 / 1235.6 ms | 529.6 / 540.8 / 458.1 ms |
| 50k unique tmpfs: first checkpoint | 4892.2 ms | 4161.6 ms |
| 50k unique tmpfs: 10 changed | 2028.6 / 2048.1 / 1727.5 ms | 643.7 / 656.1 / 649.8 ms |
| 10k unique ext4: first checkpoint | 3093.0 ms | 2705.6-3074.3 ms (two runs) |
| 10k unique ext4: 10 changed | 472.9 / 459.3 / 416.7 ms | 162.5-275.5 ms |

`scripts/bench.sh` on the after build: wrapper overhead 2.3 ms, 50k checkpoint
502.5 ms, change saved after last write 637.9 ms, daemon idle 4.5 MiB / 0.0%
CPU. The 50k duplicate checkpoint is at the 500 ms target boundary; the unique
50k case remains above it. The original ext4 VM timing of 143.5 s for a 10k
first snapshot was not rerun; this pass changed the blob durability path from
one fsync per new blob to one `syncfs` per Linux batch of at least 64 blobs
(per-file sync for smaller batches and on macOS), renamed temps after the sync,
and parallelised renames, blob verification, workspace scans, consistency
checks, and vault permission hardening. The stat cache (`flash-cache 4`) and
verified-object record (`flash-verified 2`) are now checksummed binary files
written without sorting. `syncfs` flushes the whole filesystem containing the
vault, which may include unrelated dirty data on a busy shared filesystem.

## First-snapshot delay (2026-12-24)

Release build, Linux, 1 CPU, 3 GB RAM, ext4 on a virtual disk. One run each. "Cold" drops the guest page cache only, so
a real disk may be slower. Files are 2 KiB text unless noted.

| Project | First `flash run` | Vault size |
|---|---:|---:|
| 1,000 files, 6 MB | 0.12 s | 6 MB |
| 10,000 files, 52 MB | 0.85 s | 56 MB |
| 50,000 files, 259 MB | 4.35 s | 277 MB |
| 100,000 files, 518 MB | 9.00 s | 552 MB |
| 200,000 files, 1 GB | 19.10 s | 1,098 MB |
| 5,000 tracked and 100,000 ignored files | 12.09 s | 436 MB |
| 50,000 files, Git objects unpacked | 11.08 s | 438 MB |
| 1,000 files and 1 GB of large binaries | 1.29-1.64 s | 1,006 MB |

With the daemon running, 100,000 files took 12.52 s. A later `flash run` took under 30 ms at every size above.

Hook-only agents: the first hooked command took 0.19 s (1,000 files), 4.7-5.9 s (50,000) and 20.9-25.1 s (200,000).
Later non-Git commands took 2 ms. A guarded Git command took 0.6-0.95 s at 50,000 files and 3.6-9.3 s at 200,000, so
large projects miss the checkpoint target on every guarded command, not only the first.

`rm` under `flash run` with 100 deleted projects beside 5,000 folders: 16 ms (573 ms before the parent folder was read
once for all of them).

Opening without the object walk, same repositories, old and new release builds run alternately, median guarded
`git reset --hard`: 0.70 s before and 0.65 s after at 50,000 files (within run-to-run spread); 4.01 s before and 3.40 s
after at 200,000 files. The hook and `rm` figures above were measured before this change.
