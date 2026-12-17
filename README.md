# Flash

**Instant undo for your whole workspace.**

Flash records your workspace as it changes and saves a verified checkpoint before risky Git commands. It works with any agent, editor, or script because it watches the disk. No cloud, no account, no AI in the protection path.

Built during the Fireworks Ultra-fast Buildathon, December 2026.

## Install

```sh
cargo install --git https://github.com/Greatman62k/flash.git
flash setup
flash on
```

`flash setup` installs the Git wrapper, shell PATH hooks, and the systemd/launchd user service. `flash on` enrolls the current repository and saves a baseline snapshot. The first guarded Git command in an eligible repository auto-enrolls protection.

## Commands

| Command | Effect |
|---|---|
| `flash setup` | Install the Git wrapper, shell hooks, and background service |
| `flash on` / `flash off` | Start or stop protecting this project |
| `flash status` | Protection health, lag, disk use, and watcher state |
| `flash log` | List snapshots from HEAD back through history |
| `flash checkpoint` | Save a manual snapshot now |
| `flash undo [--yes]` | Return to the state before the last guarded command |
| `flash restore <id> --to DIR` | Restore a snapshot into a new or empty directory |
| `flash restore <id> --in-place [--exact] [--yes]` | Restore in place with a pre-restore snapshot |
| `flash doctor` | Diagnose wrapper, service, disk, and project protection |
| `flash daemon` | Run the background watcher service |

## Honest limits

- Calling `/usr/bin/git` or a Git library skips the guard. The timeline still records files.
- `rm -rf` and scripts are covered by the timeline only: you get the last saved version.
- Changes made and destroyed within the protection lag are lost.
- Ignored folders that are not watched are saved at checkpoints only.
- macOS extended attributes and file flags are not preserved.
- Flash is not a backup against disk failure, and not a security boundary against a hostile agent.

## Measured performance

Measured on Linux x86_64 with a release build; full details are in [`docs/BENCH.md`](docs/BENCH.md).

| Metric | Target | Measured |
|---|---:|---:|
| Wrapper overhead on safe commands | < 10 ms | 5.0 ms median |
| Checkpoint, 50k files, few changes | < 500 ms | 935.8 ms (missed target) |
| Change saved after last write | < 1 s | 999.3 ms |
| Idle CPU / memory | ~ 0% / < 100 MB | 0.0% / 3.7 MiB RSS |

## What is implemented

- Content-addressed vault with BLAKE3 blobs, canonical trees, snapshot chains, atomic HEAD, and project locking.
- Stable capture with stat checks, retries, reflink-or-copy, and fsync before rename.
- Filesystem watcher with debounce, periodic rescans, dropped-event rescans, skip policy, and status heartbeats.
- Guarded Git wrapper that checkpoints before risky commands and passes safe commands through unchanged.
- Restore with object verification before writing, temp-file renames, symlink safety, pre-restore snapshots, and exact `.git` metadata handling.
- `undo`, retention (7 days), garbage collection, and a 2 GiB free-space floor.
- Setup, auto-enroll, on/off, status, doctor, systemd/launchd service files, and CLI commands for checkpoint/log/restore.

## Verification status

- `make check` runs formatting, clippy with warnings denied, and tests on Ubuntu and macOS CI.
- Tests cover S1-S12 except the actual disk-full condition; a vault write failure is tested instead.
- The systemd and launchd unit files are tested for login/restart configuration, but actual start-at-login and crash restart were not verified in this environment.
- The Nexus agent wreck test was not run; [`scripts/wreck.sh`](scripts/wreck.sh) requires a disposable container or VM and refuses to run elsewhere.
- Fresh-machine install and shell login behavior were not verified end-to-end.
- Planned but not implemented in this build: `flash allow-once`, `flash restore --at`, `flash log [path]` filtering, and skipped-file listing in `flash status`.

## Demo

Run the safe local demo:

```sh
./scripts/demo.sh
```

Manual steps are in [`docs/DEMO.md`](docs/DEMO.md).

## Credits

Built with Rust and these libraries: `clap`, `notify`, `reflink-copy`, `blake3`, `directories`, `rustix`, `thiserror`, `anyhow`, and `tempfile` (tests).

AI assistance: implemented with Codex assistance during the event. The repository contains the code, tests, build log, and measured results.
