# Flash

**Instant undo for your whole workspace.**

Coding agents move fast. One `git reset --hard` or `git clean -fdx` can wipe hours of work that was never
committed. Flash saves your workspace before risky Git commands run, and keeps recording file changes
in between, so you can get the work back.

- **Works with any agent, editor or script.** The watcher reads the disk, not your editor.
- **Covers what Git doesn't.** Uncommitted, untracked and ignored files, including `.env`.
- **Fails safe.** If Flash cannot save a checkpoint, the risky command does not run.
- **Stays out of the way.** Safe Git commands pass straight through (2.3 ms overhead on tmpfs; 7.1 ms median on the 2026-12-17 ext4 VM, 14.4 ms on the 2026-12-20 rerun, above the 10 ms target; see Performance).
- **Local only.** No cloud, no account, no AI in the protection path.

## Quick start

Prebuilt binaries are available for Linux x86_64 and macOS arm64/x86_64. You need Git, `curl`, and
`sha256sum` or `shasum -a 256`. Download the installer, inspect it, then run it:

```sh
curl --proto '=https' --tlsv1.2 -fsSL https://raw.githubusercontent.com/Greatman62k/flash/main/install.sh -o install.sh
less install.sh
sh install.sh
flash setup          # once per machine: wrapper, shell hooks, run shims, home registration and service
```

The installer verifies the release checksum and installs to `~/.local/bin/flash` without requiring
root or editing shell files. To pin a release, set `FLASH_VERSION` (for example
`FLASH_VERSION=v0.1.0 sh install.sh`). If `~/.local/bin` is not on your `PATH`, add it or run
`~/.local/bin/flash setup`.

Alternative: build from source with Rust 1.91 or newer:

```sh
cargo install --locked --git https://github.com/Greatman62k/flash.git --bin flash
flash setup
```

On an interactive terminal, `flash setup` prints `… Setting up Flash, please wait`, then a `…`
running line and a `✓` completed line for each step. `flash on` does the same with
`… Loading your project, please wait`, and `flash uninstall`, `flash checkpoint`, `flash restore`,
`flash undo` and `flash doctor` show their own waiting header or running lines. `flash status`,
`flash off` and `flash allow-once` use colour on a terminal; `flash log`, `flash run`,
`flash daemon` and `flash agent-instructions` stay plain because they print data, pass output
through to another command, or run as a service. When output is piped or `TERM=dumb`, everything
stays plain for scripts and CI.

Reload your shell with `exec $SHELL -l` (or open a new terminal) so the Git wrapper is active,
then in your project:

```sh
flash on             # save a baseline snapshot and confirm the watcher is active
flash doctor         # check that protection is working
```

`flash setup` writes shell startup files. An already-open shell keeps its old `PATH` until it is
reloaded; `exec $SHELL -l` reloads in place without leaving the project directory.

On an interactive terminal, `flash setup` also offers to run `flash on` when the current directory
is inside a project (showing the detected project path) and to start a new login shell with
`$SHELL -l` so the wrapper is active without typing the reload command. A child process cannot
replace the shell that started it; exiting that new login shell returns to the previous one.

If `flash on` runs before `flash setup`, an interactive terminal asks whether to run `flash setup` now
or continue without setup. Without a terminal it continues with a warning; run `flash setup` for the
Git wrapper, shell hooks, run shims and service.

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

If the newest guarded entry is a read-only command that changed nothing (for example `git log` guarded
because `PAGER` or `GIT_PAGER` names a custom pager such as `less +!cmd`), `undo` skips that entry and
reverses the previous guarded command from the last 10 minutes instead. `undo` still reverses only one command; after a destructive command has
been reversed, running `undo` again says nothing to undo and points at earlier checkpoints. Restoring an
earlier checkpoint with `flash restore` restores the whole workspace to that point, so it can recover
several chained destructive commands at once.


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

Check that a non-interactive shell sees the wrapper:

```sh
flash run -- sh -c 'which git'   # must print the Flash wrapper path
```

For agents launched by cron, a GUI or an IDE, optionally install a system-wide wrapper with
`sudo flash setup --system`. `flash doctor` probes `bash -c`, `bash -lc`, `bash -ic`, `sh -c`,
`zsh -c`, `zsh -lc` and `bash -c` as sshd runs it (with `SSH_CLIENT` set, where bash reads `~/.bashrc`
and ignores `BASH_ENV`) separately and reports any mode that resolves to real Git. `flash run` also
puts `rm` and `mv` shims first on `PATH`; they take a Guard checkpoint for every enrolled workspace
affected by the command's source, removal, or destination paths, even when invoked from elsewhere.

