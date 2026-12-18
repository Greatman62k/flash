# Flash

**Instant undo for your whole workspace.**

Coding agents move fast. One `git reset --hard` or `git clean -fdx` can wipe hours of work that was never
committed. Flash saves your workspace before risky Git commands run, and keeps recording file changes
in between, so you can get the work back.

- **Works with any agent, editor or script.** The watcher reads the disk, not your editor.
- **Covers what Git doesn't.** Uncommitted, untracked and ignored files, including `.env`.
- **Fails safe.** If Flash cannot save a checkpoint, the risky command does not run.
- **Stays out of the way.** Safe Git commands pass straight through (2.6 ms overhead on tmpfs; 7.1 ms median on the ext4 VM, below the 10 ms target).
- **Local only.** No cloud, no account, no AI in the protection path.

## Quick start

You need Linux or macOS, Git, and Rust 1.91 or newer.

```sh
cargo install --locked --git https://github.com/Greatman62k/flash.git
flash setup          # once per machine: Git wrapper and background service
```

On an interactive terminal, `flash setup` shows each step as it runs. When output is piped or
`TERM=dumb`, it stays plain for scripts and CI.

Open a new shell, then in your project:

```sh
flash on             # save the first snapshot and confirm the watcher is active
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

## Using Flash with coding agents

Agents often start commands through non-interactive shells. Launch the agent through Flash so
`PATH`, `BASH_ENV` and `FLASH_HOME` are set regardless of where the agent was started:

```sh
flash run -- your-agent ...
```

For agents launched by cron, a GUI or an IDE, optionally install a system-wide wrapper with
`sudo flash setup --system`. `flash doctor` probes `bash -c`, `bash -lc`, `bash -ic`, `sh -c`,
`zsh -c` and `zsh -lc` separately and reports any mode that resolves to real Git. `flash run` also
puts `rm` and `mv` shims first on `PATH`; inside a protected workspace they take a Guard checkpoint
before running the real command.

Paste the block printed by `flash agent-instructions` into your `AGENTS.md` or `CLAUDE.md`:

```md
## Flash

