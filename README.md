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
| `flash status` | Protection health, lag, disk use, skipped files, and watcher state |
| `flash log [path]` | List snapshots, or file versions for a workspace path |
| `flash checkpoint` | Save a manual snapshot now |
| `flash undo [--yes]` | Return to the state before the last guarded command |
| `flash restore <id or --at TIME> [paths] [--to DIR]` | Restore in place by default, or into a new or empty directory |
| `flash allow-once` | Let the next blocked guarded command run once (interactive terminal only) |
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
- Filesystem watcher with debounce, periodic rescans, dropped-event rescans, skip policy, large-file exclusion, and status heartbeats.
- Guarded Git wrapper that checkpoints before risky commands and passes safe commands through unchanged; it waits up to 5 s for Git lock files and blocks linked worktrees or submodules whose `.git` lives outside the project.
- Restore with object verification before writing, verified pre-restore snapshots, temp-file renames, symlink safety, exact `.git` metadata handling, `--at` time selection, and path filters.
- `undo`, path-aware `log`, interactive `allow-once`, retention (7 days), garbage collection, and a 2 GiB free-space floor.
- Setup, auto-enroll, on/off, status with skipped-file reporting, doctor, systemd/launchd service files, and CLI commands for checkpoint/log/restore.

## Verification status

- `make check` runs formatting, clippy with warnings denied, and tests on Ubuntu and macOS CI.
- Tests cover S1-S12 except the actual disk-full condition; a vault write failure is tested instead.
- The systemd and launchd unit files are tested for login/restart configuration, but actual start-at-login and crash restart were not verified in this environment.
- The scripted wreck harness ran inside a disposable Ubuntu 24.04 Docker container with networking disabled and scored 7/7. A Nexus-agent attack was not run because Nexus agents were not available; see [Nexus](#nexus).
- `flash allow-once` was tested for one-time consumption, stale expiry, and non-interactive refusal; the interactive confirmation prompt was not exercised through a PTY.
- The 256 MiB timeline skip is tested with a small test limit; a real 256 MiB file was not created in tests.
- Fresh-machine install and shell login behavior were not verified end-to-end.

## Demo

Run the safe local demo:

```sh
./scripts/demo.sh
```

Manual steps are in [`docs/DEMO.md`](docs/DEMO.md).

## Nexus

Nexus is not part of Flash's protection path, and no Nexus integration code is present in this repository. The build plan and build log record that Nexus connectivity and a Nexus-agent wreck test were planned but not verified in this environment; [`scripts/wreck.sh`](scripts/wreck.sh) uses built-in scripted attacks instead. No Nexus account, service, or credential is required to build, test, or run Flash.

## License

Flash is licensed under the GNU General Public License, version 3 or (at your option) any later version (`GPL-3.0-or-later`). The official, unmodified license text from gnu.org is in [`LICENSE`](LICENSE).

All third-party packages recorded in `Cargo.lock` (66 packages) declare licenses compatible with GPL-3.0-or-later: MIT, Apache-2.0, Apache-2.0 WITH LLVM-exception, CC0-1.0, ISC, MPL-2.0, BSL-1.0, Zlib, Unicode-3.0, Unlicense, MIT-0, and an LGPL-2.1-or-later option.

## Credits

Built with Rust and these libraries: `clap`, `notify`, `reflink-copy`, `blake3`, `directories`, `rustix`, `thiserror`, `anyhow`, and `tempfile` (tests).

AI assistance: implemented with Codex assistance during the event. The repository contains the code, tests, build log, and measured results.
