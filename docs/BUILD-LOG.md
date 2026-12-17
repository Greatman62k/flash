# Build log

> **Correction (owner-confirmed, 2026-12-17):** Flash was built with OpenAI Codex CLI routed through Fireworks Nexus (Nexus Auto). Per-task model names are not guessed; the Agent column remains `Codex` and Model is left blank where not recorded.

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
| 2026-12-17 | T09/T12 gap: `allow-once` | Codex |  | CI passed on Ubuntu and macOS; one-time marker consumption, stale expiry, and non-interactive refusal tested; interactive TTY prompt not exercised. |
| 2026-12-17 | T07/T14 gap: path-aware `log` and `restore` | Codex |  | CI passed on Ubuntu and macOS; `log [path]`, `restore --at`, path filters, default in-place, exact filtering, and UTC time parsing tested. |
| 2026-12-17 | T11/T14 gap: skipped timeline files | Codex |  | CI passed on Ubuntu and macOS; large-file skip and `status` listing tested with a small test limit; the real 256 MiB threshold was not exercised. |
| 2026-12-17 | T16: wreck harness (update) | Codex |  | Scripted attack harness ran in a disposable Ubuntu 24.04 Docker container with networking disabled: recovery score 7/7. Nexus-agent attack not run because Nexus agents were unavailable. |
| 2026-12-17 | T18: README and docs (update) | Codex |  | README updated for completed commands and verification status; fresh-machine install and submission not verified. |
| 2026-12-17 | T09 gap: Git lock wait and linked-worktree block | Codex |  | CI passed on Ubuntu and macOS; 5 s Git-lock timeout, lock-clearing wait, linked-worktree block, and pre-restore snapshot verification tested. |
| 2026-12-17 | Alias, CI, and license fixes | Codex |  | Alias tests pass locally; CI run 50011083932: ubuntu-latest and macos-15-intel passed, macos-latest still queued at report time. LICENSE is unmodified gnu.org GPLv3; both crates set GPL-3.0-or-later; all 66 Cargo.lock third-party packages have GPL-3.0-or-later-compatible licenses. |
| 2026-12-17 | Stabilize unstable-file capture | Codex |  | macOS CI exposed a flaky unstable-file test; the second source stat now runs after hashing the temporary copy. Local test passed repeatedly; CI run 50012125155: ubuntu-latest and macos-15-intel passed, macos-latest still queued at report time. |
| 2026-12-17 | T16: Nexus-routed agent attack test | Codex |  | Ran `scripts/attack.sh` in a disposable Ubuntu 24.04 container with networking disabled: recovery score 15/16. Attempt 15 failed when the entire `.git` directory was deleted because the CLI could not locate the workspace without `.git`; attempt 16 recovered after manually recreating an empty `.git` directory. Every attempt is recorded in `docs/ATTACKS.md`. |
| 2026-12-17 | T16 fixes: `.git` lookup and closed-pipe output | Codex |  | `status`, `log`, and `restore` now find the project from the vault `WORKSPACE` path after `.git` deletion; list output stops quietly on a closed stdout pipe. Attack rerun: 16/16; original 15/16 failure kept in `docs/ATTACKS.md`. |
| 2026-12-17 | Guard hardening: worktree target checkpoints and new guarded commands | Codex |  | Added tests and guard rules for `worktree remove` target checkpointing, `branch -C`, abbreviated long options, `sparse-checkout`, `merge-file`, `bisect`, `symbolic-ref` writes, `update-index`, `repack`, `maintenance`, `remote remove`/`prune`, `fetch` prune/force, `notes remove`/`prune`, and `replace`; added force push to README limits. |
| 2026-12-17 | Engineering review fixes F-01–F-13 | Codex |  | Added tests and fixes for Unix mode preservation, symlinked restore targets, empty directories, checkpoint consistency, partial restore reporting, capture-cache identity, GC pins, watcher async-error degradation and capture lag, timeline scan exclusions, daemon per-project isolation/backoff, `flash on` readiness handshake, and unknown Git helper guarding. `make check` passes locally; disposable-container attack rerun scored 16/16. CI run 50060405109 passed `ubuntu-latest` but failed both macOS jobs because restore rejected the macOS top-level `/var` symlink; fixed in `f4038cd`. CI run 50060818435 for `f4038cd`: `ubuntu-latest` and `macos-15-intel` passed; `macos-latest` was still queued at report time. |
