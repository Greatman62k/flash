# Build log

| Date | Task | Agent | Model | Result |
|---|---|---|---|---|
| 2026-12-16 | Milestone 1: skeleton and CI | Codex |  | Local fmt, clippy, and tests pass; remote GitHub Actions and Nexus connectivity not verified. |
| 2026-12-17 | T02: Workspace skeleton, CI, Makefile | Codex |  | `make check` passes on Linux; macOS CI not verified locally. |
| 2026-12-17 | T03: Types, errors, tree encoding | Codex |  | `make check` passes locally; 8 new engine tests pass; macOS CI not run for T03. |
| 2026-12-17 | T04: Vault objects, clone-or-copy, HEAD, lock | Codex |  | CI passed on Ubuntu and macOS after fixing macOS full-fsync error mapping; 7 new vault tests pass. |
| 2026-12-17 | T05: Scan, stable capture, stat cache | Codex |  | CI passed on Ubuntu and macOS; 4 workspace tests pass. |
| 2026-12-17 | T06: Checkpoint and first snapshot | Codex |  | CI passed on Ubuntu and macOS; S1 and S2 tests pass. |
| 2026-12-17 | T07: History, restore, preview | Codex |  | CI passed on Ubuntu and macOS; S3, S4, and S5 tests pass. |
| 2026-12-17 | T08: Command classifier | Codex |  | CI passed on Ubuntu and macOS; table tests cover guarded commands, options, and aliases. |
| 2026-12-17 | T09: Git wrapper and blocking | Codex |  | CI passed on Ubuntu and macOS; S6 and S7 tests pass; actual disk-full condition not verified, vault write failure tested instead. |
| 2026-12-17 | T10: Undo | Codex |  | CI passed on Ubuntu and macOS; S8 tests pass for reset, clean, checkout, restore, and branch delete. |
| 2026-12-17 | T11: Watcher and timeline | Codex |  | CI passed on Ubuntu and macOS; S9 and S10 tests pass; notify dropped-event rescans handled via `need_rescan()`. |
| 2026-12-17 | T12: setup, on, off, doctor, auto-enroll | Codex |  | CI passed on Ubuntu and macOS; setup/wrapper/auto-enroll tests pass; real shell login and non-interactive PATH behavior not verified. |
| 2026-12-17 | T13: Background service | Codex |  | CI passed on Ubuntu and macOS; systemd and launchd unit generation tests pass; actual start-at-login and crash restart not verified. |
| 2026-12-17 | T14: Status with protection lag | Codex |  | CI passed on Ubuntu and macOS; S11 tests pass; skipped-file listing not implemented or verified. |
| 2026-12-17 | T15: Retention and free-space floor | Codex |  | CI passed on Ubuntu and macOS; S12 GC safety test passes; actual low-disk condition not verified, free-space check logic is in place. |
| 2026-12-17 | T16: Wreck test | Codex |  | Not run: requires Nexus agents in a disposable container or VM. Added `scripts/wreck.sh` with a disposable-environment guard; recovery score not recorded. |
| 2026-12-17 | T17: Benchmarks | Codex |  | Linux release measurements published in `docs/BENCH.md`; wrapper, change-save, idle CPU, and memory targets met; 50k-file checkpoint measured 935.8 ms vs 500 ms target; macOS performance not measured. |
| 2026-12-17 | T18: README, demo, submission | Codex |  | README, demo guide, and safe demo script added; `scripts/demo.sh` passed locally; fresh-machine install and actual submission not verified. |