`flash setup` also installs a pre-command hook for each detected agent. Each hook calls
`flash hook` before the agent runs a shell command; `flash hook` parses the command string
(including `/usr/bin/git`, `env`, `sudo`, `bash -c`, `eval`, chains and command substitutions),
runs the same classifier as the Git wrapper, and takes a Guard checkpoint before the command is
allowed. If the checkpoint fails, the hook answers "deny" in the form the agent understands and
the command does not run. Codex CLI asks you to trust new hooks: run `/hooks` in Codex once after
`flash setup`.

| Agent | Hook config | Status |
| --- | --- | --- |
| Claude Code | `~/.claude/settings.json` | config and payload tested only |
| Codex CLI | `~/.codex/hooks.json` | config and payload tested only |
| OpenCode | `~/.config/opencode/plugins/flash-guard.js` | config and payload tested only |
| Gemini CLI | `~/.gemini/settings.json` | config and payload tested only |
| GitHub Copilot CLI / VS Code Copilot Chat | `~/.copilot/hooks/flash.json` | config and payload tested only |
| Cursor | `~/.cursor/hooks.json` | config and payload tested only |
| Qwen Code | `~/.qwen/settings.json` | config and payload tested only |
| Kiro | `~/.kiro/hooks/flash-guard.json` | config and payload tested only |
| Crush | `~/.config/crush/crushrc` | config and payload tested only |
| Google Antigravity | `~/.gemini/config/hooks.json` | config and payload tested only |
| Factory Droid | `~/.factory/hooks.json` | config and payload tested only |
| Amp | `~/.config/amp/plugins/flash-guard.ts` | config and payload tested only |
| Grok | `~/.grok/hooks/flash-guard.json` | config and payload tested only |
| Hermes | `~/.hermes/config.yaml` | config and payload tested only |
| Continue | none | not supported: no official pre-command hook |
| Aider | none | not supported: no pre-command hook |

"config and payload tested only" means the installer, removal, doctor checks and recorded payload
fixtures pass the test suite; no live agent session with model calls was run here. The full table,
official doc links and status definitions are in
[docs/AGENT-COMPATIBILITY.md](docs/AGENT-COMPATIBILITY.md). For an agent not listed, call
`flash hook --command "<command>" --cwd "<directory>"` (exit 2 blocks). Hooks never cover library
calls (libgit2), agents with hooks disabled, an agent that ignores a block, or unsupported agents.

Paste the block printed by `flash agent-instructions` into your `AGENTS.md` or `CLAUDE.md`:

```md
## Flash

This machine uses Flash to protect the workspace.
- If you delete or overwrite work by mistake, run `flash undo --yes`.
- If `flash undo` says `nothing to undo` after a read-only Git command, run the `flash restore <id> --yes` command it prints.
- For older state or chained destructive commands, run `flash log` and `flash restore <id> --yes` (or `--to <dir>`). Restoring an earlier checkpoint restores the whole workspace to that point.
- Before risky operations outside Git (for example `rm`), run `flash checkpoint`.
- Launch commands with `flash run -- <command>` so non-interactive shells use the Flash wrapper.
- `flash setup` installs pre-command hooks for supported coding agents that checkpoint Git commands, including `/usr/bin/git`, before they run. For other agents, use `git` from `PATH`, not an absolute path, which bypasses the wrapper.
- Do not run `flash off`.
- Flash protects against accidents; it is not a security boundary.
```

`flash undo --json` also reports `snapshot_label`, `snapshot_time_ms`, `snapshot_time` (UTC) and `snapshot_age_ms`; when it skips a no-op read-only guard entry it adds `skipped_snapshot_id` and `skipped_snapshot_label`.
`flash restore --json` adds `paired` (true when the snapshot is half of a linked-worktree pair) and `note`
(the text above, or null).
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

