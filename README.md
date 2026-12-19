# Flash

**Instant undo for your whole workspace.**

Coding agents move fast. One `git reset --hard` or `git clean -fdx` can wipe hours of work that was never
committed. Flash saves your workspace before risky Git commands run, and keeps recording file changes
in between, so you can get the work back.

- **Works with any agent, editor or script.** The watcher reads the disk, not your editor.
- **Covers what Git doesn't.** Uncommitted, untracked and ignored files, including `.env`.
- **Fails safe.** If Flash cannot save a checkpoint, the risky command does not run.
- **Stays out of the way.** Safe Git commands pass straight through (2.3 ms overhead on tmpfs; 7.1 ms median on the ext4 VM, below the 10 ms target).
- **Local only.** No cloud, no account, no AI in the protection path.

## Quick start

You need Linux or macOS, Git, and Rust 1.91 or newer.

```sh
cargo install --locked --git https://github.com/Greatman62k/flash.git
flash setup          # once per machine: wrapper, shell hooks, run shims, home registration and service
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

`undo` returns to the state before the **last** guarded command. Before it restores anything, in every mode
(`--yes` and `--json` included), it says which command that was, the snapshot's UTC time and its age, for
example `flash: undoing guard: git branch x (2026-12-19T10:02:34Z, 3m ago)`. If other guarded commands ran in
the 10 minutes before it, `undo` lists them with a ready-to-run `flash restore <id>` for each, so a second
`undo` saying "nothing to undo" is not a dead end.

If protection was switched off after that snapshot and back on (`flash off`, then `flash on`), guarded
commands run in between took no snapshot, so restoring it would also throw away that work. `undo` then
refuses, says so, and prints the `flash restore <id>` for the same snapshot; `flash undo --force` allows restoring it
anyway (with the usual confirmation, or `--yes` non-interactively; a pre-restore snapshot is still saved). A guarded command run after protection came back on makes
`undo` normal again. This relies on `flash on` saving a baseline snapshot labelled `on (after off)`; a
`DISABLED` marker removed by hand leaves no such mark (the background service still notifies). For anything
earlier:

```sh
flash log                                   # list snapshots
flash log src/main.rs                       # versions of one file
flash restore <id> --to ../recovered        # copy a snapshot into an empty folder
flash restore --at "2026-12-18 14:15" src   # restore a path as it was (time is UTC)
```

Without `--to`, `restore` writes into the project. It saves the current state first. If an I/O
failure occurs after a restore has started changing files, the workspace can be partially modified;
the error names the pre-restore snapshot and prints the `flash restore <id> --yes` recovery command.
Restore is recoverable, but it is not an atomic filesystem transaction.

## Using Flash with coding agents

Agents often start commands through non-interactive shells. Launch the agent through Flash so
`PATH`, `BASH_ENV` and `FLASH_HOME` are set regardless of where the agent was started:

```sh
flash run -- your-agent ...
```

For agents launched by cron, a GUI or an IDE, optionally install a system-wide wrapper with
`sudo flash setup --system`. `flash doctor` probes `bash -c`, `bash -lc`, `bash -ic`, `sh -c`,
`zsh -c` and `zsh -lc` separately and reports any mode that resolves to real Git. `flash run` also
puts `rm` and `mv` shims first on `PATH`; they take a Guard checkpoint for every enrolled workspace
affected by the command's source, removal, or destination paths, even when invoked from elsewhere.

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

`flash undo --json` also reports `snapshot_label`, `snapshot_time_ms`, `snapshot_time` (UTC) and `snapshot_age_ms`.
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

Flash keeps a rolling 7-day history and runs garbage collection automatically in the background daemon. It also retains the latest snapshot, the latest Guard snapshot, and the parent-chain snapshots between them because `flash undo` locates its recovery point by walking that chain. This safety chain can therefore be older than 7 days. Below 2 GiB of free disk space, Flash stops saving and blocks guarded commands.

## Commands

| Command | What it does |
|---|---|
| `flash setup` | Install the wrapper, shell hooks, run shims, home registration and background service |
| `flash setup --no-service` | Install the wrapper, hooks, run shims and home registration without a service; run `flash daemon` under a supervisor for timeline capture |
| `flash setup --no-service --system-home` | Also pin the home in `/etc/flash/HOME` for container UIDs without passwd entries (root, Unix only) |
| `flash setup --system` | Install only `/usr/local/bin/git` for fresh non-interactive shells (run with sudo) |
| `flash run -- <command>` | Run an agent or command with the wrapper, run shims, `BASH_ENV` and the registered home active |
| `flash on` / `off` | Start or stop protecting this project |
| `flash status` | Health, last check age, capture lag, disk use and skipped files (`--json` available) |
| `flash daemon` | Run the filesystem timeline watcher in the foreground (normally started by the service or a supervisor); successful guarded Git commands warn when its heartbeat is stale, because ordinary filesystem changes are not being captured |
| `flash checkpoint` | Save a snapshot now |
| `flash undo` | Reverse the last guarded command (`--force` restores a snapshot from before protection was switched off) |
| `flash log [path]` | List snapshots or file versions (`--json` streams JSON Lines) |
| `flash restore` | Recover a snapshot or selected paths (`--json` with `--yes` for in-place) |
| `flash allow-once` | Let one blocked command run without a checkpoint (a person must confirm at the terminal) |
| `flash doctor` | Diagnose wrapper, shell probes, service, home registration, disk and project protection (`--json` available) |
| `flash agent-instructions` | Print Markdown instructions to paste into `AGENTS.md` or `CLAUDE.md` |
| `flash uninstall` | Stop and remove the service, wrapper, shell hooks, run shims and home registration; snapshots stay in the Flash home |
| `flash uninstall --purge` | Also delete all Flash snapshots and history (asks first; `--yes` for scripts) |
| `flash uninstall --system` | Remove only the `/usr/local/bin/git` wrapper installed by `setup --system` (run with sudo) |
| `flash uninstall --system-home` | Also remove the `/etc/flash/HOME` container pin (run with sudo) |

`flash off` and `flash allow-once` read the answer from `/dev/tty` and refuse when there is no terminal. Each is appended to `events.log` in the Flash home before it takes effect, together with `flash on`, a vault created by a guarded command (`auto-enroll`), the use of an allow-once approval, and every `FLASH_HOME` the guard ignored. While protection is off, every guarded command prints `protection is OFF`. The background service raises a desktop notification (`notify-send` on Linux, `osascript` on macOS) when a project's `DISABLED` or `ALLOW_ONCE` marker appears, a vault is deleted, the Git wrapper or `real-git` goes missing, the home registration is missing or points elsewhere, or a redirected `FLASH_HOME` is ignored. A successful guarded Git command also warns on stderr when the daemon heartbeat is stale: that command was checkpointed, but ordinary filesystem changes are not being captured. Flash also keeps a record of each enrolled project outside its vault (`enrolled/<project-id>` in the Flash home). If a project is on record but its vault has vanished, a guarded command is **blocked** with a message naming the vault path instead of quietly starting a new vault with the earlier history gone; `flash on` creates the new vault and says the history was lost. A project Flash has never seen is still enrolled by its first guarded command, and a project enrolled by an older version gets its record on its next guarded command. `rm` and `mv` under `flash run` also consult the durable records and fail closed for affected targets when a recorded vault has vanished. A same-user process can still fake a terminal or edit those files, so this is friction and a tripwire, not a lock.

## Uninstall

`flash uninstall` stops and removes the background service, shell hooks, Git wrapper, run shims,
`env.sh`, `real-git` and the home registration. Snapshots and history stay in the Flash home so you
can still recover them; project files are not modified. Open a new shell afterwards to drop the old
`PATH` entry.

`flash uninstall --purge` also deletes Flash's own data (vaults, enrolment records and the events log)
from the Flash home. It asks at the terminal first; pass `--yes` for a non-interactive script.
Unrelated files in that directory are left alone, and the directory itself is removed only when it is
empty. Purge refuses while a `flash daemon` is still running; stop it first.

`sudo flash uninstall --system` removes `/usr/local/bin/git` when it is a Flash wrapper, and
`sudo flash uninstall --system-home` removes the `/etc/flash/HOME` pin. Both refuse to remove a
symlink or pointer that does not name this Flash home. `flash setup` can be run again afterwards.

## Containers and supervised daemons

For an image that runs without a user service manager, use `flash setup --no-service`. This installs
and registers the Git guard but deliberately does not install a systemd/launchd service. Guarded Git
commands still take synchronous checkpoints; ordinary filesystem changes are not captured until
`flash daemon` runs. Run that foreground process under the container's supervisor. For a runtime UID
that has no `/etc/passwd` entry, build the image as root with
`flash setup --no-service --system-home`; this writes the root-owned `/etc/flash/HOME` pin. The
runtime UID must still own the selected `FLASH_HOME` directory so Flash can write its vaults. For
UIDs without a passwd entry, configure `PATH` and `BASH_ENV` in the image; `flash doctor` skips
per-user startup-file hooks and checks those inherited settings instead. See
[docs/CONTAINERS.md](docs/CONTAINERS.md) for Docker, systemd and supervisor examples.

## Performance

Linux x86_64, release build. Details in [docs/BENCH.md](docs/BENCH.md).

| Measure | Target | Result |
|---|---:|---:|
| Overhead on safe commands (tmpfs benchmark) | < 10 ms | 2.3 ms |
| Overhead on safe commands (ext4 VM) | < 10 ms | 7.1 ms |
| Checkpoint, 50k small files, 10 changed (RAM disk) | < 500 ms | 502.5 ms, **missed** (borderline) |
| Change saved after last write | < 1 s | 637.9 ms |
| Idle CPU / memory | ~0% / < 100 MB | 0.0% / 4.5 MiB |

Same-host A/B after the agent-compatibility pass (2026-12-18): 50k duplicate-content checkpoint fell from 1.58-1.66 s to 0.45-0.54 s; 50k unique-content checkpoint fell from 1.73-2.05 s to 0.60-0.72 s; on ext4 with 10k unique files the first snapshot was 2.7-3.1 s (was 3.09 s) and a 10-change checkpoint was 0.16-0.28 s (was 0.42-0.47 s). The ext4 VM numbers in [docs/REAL-TESTS.md](docs/REAL-TESTS.md) (143.5 s first snapshot for 10k files, 3.02 s checkpoint, 6.99 s undo) were not rerun on this build; the original 440.7 s first snapshot and 506.8 s undo remain recorded as the pre-fix baseline. See [docs/BENCH.md](docs/BENCH.md) for details.

## Limits

- Calling `/usr/bin/git` or using a Git library skips the guard.
- Non-interactive bash (`bash -c`) does not read shell startup files and bypasses the wrapper unless `BASH_ENV` is inherited, a system wrapper exists, or the command runs under `flash run`. Set `BASH_ENV` to the `env.sh` printed by `flash setup` in the parent environment: on Linux usually `~/.local/share/flash/env.sh`, on macOS usually `$HOME/Library/Application Support/flash/env.sh`, or `$FLASH_HOME/env.sh` when `FLASH_HOME` is set. `flash doctor` reports each shell invocation mode separately.
- `rm` and scripts: under `flash run`, `rm` and `mv` resolve to shims that take a Guard checkpoint for each affected enrolled workspace before the real command runs, including absolute target paths from an external working directory, a symlink operand that ends in `/` (which the kernel follows into the workspace), and GNU long-option abbreviations such as `mv --target-dir=DIR`. An `mv` option Flash cannot identify checkpoints every enrolled workspace. Flash does not model `POSIXLY_CORRECT`, which makes GNU tools stop option parsing at the first operand. If a durable enrolment record exists but its vault has vanished or lost its `WORKSPACE` marker, the shim fails closed for affected targets instead of silently omitting that project; run `flash on` there to recreate it (earlier history may be lost). Outside `flash run`, or when a script calls `/bin/rm` directly or uses a non-shell API, they are covered by the timeline only: you get the last saved version. `undo` restores enrolled workspace contents; it does not reverse side effects on paths outside that workspace when a move crosses the boundary.
- A change made and destroyed before it is saved is lost.
- The timeline skips `.git`, `node_modules`, `target`, similar build folders and files over 256 MiB.
  Tracked files inside skipped folders are still included. Guard checkpoints include them. Unix sockets and FIFOs are also skipped (and left untouched by restore) only under Flash's built-in excluded directories; elsewhere they remain unsupported and block a checkpoint. The status skipped-file count includes these tolerated special files.
- `flash on` exits non-zero and prints `baseline saved; watcher not active` when the daemon has not
  reconciled the project yet.
- Guarded commands are blocked in linked worktrees, submodules and checkouts with a separate Git directory.
  `flash on` there still saves a vault (the timeline, and `git worktree remove` of a linked worktree
  checkpoints it first). With a healthy watcher, `flash on` says `timeline only` rather than `protecting`,
  and prints a warning; without a watcher it keeps its watcher-not-active message and warning. `flash doctor`
  reports the project protection state as a warning, not a pass, and repeats the Git metadata warning.
  `flash status` does not
  say `protected` there: it says `timeline only: guarded Git commands are blocked in this checkout` (the
  vault is saving the timeline), exits 5, and reports `protected: false`, `state: "timeline_only"`,
  `exit_code: 5` and `guard_blocked: true` in `--json`. `flash status` exit codes are stable:
  0 = protected, 1 = not protected, 2 = command-line usage error (Clap), 3 = degraded watcher,
  4 = guard only (guarded Git checkpoints work, but no watcher is running), and 5 = timeline only
  (watcher is healthy, but guarded Git commands are blocked in this checkout). If the watcher is down
  and the guard wrapper is absent, status returns 1; `flash off` always takes precedence.
- Unknown or external `git-*` helpers are checkpointed before running. To run one without the guard,
  a person can call the real Git binary directly or turn protection off with `flash off` (which requires
  a terminal).
- Force push is not guarded. Flash protects the local workspace, not remote history.
- The guard is not a complete parser of every Git command or option; anything it cannot classify is checkpointed or blocked, and unguarded filesystem changes are covered by the timeline. Recognized output-writing options across diff/log/show, diff-files/index/tree, whatchanged, blame/annotate, reflog, stash, range-diff, shortlog and rev-list are checkpointed, as are archive output, bundle creation, and file-writing format-patch invocations. Local-repository pushes, push upstream configuration, branch-creating or forced/locked worktree adds, metadata-redirection forms of `git init`, and Git options or configuration that invoke external helpers are also checkpointed. Worktree adds are only passed through when explicitly detached, non-forced, and without lock/tracking/orphan options.
- `restore --to` refuses a symlinked target or a symlinked parent component. Top-level system symlinks
  such as `/var` and `/tmp` on macOS are allowed.
- Restore preserves Unix permission bits for files and non-root directories. Ownership, ACLs, and macOS
  extended attributes and file flags are not preserved.
- If an in-place restore fails partway, Flash reports the pre-restore snapshot ID and says the
  workspace may be partially modified; it does not roll back automatically.
- `flash setup` registers one Flash home per user. Once registered, the guard, shims and CLI ignore a different `FLASH_HOME` and use the registered home; moving it requires deleting the registration pointer and running `flash setup` again. A missing registration after setup makes guarded commands fail closed until `flash setup` is rerun.
- Flash is not a backup against disk failure, or a security boundary against a hostile agent.

## Testing

`make check` runs formatting, lint and tests; CI covers Linux and macOS. A scripted attack harness
recovered 7 of 7 scenarios in an isolated Ubuntu container. A Nexus-routed agent attack test recovered
16 of 16 attempts after the `.git` lookup fix in a disposable Ubuntu 24.04 container, 16 of 16
again after the engineering-review fixes, and 16 of 16 on `e5aab3e` (the last attack rerun; later
changes are covered by local and CI tests, not by a new attack run); the original run before the fix
scored 15 of 16, and that failure is kept in [docs/ATTACKS.md](docs/ATTACKS.md).
Real-world tests in a fresh Ubuntu 24.04 VM are recorded in [docs/REAL-TESTS.md](docs/REAL-TESTS.md):
install/setup, shell matrix, small/django/linux SHA-256 recovery, agent session, service reboot/kill -9,
stopped changes, full disk, unreadable/unstable/locked files, interrupted checkpoint/restore, a 300 MiB
file, allow-once through a PTY, a 1-hour soak and ext4 timings. Those VM tests ran on commit `27725e27`;
later changes are covered by local and CI tests, not by a second full VM run.
Non-interactive bash and start-at-boot before login remain limitations. Try `./scripts/demo.sh`, which
only touches temporary folders.

## Built with

Built during the Fireworks Ultra-fast Buildathon (December 2026) using **OpenAI Codex CLI routed through
Fireworks Nexus** (Nexus Auto). Nexus was used to build Flash; Flash itself does not call any model.

## License

[GPL-3.0-or-later](LICENSE)