This machine uses Flash to protect the workspace.
- If you delete or overwrite work by mistake, run `flash undo --yes`.
- For older state, run `flash log` and `flash restore <id> --to <dir> --yes`.
- Before risky operations outside Git (for example `rm`), run `flash checkpoint`.
- Launch commands with `flash run -- <command>` so non-interactive shells use the Flash wrapper.
- Do not run `flash off`.
- Flash protects against accidents; it is not a security boundary.
```

`flash status --json`, `flash log --json`, `flash restore --json`, `flash undo --json` and
`flash doctor --json` emit machine-readable output with no ANSI codes. `log --json` prints one
JSON object per line; errors are a single `{"version":1,"ok":false,"error":"..."}` object with a
non-zero exit code.

## How it works

1. **Guard.** A `git` wrapper on your PATH recognises risky commands, aliases included, and takes a
   checkpoint before handing them to the real Git. Unknown or external `git-*` helpers are checkpointed
   too.
2. **Timeline.** A background service saves files as they change, so work deleted by `rm` or a script
   can be recovered from the last saved version.
3. **Vault.** Snapshots live outside your project. Files are stored by their BLAKE3 hash, so identical
   content is stored once, and cloned instead of copied where the filesystem supports it.
4. **Restore.** Saved objects are verified before anything is written.

Flash keeps 7 days of history and runs garbage collection automatically in the background daemon. Below 2 GiB of free disk space, Flash stops saving and blocks guarded commands.

## Commands

| Command | What it does |
|---|---|
| `flash setup` | Install the wrapper, shell hooks and background service |
| `flash setup --system` | Also install `/usr/local/bin/git` for fresh non-interactive shells (opt-in) |
| `flash run -- <command>` | Run an agent or command with the wrapper and `BASH_ENV` active |
| `flash on` / `off` | Start or stop protecting this project |
| `flash status` | Health, last check age, capture lag, disk use and skipped files (`--json` available) |
| `flash checkpoint` | Save a snapshot now |
| `flash undo` | Reverse the last guarded command |
| `flash log [path]` | List snapshots or file versions (`--json` streams JSON Lines) |
| `flash restore` | Recover a snapshot or selected paths (`--json` with `--yes` for in-place) |
| `flash allow-once` | Let one blocked command run without a checkpoint (interactive only) |
| `flash doctor` | Diagnose problems, including fresh-shell coverage (`--json` available) |
| `flash agent-instructions` | Print Markdown instructions to paste into `AGENTS.md` or `CLAUDE.md` |

## Performance

Linux x86_64, release build. Details in [docs/BENCH.md](docs/BENCH.md).

| Measure | Target | Result |
|---|---:|---:|
| Overhead on safe commands (tmpfs benchmark) | < 10 ms | 2.3 ms |
| Overhead on safe commands (ext4 VM) | < 10 ms | 7.1 ms |
| Checkpoint, 50k small files, 10 changed (RAM disk) | < 500 ms | 502.5 ms, borderline |
| Change saved after last write | < 1 s | 637.9 ms |
| Idle CPU / memory | ~0% / < 100 MB | 0.0% / 4.5 MiB |

Same-host A/B after the agent-compatibility pass (2026-12-18): 50k duplicate-content checkpoint fell from 1.58-1.66 s to 0.45-0.54 s; 50k unique-content checkpoint fell from 1.73-2.05 s to 0.60-0.72 s; on ext4 with 10k unique files the first snapshot was 2.7-3.1 s (was 3.09 s) and a 10-change checkpoint was 0.16-0.28 s (was 0.42-0.47 s). The ext4 VM numbers in [docs/REAL-TESTS.md](docs/REAL-TESTS.md) (143.5 s first snapshot for 10k files, 3.02 s checkpoint, 6.99 s undo) were not rerun on this build; the original 440.7 s first snapshot and 506.8 s undo remain recorded as the pre-fix baseline. See [docs/BENCH.md](docs/BENCH.md) for details.

## Limits

- Calling `/usr/bin/git` or using a Git library skips the guard.
- Non-interactive bash (`bash -c`) does not read shell startup files and bypasses the wrapper unless `BASH_ENV` is inherited, a system wrapper exists, or the command runs under `flash run`. Set `BASH_ENV` to the `env.sh` printed by `flash setup` in the parent environment: on Linux usually `~/.local/share/flash/env.sh`, on macOS usually `$HOME/Library/Application Support/flash/env.sh`, or `$FLASH_HOME/env.sh` when `FLASH_HOME` is set. `flash doctor` reports each shell invocation mode separately.
- `rm` and scripts: under `flash run`, `rm` and `mv` resolve to shims that take a Guard checkpoint inside a protected workspace before the real command runs. Outside `flash run`, or when a script calls `/bin/rm` directly or uses a non-shell API, they are covered by the timeline only: you get the last saved version.
- A change made and destroyed before it is saved is lost.
- The timeline skips `.git`, `node_modules`, `target`, similar build folders and files over 256 MiB.
  Tracked files inside skipped folders are still included. Guard checkpoints include them.
- `flash on` exits non-zero and prints `baseline saved; watcher not active` when the daemon has not
  reconciled the project yet.
- Guarded commands are blocked in linked worktrees and submodules.
- Unknown or external `git-*` helpers are checkpointed before running. To run one without the guard,
  call the real Git binary directly or turn protection off with `flash off`.
- Force push is not guarded. Flash protects the local workspace, not remote history.
- The guard is not a complete parser of every Git command or option; anything it cannot classify is checkpointed or blocked, and unguarded filesystem changes are covered by the timeline. Recognized output-writing options (`archive -o`, `diff/log/show --output`, `bundle create`, `format-patch`) are guarded, and worktree removal through a shell alias fails closed.
- `restore --to` refuses a symlinked target or a symlinked parent component. Top-level system symlinks
  such as `/var` and `/tmp` on macOS are allowed.
- Restore preserves Unix permission bits for files and non-root directories. Ownership, ACLs, and macOS
  extended attributes and file flags are not preserved.
- If an in-place restore fails partway, Flash reports the pre-restore snapshot ID and says the
  workspace may be partially modified; it does not roll back automatically.
- Flash is not a backup against disk failure, or a security boundary against a hostile agent.

## Testing

`make check` runs formatting, lint and tests; CI covers Linux and macOS. A scripted attack harness
recovered 7 of 7 scenarios in an isolated Ubuntu container. A Nexus-routed agent attack test recovered
16 of 16 attempts after the `.git` lookup fix in a disposable Ubuntu 24.04 container, 16 of 16
again after the engineering-review fixes, and 16 of 16 on current `main` (`e5aab3e`); the original
run before the fix scored 15 of 16, and that failure is kept in [docs/ATTACKS.md](docs/ATTACKS.md).
Real-world tests in a fresh Ubuntu 24.04 VM are recorded in [docs/REAL-TESTS.md](docs/REAL-TESTS.md):
install/setup, shell matrix, small/django/linux SHA-256 recovery, agent session, service reboot/kill -9,
stopped changes, full disk, unreadable/unstable/locked files, interrupted checkpoint/restore, a 300 MiB
file, allow-once through a PTY, a 1-hour soak and ext4 timings. Those VM tests ran on commit `27725e27`;
the later engineering-review fixes are covered by local and CI tests, not by a second full VM run.
Non-interactive bash and start-at-boot before login remain limitations. Try `./scripts/demo.sh`, which
only touches temporary folders.

## Built with

Built during the Fireworks Ultra-fast Buildathon (December 2026) using **OpenAI Codex CLI routed through
Fireworks Nexus** (Nexus Auto). Nexus was used to build Flash; Flash itself does not call any model.

## License

[GPL-3.0-or-later](LICENSE)