Flash keeps a rolling 7-day history and runs garbage collection automatically in the background daemon. It also retains the latest snapshot, the latest Guard snapshot, and the parent-chain snapshots between them because `flash undo` locates its recovery point by walking that chain. This safety chain can therefore be older than 7 days. Below 2 GiB of free disk space, Flash stops saving and blocks guarded commands. A vault can also be given a size limit with `flash limit SIZE` (for example `flash limit 20GiB`; a whole number of bytes, or a number with `KiB`, `MiB`, `GiB` or `TiB`, all powers of 1024). `flash limit` alone shows the limit and `flash limit --remove` removes it. The limit is the file `MAX_BYTES` in that project's vault directory, which can still be written by hand as one decimal number of bytes. While the vault is at or over that size Flash stops saving and blocks guarded commands, and `flash status` does not say `protected`; it never deletes history to make room. The size is checked before a checkpoint, so one checkpoint can take the vault past the limit. A `MAX_BYTES` that is not a whole number above zero also blocks, rather than being ignored. There is no limit unless you set one. Setting a first limit or a lower one needs no confirmation. Raising or removing a limit, or replacing one that cannot be read, lifts a block, so it needs a person at a terminal, like `flash allow-once`, and is written to `events.log` first. A sparse file (a VM disk image or a preallocated database, say) is read back as zeros for its holes, so Flash would save it at its full length. A checkpoint that meets a file with 1 GiB or more of holes (as the filesystem reports them) whose content the vault does not already hold is refused instead, naming the file, and guarded commands are blocked until the file is moved out of the project or shrunk, or `flash allow-once` runs one command without a checkpoint. Smaller sparse files are saved as before. The check runs when a file is first saved or has changed. A large sparse file that an earlier version already saved stays unblocked while it is unchanged, and also if Flash's stat cache for the project is lost: Flash then reads the file once to hash it (reading holes writes nothing to the vault) and accepts it only if the vault already holds that exact content, since that takes no new space. That read is skipped when no stored blob has the file's length, so a sparse file that is new to the vault is refused without being read; on a file of tens of gigabytes the read takes as long as hashing that many bytes. There is no setting to exclude a file from checkpoints. On a platform or filesystem with no hole map the check does nothing.

## Commands

| Command | What it does |
|---|---|
| `flash setup` | Install the wrapper, shell hooks, run shims, agent hooks, home registration and background service |
| `flash setup --no-service` | Install the wrapper, hooks, run shims, agent hooks and home registration without a service; run `flash daemon` under a supervisor for timeline capture |
| `flash setup --no-service --system-home` | Also pin the home in `/etc/flash/HOME` for container UIDs without passwd entries (root, Unix only) |
| `flash setup --system` | Install only `/usr/local/bin/git` for fresh non-interactive shells (run with sudo) |
| `flash run -- <command>` | Run an agent or command with the wrapper, run shims, `BASH_ENV` and the registered home active |
| `flash on` / `off` | Start or stop protecting this project |
| `flash status` | Health, last check age, capture lag, disk use, skipped files and Git-bypass warnings (`--json` available) |
| `flash daemon` | Run the filesystem timeline watcher in the foreground (normally started by the service or a supervisor); successful guarded Git commands warn when its heartbeat is stale, because ordinary filesystem changes are not being captured |
| `flash checkpoint` | Save a snapshot now |
| `flash undo` | Reverse the last guarded command (`--force` restores a snapshot from before protection was switched off) |
| `flash log [path]` | List snapshots or file versions (`--json` streams JSON Lines) |
| `flash restore` | Recover a snapshot or selected paths (`--json` with `--yes` for in-place) |
| `flash allow-once` | Let one blocked command run without a checkpoint (a person must confirm at the terminal) |
| `flash limit [SIZE]` | Show, set (`flash limit 20GiB`) or remove (`--remove`) the vault size limit; raising or removing one needs a person at the terminal |
| `flash doctor` | Diagnose wrapper, shell probes, agent hooks, service, home registration, disk and project protection (`--json` available) |
| `flash agent-instructions` | Print Markdown instructions to paste into `AGENTS.md` or `CLAUDE.md` |
| `flash hook` | Pre-command hook entry point installed for supported coding agents; checkpoints guarded Git commands before the agent runs them |
| `flash uninstall` | Stop and remove the service, wrapper, shell hooks, run shims, agent hooks and home registration; asks at the terminal; snapshots stay in the Flash home |
| `flash uninstall --purge` | Also delete all Flash snapshots and history (asks at the terminal; `--yes` skips the prompt only with a terminal) |
| `flash uninstall --binary` | Also remove the Flash executable (`cargo uninstall flash-cli` for a Cargo install; otherwise a user-owned file; never system paths) |
| `flash uninstall --system` | Remove only the `/usr/local/bin/git` wrapper installed by `setup --system` (run with sudo) |
| `flash uninstall --system-home` | Also remove the `/etc/flash/HOME` container pin (run with sudo; asks at the terminal) |

`flash --help` lists every command with its flags and common examples. Run `flash <command> --help`
or `flash help <command>` for the full help of one command.

