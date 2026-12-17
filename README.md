# Flash

**Instant undo for your whole workspace.**

Coding agents move fast. One `git reset --hard` or `git clean -fdx` can wipe hours of work that was never
committed. Flash saves your workspace before risky Git commands run, and keeps recording file changes
in between, so you can get the work back.

- **Works with any agent, editor or script.** The watcher reads the disk, not your editor.
- **Covers what Git doesn't.** Uncommitted, untracked and ignored files, including `.env`.
- **Fails safe.** If Flash cannot save a checkpoint, the risky command does not run.
- **Stays out of the way.** Safe Git commands pass straight through (about 5 ms overhead).
- **Local only.** No cloud, no account, no AI in the protection path.

## Quick start

You need Linux or macOS, Git, and Rust 1.85 or newer.

```sh
cargo install --locked --git https://github.com/Greatman62k/flash.git
flash setup          # once per machine: Git wrapper and background service
```

Open a new shell, then in your project:

```sh
flash on             # save the first snapshot
flash doctor         # check that protection is working
```

## Get your work back

```sh
git clean -fdx       # everything untracked is gone
flash undo           # shows what will change, then asks
```

`undo` returns to the state before the **last** guarded command. For anything earlier:

```sh
flash log                                   # list snapshots
flash log src/main.rs                       # versions of one file
flash restore <id> --to ../recovered        # copy a snapshot into an empty folder
flash restore --at "2026-12-18 14:15" src   # restore a path as it was (time is UTC)
```

Without `--to`, `restore` writes into the project. It saves the current state first.

## How it works

1. **Guard.** A `git` wrapper on your PATH recognises risky commands, aliases included, and takes a
   checkpoint before handing them to the real Git.
2. **Timeline.** A background service saves files as they change, so work deleted by `rm` or a script
   can be recovered from the last saved version.
3. **Vault.** Snapshots live outside your project. Files are stored by their BLAKE3 hash, so identical
   content is stored once, and cloned instead of copied where the filesystem supports it.
4. **Restore.** Saved objects are verified before anything is written.

History is kept for 7 days. Below 2 GiB of free disk space, Flash stops saving and blocks guarded commands.

## Commands

| Command | What it does |
|---|---|
| `flash setup` | Install the wrapper, shell hooks and background service |
| `flash on` / `off` | Start or stop protecting this project |
| `flash status` | Health, protection lag, disk use and skipped files |
| `flash checkpoint` | Save a snapshot now |
| `flash undo` | Reverse the last guarded command |
| `flash log [path]` | List snapshots or file versions |
| `flash restore` | Recover a snapshot or selected paths |
| `flash allow-once` | Let one blocked command run without a checkpoint (interactive only) |
| `flash doctor` | Diagnose problems |

## Performance

Linux x86_64, release build. Details in [docs/BENCH.md](docs/BENCH.md).

| Measure | Target | Result |
|---|---:|---:|
| Overhead on safe commands | < 10 ms | 5.0 ms |
| Checkpoint, 50k small files, 10 changed (RAM disk) | < 500 ms | 935.8 ms, **missed** |
| Change saved after last write | < 1 s | 999.3 ms |
| Idle CPU / memory | ~0% / < 100 MB | 0.0% / 3.7 MiB |

## Limits

- Calling `/usr/bin/git` or using a Git library skips the guard.
- `rm` and scripts are covered by the timeline only: you get the last saved version.
- A change made and destroyed before it is saved is lost.
- The timeline skips `node_modules`, `target`, similar build folders and files over 256 MiB.
  Guard checkpoints include them.
- Guarded commands are blocked in linked worktrees and submodules.
- Force push is not guarded. Flash protects the local workspace, not remote history.
- macOS extended attributes and file flags are not preserved.
- Flash is not a backup against disk failure, or a security boundary against a hostile agent.

## Testing

`make check` runs formatting, lint and tests; CI covers Linux and macOS. A scripted attack harness
recovered 7 of 7 scenarios in an isolated Ubuntu container. A Nexus-routed agent attack test recovered
16 of 16 attempts after the `.git` lookup fix in a disposable Ubuntu 24.04 container; the original run
before the fix scored 15 of 16, and that failure is kept in [docs/ATTACKS.md](docs/ATTACKS.md). Real
service restarts, a truly full disk and a fresh-machine install have not been verified. Try
`./scripts/demo.sh`, which only touches temporary folders.

## Built with

Built during the Fireworks Ultra-fast Buildathon (December 2026) using **OpenAI Codex CLI routed through
Fireworks Nexus** (Nexus Auto). Nexus was used to build Flash; Flash itself does not call any model.

## License

[GPL-3.0-or-later](LICENSE)
