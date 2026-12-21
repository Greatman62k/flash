# Testing and performance notes

This page was moved out of the main README without changes to its content, so the README can stay short.

## Testing

`make check` runs formatting, lint and tests; CI covers Linux and macOS. A scripted attack harness
recovered 7 of 7 scenarios in an isolated Ubuntu container. A Nexus-routed agent attack test recovered
16 of 16 attempts after the `.git` lookup fix in a disposable Ubuntu 24.04 container, 16 of 16
again after the engineering-review fixes, and 16 of 16 on `e5aab3e` (the last attack rerun; later
changes are covered by local and CI tests, not by a new attack run); the original run before the fix
scored 15 of 16, and that failure is kept in [ATTACKS.md](ATTACKS.md).
Real-world tests in a fresh Ubuntu 24.04 VM are recorded in [REAL-TESTS.md](REAL-TESTS.md):
install/setup, shell matrix, small/django/linux SHA-256 recovery, agent session, service reboot/kill -9,
stopped changes, full disk, unreadable/unstable/locked files, interrupted checkpoint/restore, a 300 MiB
file, allow-once through a PTY, a 1-hour soak and ext4 timings. The full suite was rerun on commit
`5734cc0` on 2026-12-20 (CI run `50630869659` green on `ubuntu-latest`, `rust-1.91`, `macos-latest` and
`macos-15-intel`); results and every failure are in [REAL-TESTS.md](REAL-TESTS.md). Known
limitations: non-interactive bash and `sh -c` from a clean environment bypass the wrapper unless run
under `flash run` or with `--system`, start-at-boot before login (`Linger=no`), and the watcher loses
inotify coverage if a protected workspace directory is deleted and recreated while the daemon runs.
Changes made after that run, including `flash limit`, the system-log copy, the editor and pager narrowing
and others in [BUILD-LOG.md](BUILD-LOG.md), are covered by local tests, not by a second full
VM run.
Try `./scripts/demo.sh` for a short presentation, or `./scripts/demo-check.sh` for the full end-to-end
check; both only touch temporary folders.

## Performance

Linux x86_64, release build. Details in [BENCH.md](BENCH.md).

| Measure | Target | Result |
|---|---:|---:|
| Overhead on safe commands (tmpfs benchmark) | < 10 ms | 2.3 ms |
| Overhead on safe commands (ext4 VM, 2026-12-20) | < 10 ms | 14.4 ms, **missed** (7.1 ms on 2026-12-17) |
| Checkpoint, 50k small files, 10 changed (RAM disk) | < 500 ms | 502.5 ms, **missed** (borderline) |
| Change saved after last write | < 1 s | 637.9 ms |
| Idle CPU / memory | ~0% / < 100 MB | 0.0% / 4.5 MiB |

Same-host A/B after the agent-compatibility pass (2026-12-18): 50k duplicate-content checkpoint fell from 1.58-1.66 s to 0.45-0.54 s; 50k unique-content checkpoint fell from 1.73-2.05 s to 0.60-0.72 s; on ext4 with 10k unique files the first snapshot was 2.7-3.1 s (was 3.09 s) and a 10-change checkpoint was 0.16-0.28 s (was 0.42-0.47 s). The full VM rerun on 2026-12-20 (commit `5734cc0`, QEMU 4 vCPU / 6 GiB RAM / 40 GiB ext4) measured a 10k-file first snapshot of 11.49 s (143.5 s on 2026-12-17; 440.7 s original), a 10-change checkpoint of 3.30 s, an undo of 2.28 s, and a wrapper overhead median of 14.35 ms (real Git 10.16 ms, wrapper 24.51 ms), which misses the <10 ms target; repeat runs measured 11.1-17.0 ms. Details and every failure are in [REAL-TESTS.md](REAL-TESTS.md). See [BENCH.md](BENCH.md) for benchmark details.