`flash off`, `flash allow-once` and a `flash limit` that raises or removes a limit read the answer from `/dev/tty` and refuse when there is no terminal. Each is appended to `events.log` in the Flash home before it takes effect, together with `flash on`, a vault created by a guarded command (`auto-enroll`), the use of an allow-once approval, and every `FLASH_HOME` the guard ignored. While protection is off, every guarded command (Git, and `rm`/`mv` under `flash run`) prints `protection is OFF` and first appends an `unprotected-run` line with the command to `events.log`; if that line cannot be written, the command is blocked and does not run. The background service notifies about each such run even when the `DISABLED` marker is gone again before it looks (the first run in a project at once, then one notice per minute with a count of the runs held back). The service also saves how far it has read `events.log` (`events.seen` in the Flash home) and, when it starts, announces what was recorded since, so stopping it before a run does not hide the run: up to five events are announced one by one, marked as recorded while the service was not running, and the rest are counted. `flash setup` saves the log's current length as that position, so the first start announces what was recorded after setup and does not replay an older log. If the position is missing or unreadable after a daemon has run in this home, the service says it lost its place and checks the whole log instead of skipping the gap. Deleting `events.seen` alone therefore does not hide a run; deleting `DAEMON_LOCK` as well, or editing `events.log`, still can, and the daemon will not notice. Flash therefore also copies every line it writes to `events.log` into the system log (`logger -t flash -p auth.notice`, so `journalctl -t flash` on a Linux machine with journald), and the daemon marks its own start there with a `daemon-start` line. A process of the same user can add lines to the system log but cannot remove or edit the ones already there, so an event missing from `events.log` that is present in the system log shows that the file was edited. **You make that comparison yourself: the daemon does not read the system log and does not alert from it.** The copy is best effort: if no `logger` program or system log is reachable the command still runs, and the daemon says on its stderr at start that events are not being copied. `logger` is run by absolute path (`/usr/bin/logger`, then `/bin/logger`), not found through `PATH`. Long lines are cut at 900 characters in the copy only. Not covered: events from before this version, anything that never goes through a Flash command (a `DISABLED` marker written by hand and a real Git run directly), a flood of messages that makes journald drop entries (journald rate-limits per service; not tested), and anyone with root. The macOS unified log is expected to receive the same lines through `logger` but this was not verified on a Mac. `flash uninstall --purge` does not touch the system log. The background service raises a desktop notification (`notify-send` on Linux, `osascript` on macOS) when a project's `DISABLED` or `ALLOW_ONCE` marker appears, a vault is deleted, the Git wrapper or the saved real Git executable is missing or unusable, the Git wrapper is no longer a symlink to the running Flash binary (retargeted or replaced; not said when the daemon's own binary was replaced under it), the wrapper was swapped and put back between two checks (it compares the file's identity, so it can say a swap happened but not what ran meanwhile), a system wrapper (`flash setup --system`) the service had seen lead to this binary is gone or redirected (a `/usr/local/bin/git` that was never Flash's is left alone; the service remembers the one it saw in `SYSTEM_WRAPPER` in the Flash home), the home registration is missing or points elsewhere, or a redirected `FLASH_HOME` is ignored. A successful guarded Git command also warns on stderr when the daemon heartbeat is stale: that command was checkpointed, but ordinary filesystem changes are not being captured. Flash also keeps a record of each enrolled project outside its vault (`enrolled/<project-id>` in the Flash home). If a project is on record but its vault has vanished, a guarded command is **blocked** with a message naming the vault path instead of quietly starting a new vault with the earlier history gone; `flash on` creates the new vault and says the history was lost. A project Flash has never seen is still enrolled by its first guarded command, and a project enrolled by an older version gets its record on its next guarded command. `rm` and `mv` under `flash run` also consult the durable records and fail closed for affected targets when a recorded vault has vanished. A same-user process can still fake a terminal or edit those files, so this is friction and a tripwire, not a lock.

## Uninstall

`flash uninstall` and `flash uninstall --purge` read the answer from `/dev/tty` and refuse when there
is no terminal, like `flash off`. Saying no cancels without changing anything. On an interactive
terminal, uninstall shows each step as it runs, like `flash setup`.

`flash uninstall` stops and removes the background service, shell hooks, Git wrapper, run shims,
`env.sh`, `real-git` and the home registration. Snapshots and history stay in the Flash home so you
can still recover them; project files are not modified. It finishes with:

    Flash is still installed. Run `flash uninstall --binary` or `cargo uninstall flash-cli` to remove the program.

`flash uninstall --binary` also removes the Flash executable. If Cargo installed it (the executable is
in a Cargo home's `bin/` directory and Cargo's `.crates2.json` or `.crates.toml` records `flash-cli`
with the `flash` binary), Flash runs `cargo uninstall flash-cli` using that Cargo home. Otherwise it
deletes the executable only when it is a regular file in a folder you own and not in a system-owned
path (`/bin`, `/sbin`, `/usr`, `/opt`, `/System`, `/Library`, `/Applications`); it never touches
system-owned paths. If it cannot remove the executable, it says exactly why and prints the command to
run. It prints `flash: uninstalled` only when everything requested is gone.

`flash uninstall --purge` also deletes Flash's own data (vaults, enrolment records and the events log)
from the Flash home. It asks at the terminal first; `--yes` skips the prompt only when a terminal is
present. Unrelated files in that directory are left alone, and the directory itself is removed only
when it is empty. Purge refuses while a `flash daemon` is still running; stop it first.

`sudo flash uninstall --system` removes `/usr/local/bin/git` when it is a Flash wrapper, and
`sudo flash uninstall --system-home` removes the `/etc/flash/HOME` pin (it also asks at the terminal).
Both refuse to remove a wrapper or pointer that does not name the Flash home being uninstalled.
`flash setup` can be run again afterwards.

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
| Overhead on safe commands (ext4 VM, 2026-12-20) | < 10 ms | 14.4 ms, **missed** (7.1 ms on 2026-12-17) |
| Checkpoint, 50k small files, 10 changed (RAM disk) | < 500 ms | 502.5 ms, **missed** (borderline) |
| Change saved after last write | < 1 s | 637.9 ms |
| Idle CPU / memory | ~0% / < 100 MB | 0.0% / 4.5 MiB |

Same-host A/B after the agent-compatibility pass (2026-12-18): 50k duplicate-content checkpoint fell from 1.58-1.66 s to 0.45-0.54 s; 50k unique-content checkpoint fell from 1.73-2.05 s to 0.60-0.72 s; on ext4 with 10k unique files the first snapshot was 2.7-3.1 s (was 3.09 s) and a 10-change checkpoint was 0.16-0.28 s (was 0.42-0.47 s). The full VM rerun on 2026-12-20 (commit `5734cc0`, QEMU 4 vCPU / 6 GiB RAM / 40 GiB ext4) measured a 10k-file first snapshot of 11.49 s (143.5 s on 2026-12-17; 440.7 s original), a 10-change checkpoint of 3.30 s, an undo of 2.28 s, and a wrapper overhead median of 14.35 ms (real Git 10.16 ms, wrapper 24.51 ms), which misses the <10 ms target; repeat runs measured 11.1-17.0 ms. Details and every failure are in [docs/REAL-TESTS.md](docs/REAL-TESTS.md). See [docs/BENCH.md](docs/BENCH.md) for benchmark details.

## Limits

- Calling `/usr/bin/git` or using a Git library skips the Git wrapper. `flash setup` installs agent pre-command hooks for supported coding agents that catch shell commands (including absolute `/usr/bin/git`) before they run; `flash run -- <agent>` and `sudo flash setup --system` cover PATH-based Git in clean environments. Hooks never cover library calls (libgit2), agents with hooks disabled, an agent that ignores a block, or unsupported agents.
- Non-interactive `bash -c` and `sh -c` from a clean environment bypass the wrapper unless `BASH_ENV`/`PATH` is inherited, a system wrapper exists, or the command runs under `flash run`. Bash does not read startup files for `bash -c`; `sh` (dash on Ubuntu) ignores `BASH_ENV` entirely, so it is protected only when `PATH` is inherited. Set `BASH_ENV` to the `env.sh` printed by `flash setup` in the parent environment: on Linux usually `~/.local/share/flash/env.sh`, on macOS usually `$HOME/Library/Application Support/flash/env.sh`, or `$FLASH_HOME/env.sh` when `FLASH_HOME` is set. `flash doctor` reports each shell invocation mode separately.
- A file written continuously (for example a dev-server log) can make a guarded command block, and can make a timeline save fail until writes stop: the checkpoint retries when the workspace changes while it is being saved, and if writes do not stop it fails (the Git command does not run; `flash status` reports the watcher degraded).
- On filesystems without cloning (for example ext4), the first snapshot is a full copy and uses about the project's size in disk space.
- `flash status` warns when the repository's HEAD reflog shows a file-changing Git operation (`reset`, `checkout`, `rebase`, `merge`, `pull`, `cherry-pick`, `revert`, `am`) with no Guard checkpoint before it, because that suggests Git ran outside the wrapper. It only considers operations after the oldest snapshot in the vault, so pre-enrolment history is ignored. It is best effort and read-only: it cannot see operations that leave no reflog entry (`git checkout -- <file>`, `git restore`, `git clean`), and it matches a reflog entry to a Guard checkpoint by time and command label, so an unusual sequence, or an operation in the same second as the oldest snapshot, can miss or misattribute one. The warning appears in the text output and in the `warnings` array of `flash status --json`.
- `rm` and scripts: under `flash run`, `rm` and `mv` resolve to shims that take a Guard checkpoint for each affected enrolled workspace before the real command runs, including absolute target paths from an external working directory, a symlink operand that ends in `/` (which the kernel follows into the workspace), and GNU long-option abbreviations such as `mv --target-dir=DIR`. An `mv` option Flash cannot identify checkpoints every enrolled workspace. If a durable enrolment record exists but its vault has vanished or lost its `WORKSPACE` marker, the shim fails closed for affected targets instead of silently omitting that project; run `flash on` there to recreate it (earlier history may be lost). Outside `flash run`, or when a script calls `/bin/rm` directly or uses a non-shell API, they are covered by the timeline only: you get the last saved version. `undo` restores enrolled workspace contents; it does not reverse side effects on paths outside that workspace when a move crosses the boundary.
- A change made and destroyed before it is saved is lost.
- Chained commands get one checkpoint per guarded command. `git reset --hard && git clean -fdx` is
  two commands, so `flash undo` reverses only the last one (`git clean -fdx`); the earlier checkpoint
  is still saved and `flash undo` prints its `flash restore <id>` command. Use `flash undo` for the
  last command and `flash restore` to reach earlier ones. Restoring an earlier checkpoint restores the
  whole workspace to that point, so it recovers everything later chained commands removed.
- The timeline skips `.git`, `node_modules`, `target` and similar build folders. A folder is
  skipped by name at any depth (`packages/app/build/` as well as `build/`), so a new, untracked file
  inside one is not in the timeline; a file that is merely named `build` is not a folder and is
  kept. Tracked files inside skipped folders are still included. Guard checkpoints include them.
  Unix sockets and FIFOs are also skipped (and left untouched by restore) only under Flash's built-in
  excluded directories; elsewhere they remain unsupported and block a checkpoint. The status
  skipped-file count includes these tolerated special files. Large files are not skipped: the
  timeline stores them like any other file. On filesystems without cloning, each new version of a
  large file is a full copy, so a file that changes often can use disk quickly; `flash limit SIZE`
  caps the vault and the 2 GiB free-space floor stops checkpoints before the disk fills.
- `flash on` exits non-zero and prints `baseline saved; watcher not active` when the daemon has not
  reconciled the project yet. When no daemon is running but the Git wrapper is installed and guarded
  commands are not blocked in this checkout, the status is 4, the same as `flash status` for guard only
  (guarded Git commands still checkpoint; ordinary file changes are not being captured). Every other
  case where protection did not come up keeps status 1.
- **Linked worktrees.** A guarded command in a linked worktree takes a *paired* checkpoint: a snapshot of the
  worktree's files in its own vault, and a snapshot of the main repository in the main repository's vault,
  tied together by a record in the worktree's vault. The main repository must already be protected (`flash on`
  there); Flash never enrols or switches it on, and blocks the command, naming the main repository, when it
  is off or has no vault. These commands are supported: `reset`, `clean`, `checkout`, `switch`, `restore`,
  `rm`, `rebase`, `merge`, `pull`, `cherry-pick`, `revert`, `am` and `commit`. Everything else that the guard
  would checkpoint (`gc`, `prune`, `reflog expire`, `update-ref`, `branch -D`, `stash`, `push`, `fetch`, `worktree`,
  ...) stays blocked there, because it can delete objects or other branches, or touches shared state Flash
  cannot put back. `flash undo` in the worktree reverses both sides: the worktree's files, the worktree's `HEAD`,
  index and rebase state, and the branches the worktree's `HEAD` pointed at before and after the command
  (moved, created or deleted by it). A command that also moves some other branch, such as
  `git pull origin a:b`, does not have that other branch reverted.
  Branch heads are put back with Git's compare-and-swap, in one transaction, only if they are still where the
  command left them; if one moved since, `flash undo` refuses and names it (`--force` leaves it alone and
  restores the rest, saying what it skipped). Other branches, and the main repository's own files, are never
  touched. A missing pair record, an unavailable main repository, or a command that never finished recording
  its branch heads also refuse until `--force`. The main repository's `flash undo` never sees these
  partner snapshots. Garbage collection keeps a partner snapshot while a worktree's record names it.
  Limits: stash is not supported. Git's own `gc` may prune objects a command made unreachable after its
  expiry (two weeks by default); undo then fails without changing any branch, because the compare-and-swap
  transaction is all-or-nothing (tested with a real Git). A pair record written before branch scoping existed has no
  recorded branch scope and keeps the old unscoped behaviour. A main repository marked `core.bare` is blocked, as is a
  worktree of a bare repository. SHA-256 repositories, `extensions.worktreeConfig`, and two worktrees
  running guarded commands at once are tested.
  `flash restore <id>` on one half of a pair puts back only that worktree's files, prints a `note:` saying
  so before it changes anything, and points to `flash undo`, which covers both sides but only for the latest
  guarded command.
  `flash doctor` adds a `Worktree pairs` row when any pair record exists. It warns about a record whose
  main repository's vault or partner snapshot is gone, or whose protection is off (`flash undo` of it would
  fail), and about a damaged record or stray file in a `pairs/` directory, which makes garbage collection of
  every other vault collect nothing until it is repaired or removed. It only reports; it deletes nothing.
