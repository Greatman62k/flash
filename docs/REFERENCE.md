# Command reference

This page was moved out of the main README without changes to its content, so the README can stay short.

## Commands

| Command | What it does |
|---|---|
| `flash setup` | Install the wrapper, shell hooks, run shims, agent hooks, home registration and background service |
| `flash setup --no-service` | Install the wrapper, hooks, run shims, agent hooks and home registration without a service; run `flash daemon` under a supervisor for timeline capture |
| `flash setup --no-service --system-home` | Also pin the home in `/etc/flash/HOME` for container UIDs without passwd entries (root, Unix only) |
| `flash setup --system` | Install only `/usr/local/bin/git` for fresh non-interactive shells (run with sudo) |
| `flash run -- <command>` | Run an agent or command with the wrapper, run shims, `BASH_ENV` and the registered home active |
| `flash on` / `off` | Start or stop protecting this project |
| `flash status` | Health, Flash home and project vault paths, last check age, capture lag, disk use, skipped files and Git-bypass warnings (`--json` available) |
| `flash daemon` | Run the filesystem timeline watcher in the foreground (normally started by the service or a supervisor); successful guarded Git commands warn when its heartbeat is stale, because ordinary filesystem changes are not being captured |
| `flash checkpoint` | Save a snapshot now |
| `flash undo` | Reverse the last guarded command (`--force` restores a snapshot from before protection was switched off; removing a branch or unlinking a worktree still needs a terminal confirmation) |
| `flash log [path]` | List snapshots or file versions; short ids and ages on a terminal, full ids when piped (`--json` streams JSON Lines) |
| `flash keeper serve\|push\|list\|restore` | Experimental: a separate snapshot copy held by another user, with keeper-managed retention (see `KEEPER.md`) |
| `flash changes --since <id or time>` | Compare a saved snapshot with the current project; report deletions, possible moves, removed lines, permission-only changes and files not compared line by line (`--lines` may print secrets; `--json` streams JSON Lines) |
| `flash restore` | Recover a snapshot or selected paths by full id or a unique start of it, 8 or more characters (`--json` with `--yes` for in-place) |
| `flash home` | List the copies of files that are in no project, in your home folder or outside it |
| `flash home show <id>` | List the files in one copy |
| `flash home restore <id> [path]...` | Put copied files back; asks first (`--yes` skips). Removes nothing, and copies what it overwrites |
| `flash allow-once` | Let one blocked command run without a checkpoint (a person must confirm at the terminal) |
| `flash limit [SIZE]` | Show, set (`flash limit 20GiB`) or remove (`--remove`) the vault size limit; raising or removing one needs a person at the terminal, and an agent may not set one |
| `flash doctor` | Diagnose wrapper, shell probes, agent hooks, service, home registration, disk and project protection (`--json` available) |
| `flash agent-instructions` | Print Markdown instructions to paste into `AGENTS.md` or `CLAUDE.md` |
| `flash hook` | Pre-command hook entry point installed for supported coding agents; checkpoints guarded Git commands before the agent runs them |
| `flash uninstall` | Stop and remove the service, wrapper, shell hooks, run shims, agent hooks and home registration; asks at the terminal; snapshots stay in the Flash home |
| `flash uninstall --purge` | Also delete all Flash snapshots and history (asks at the terminal; `--yes` skips the prompt only with a terminal) |
| `flash uninstall --binary` | Also remove the Flash executable (`cargo uninstall flash-cli` for a Cargo install; otherwise a user-owned file; never system paths). Without `--purge`, the snapshots remain and Flash prints the `rm -rf` command for the Flash home because the `flash` command is gone; `--purge --binary` removes both in one command |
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
[CONTAINERS.md](CONTAINERS.md) for Docker, systemd and supervisor examples.