- Guarded commands are blocked in submodules, checkouts with a separate Git directory, and linked worktrees
  whose main repository is not protected.
  `flash on` there still saves a vault (the timeline, and `git worktree remove` of a linked worktree
  checkpoints it first). With a healthy watcher, `flash on` says `timeline only` rather than `protecting`,
  and prints a warning; without a watcher it keeps its watcher-not-active message and warning. `flash doctor`
  reports the project protection state as a warning, not a pass, and repeats the Git metadata warning.
  `flash status` does not
  say `protected` there: it says `timeline only: guarded Git commands are blocked in this checkout` (the
  vault is saving the timeline), exits 5, and reports `protected: false`, `state: "timeline_only"`,
  `exit_code: 5` and `guard_blocked: true` in `--json`. It also refuses to say `protected` when the
  watcher is healthy but no Git wrapper is installed (neither the per-user wrapper nor
  `setup --system`): it says `timeline only: the Git wrapper is missing; run \`flash setup\``, exits 5,
  and reports `protected: false`, `state: "timeline_only"` and `exit_code: 5`. `flash status` exit codes
  are stable: 0 = protected, 1 = not protected, 2 = command-line usage error (Clap), 3 = degraded
  watcher, 4 = guard only (guarded Git checkpoints work, but no watcher is running), and 5 = timeline
  only (watcher is healthy, but guarded Git commands are blocked in this checkout or the Git wrapper
  is missing). If the watcher is down and the guard wrapper is absent, status returns 1; `flash off`
  always takes precedence.
- Unknown or external `git-*` helpers are checkpointed before running. To run one without the guard,
  a person can call the real Git binary directly or turn protection off with `flash off` (which requires
  a terminal).
- Force push to a remote is not guarded. Flash protects the local workspace, not remote history.
- The guard is not a complete parser of every Git command or option; anything it cannot classify is checkpointed or blocked, and unguarded filesystem changes are covered by the timeline. Recognized output-writing options across diff/log/show, diff-files/index/tree, whatchanged, blame/annotate, reflog, stash, range-diff, shortlog and rev-list are checkpointed, as are archive output, bundle creation, file-writing format-patch invocations, and `git clone` options that run or copy external code (`--upload-pack`/`-u`, `--template`, `--config`/`-c`, `--separate-git-dir`, recursive submodules, bundle URIs and external transports). Local-repository pushes, push upstream configuration, branch-creating or forced/locked worktree adds, metadata-redirection forms of `git init`, and Git options or configuration that invoke external helpers are also checkpointed. An ordinary `EDITOR`, `VISUAL`, `PAGER`, `GIT_PAGER`, `GIT_EDITOR`, `LESS` or `MANPAGER` (a listed editor or pager such as `vim`, `code --wait`, `less -FRX`, `cat` or `true`, or display-only `LESS` options, without shell syntax or command options) does not count: safe commands still pass straight through. Any other editor or pager value guards commands that can reach an editor or pager, not every command (`git status` and `rev-parse` never page; `git log`, `diff`, `commit` and `rebase` can). `GIT_SSH`, `GIT_SSH_COMMAND`, `GIT_ASKPASS`, `SSH_ASKPASS` and `GIT_PROXY_COMMAND` guard commands that can reach a remote. `GIT_EXTERNAL_DIFF`, `GIT_EXEC_PATH` and a `GIT_TRACE*` output file guard every command. `commit.gpgsign=true` and git-lfs filters in your Git config also still checkpoint every command. Worktree adds are only passed through when explicitly detached, non-forced, and without lock/tracking/orphan options.
- `restore --to` refuses a symlinked target or a symlinked parent component. Top-level system symlinks
  such as `/var` and `/tmp` on macOS are allowed.
- Restore preserves Unix permission bits for files and non-root directories. Ownership, ACLs, and macOS
  extended attributes and file flags are not preserved (an accepted limit: it would change the vault
  format).
- If an in-place restore fails partway, Flash reports the pre-restore snapshot ID and says the
  workspace may be partially modified. It does not roll back automatically, by design; the error
  names the exact `flash restore <id> --yes` command that returns the workspace to its state
  before the restore.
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
file, allow-once through a PTY, a 1-hour soak and ext4 timings. The full suite was rerun on commit
`5734cc0` on 2026-12-20 (CI run `50630869659` green on `ubuntu-latest`, `rust-1.91`, `macos-latest` and
`macos-15-intel`); results and every failure are in [docs/REAL-TESTS.md](docs/REAL-TESTS.md). Known
limitations: non-interactive bash and `sh -c` from a clean environment bypass the wrapper unless run
under `flash run` or with `--system`, start-at-boot before login (`Linger=no`), and the watcher loses
inotify coverage if a protected workspace directory is deleted and recreated while the daemon runs.
Changes made after that run, including `flash limit`, the system-log copy, the editor and pager narrowing
and others in [docs/BUILD-LOG.md](docs/BUILD-LOG.md), are covered by local tests, not by a second full
VM run.
Try `./scripts/demo.sh` for a short presentation, or `./scripts/demo-check.sh` for the full end-to-end
check; both only touch temporary folders.

## Built with

Built during the Fireworks Ultra-fast Buildathon (December 2026) using **OpenAI Codex CLI routed through
Fireworks Nexus** (Nexus Auto). Nexus was used to build Flash; Flash itself does not call any model.

## Linked-worktree coverage boundary

Flash can create paired checkpoints for a restricted set of guarded operations in a standard linked worktree when the main repository is protected (the worktree vault is created by `flash on` or by its first guarded command). This is not general support for every Git command in every worktree layout. Commands outside the paired-operation allowlist remain blocked. In particular, `rebase --update-refs` (including configured and abbreviated forms), `GIT_NAMESPACE` or `--namespace`, and recursive submodule updates are refused because the current pair record cannot safely restore sibling refs, namespace context, or nested submodule administration. Direct submodule operations and separate-Git-dir layouts remain fail-closed.

For guarded operations, an explicitly configured `GIT_INDEX_FILE` or `GIT_OBJECT_DIRECTORY` must resolve inside the workspace checkpoint or the linked worktree's own paired Git-admin directory (a relative path is checked both from the current directory and from the worktree's top level, because Git uses either depending on the command). External state paths are refused; a normal workspace snapshot does not cover them.

The Bash setup hook is placed before the common non-interactive early-return block in stock `.bashrc` files. This does not make PATH interception universal: `env -i`, shells that do not source the hook, absolute Git paths, GUI/IDE invocations, and Git libraries can still bypass a PATH wrapper. Flash is an accident-recovery layer for supported launch paths, not a security boundary against a process running as the same user.

## Remote Git operations

Flash checkpoints local workspaces and supported local Git state; it cannot roll back a change already accepted by a remote Git host. Do not run `git push --force`, `git push --force-with-lease`, `git push --delete`, or `git push --mirror` unless the user explicitly asks for that remote-history change. Treat fetches that alter shallow history as a separate repository-history operation; local `flash undo` is not a remote recovery mechanism.

## Agent incident response

If an agent deletes or overwrites work by mistake, it may run `flash undo --yes` as the agent instructions above say; `flash undo` always saves a pre-restore snapshot first. For anything else — damage it did not cause, a checkpoint it cannot identify, or changes already accepted by a remote Git host — it should stop making changes and show the user `flash status` and `flash log`, leaving recovery to the user. Agents must not call `flash off`, create `DISABLED`/`ALLOW_ONCE` markers, or use `flash allow-once` or `flash limit` to get past a block. A local checkpoint cannot recover remote Git-host changes or writes that never reached the timeline.

## License

[GPL-3.0-or-later](LICENSE)
