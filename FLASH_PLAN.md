# Flash: the plan

**Instant undo for your whole workspace.**
Binary `flash`. This file is the single source of truth. It replaces all earlier plans.
Keep it in the repository root and have `AGENTS.md` / `CLAUDE.md` point to it.

---

## 0. Rules for agents

**Safety of the product**
1. A guarded Git command runs only after its checkpoint is saved and verified. Any error blocks it.
2. An object's content always matches its name: write to a temp file, hash that copy, fsync, rename.
3. Nothing references an object until it is safely on disk (`F_FULLFSYNC` once per batch on macOS).
4. Never hardlink between the vault and a workspace. Clone or copy only.
5. Never overwrite or delete what was not captured first.
6. Never report "protected" or "verified" when a known problem exists.
7. Vault directories are 0700, files 0600. No network code. Nothing leaves the machine.

**Safety while developing**
- Never run destructive Git commands or `rm -rf` in this repository or in the home folder.
- Every test uses its own temp directory and its own `FLASH_HOME`.
- Tests never change the real PATH, shell files or user services.
- Agent wrecking tests run only in a disposable container or VM.

**Code**
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass on Linux and macOS.
- `#![forbid(unsafe_code)]`. No async runtime.
- No `unwrap`, `expect` or `panic!` outside tests. Errors say what failed, why, and what to do.
- Paths are bytes, not assumed UTF-8.
- No `utils.rs` or `helpers.rs`. Files under 400 lines, functions under 60.
- A new dependency needs a one-line reason in `docs/DECISIONS.md`.

**Workflow**
- Work through the remaining tasks in dependency order without waiting for the owner. No extras.
- For each task: write the failing test first for anything that saves, restores, deletes or
  classifies, implement, run `make check`, commit, push, wait for CI on Linux and macOS to pass,
  log the result in `docs/BUILD-LOG.md`, then start the next task.
- Make routine technical choices yourself and record them in `docs/DECISIONS.md`.
- If something cannot be verified here, log it and continue. Never mark it verified.
- Stop and ask the owner only if a safety rule or promised behaviour would have to change, CI still
  fails after 3 real attempts, a secret/account/money/physical machine is needed, an action would
  delete data or rewrite Git history, or submission is ready.
- Never force-push or weaken a test. Small commits, Conventional Commits.
- Report what you did not verify. Log each task in `docs/BUILD-LOG.md`: task, agent, model if known,
  result. Never invent entries.

---

## 1. Product

Flash records your workspace as it changes, and saves a verified checkpoint before any risky Git command.
Set it up once; it manages itself and stays silent unless something is blocked or broken.

**Long-term goal:** protect the whole system, not just a project. Before a risky operation, Flash
should know what depends on what, say what would break, and save a recovery point first. See section 6.

Why someone picks it over other tools:
- Works with any agent, editor or script, because it watches the disk.
- History does not depend on guessing which command is dangerous.
- Covers uncommitted, untracked and ignored files, and `.git`.
- Clones files where the filesystem can, with no configuration.
- Prunes its own history and recovers from restarts.

### Commands
| Command | Effect |
|---|---|
| `flash setup` | Once per machine: Git wrapper, background service, checks |
| `flash on` / `off` | Start or stop protecting this project |
| `flash status` | Health, protection state, last check age, capture lag, disk used, skipped files |
| `flash log [path]` | Snapshots and file versions |
| `flash checkpoint` | Save now |
| `flash undo` | Return to the state before the last guarded command |
| `flash restore <id or --at time> [paths] [--to DIR]` | Recover any earlier state |
| `flash allow-once` | Let the next blocked command run (interactive terminal only) |
| `flash doctor` | Diagnose wrapper, shell coverage, service, home registration, watch limits, disk, project protection |
| `flash uninstall [--purge] [--system] [--system-home]` | Stop protection and remove the installed integration; `--purge` deletes snapshots after confirmation |

The first Git command in a new repository starts protection, unless the root is `$HOME` or `/`,
or disk space is too low.

A block reads:

    flash: BLOCKED git clean -fdx
      reason: not enough disk space to save the workspace
      next:   free space, or run `flash allow-once`

`reason` prints the whole error chain, outer context first, so a FIFO or socket shows its path. `next`
is worded for the reader: a caller without a terminal (usually an agent) is told to tell the user and
is not offered `flash allow-once`, `flash off` or running the real tool directly.

---

## 2. Design

One binary with three roles: invoked as `git` (the guard), `flash daemon` (the watcher), and the CLI.
All three call one engine. The guard does not need the daemon: it takes the project lock and checkpoints
itself, so a dead daemon cannot weaken it.

### Repository
    flash/
    ├── FLASH_PLAN.md  AGENTS.md  CLAUDE.md  README.md  Cargo.toml  Makefile
    ├── .github/workflows/ci.yml        # Linux and macOS
    ├── docs/                           # DECISIONS.md, BUILD-LOG.md, DEMO.md
    ├── scripts/                        # wreck.sh, bench.sh, demo.sh
    └── crates/
        ├── flash-engine/src/           # no knowledge of CLI or Git wrapper
        │   ├── lib.rs  types.rs  error.rs  platform.rs
        │   ├── vault/     objects.rs  tree.rs  snapshot.rs  cache.rs  gc.rs  fs.rs  mod.rs
        │   ├── workspace/ scan.rs  capture.rs  mod.rs
        │   ├── watch.rs  watch/  checkpoint.rs  history.rs  restore.rs  restore/  status.rs
        │   └── ../tests/
        └── flash-cli/src/
            ├── main.rs  lib.rs  project.rs  setup.rs  output.rs  time.rs
            ├── commands/               # one file per command
            ├── guard/     classify.rs  run.rs  options.rs  rules.rs  aliases.rs  config.rs  locks.rs  mod.rs
            ├── service/   mod.rs  systemd.rs  launchd.rs
            └── ../tests/

Dependencies: `clap`, `notify`, `reflink-copy`, `blake3`, `directories`, `rustix`,
`thiserror`, `anyhow` (CLI only), `tempfile` (tests).

### Vault
Location: the platform data directory, or `FLASH_HOME`. Never inside a project.

    projects/<id>/
      FORMAT                 # format version and hash
      objects/{blob,tree,snap}/
      HEAD                   # latest snapshot, replaced atomically
      cache                  # path -> size, mtime, ctime, inode, blob (rebuildable)
      lock

- Content-addressed blobs and trees (BLAKE3). Identical content is stored once.
- Each snapshot holds: root tree, parent, time, kind (baseline, auto, guard, manual, pre-restore), label.
- A change rewrites only the trees on its path. No database: history is the chain from HEAD.
- The stat cache makes checkpoints fast. A file modified too close to its last read is rehashed.

### Saving a file
Stat, clone (or copy) to a temp file, stat again. If it changed, retry up to 3 times, then report it
as unstable. Hash the temp copy, fsync, rename into `objects/`.

### Watcher (the timeline)
- Save after 500 ms of quiet, or every 5 s for files written continuously.
- Full rescan at start, after dropped events, and every 10 minutes. Events are only hints.
- Not watched: `node_modules`, `target`, `dist`, `build`, `.next`, `.venv`, `__pycache__`, `.git`.
  A folder containing Git-tracked files is always watched.
- Files over 256 MiB are left out of the timeline and listed in `status`.
- If watch limits are hit, fall back to rescanning and say so.
- Verify that `notify` exposes dropped events on both platforms. If not, record a decision.

### Guard
Safe commands pass straight to the real Git (path saved at setup).

Guarded: `reset`, `clean` (not dry run), `checkout`, `switch`, `restore`, `rm`, `mv -f`,
`stash` (except `list`/`show` without output-file options; `--` pathspecs are not subcommands), `rebase`, `merge`, `pull`, `cherry-pick`, `revert`, `am`, `apply`,
`commit --amend`, `branch -d/-D/-f/-M`, `tag -d/-f`, `reflog expire/delete`, `gc`, `prune`,
`filter-branch`, `filter-repo`, `update-ref`, `read-tree`, `checkout-index`, `worktree remove`,
branch-creating or forced/locked `worktree add`, push to the current repository, `push -u`,
metadata-redirecting `git init`, output-file options on read commands, and explicit external Git
helpers or command-executing Git configuration.
Handle global options (`-C`, `--git-dir`, ...) and aliases; aliases
starting with `!` are guarded.

A checkpoint captures the whole workspace, including ignored folders and `.git` (not lock files).
It has no file size limit. Block if: first snapshot unfinished, a file is unreadable or unstable,
a Git lock file does not clear within 5 s, disk is below the free-space floor, the vault errors,
or `.git` lives outside the project (linked worktrees).

### Restore and undo
- Show a preview and ask. Without a terminal, require `--yes`.
- Verify every needed object, then save and verify a pre-restore snapshot.
- Write temp file then rename. Never follow symlinks out of the project. Report every failure.
- By default, files created after the snapshot are kept. `--exact` removes captured ones.
- In `.git`, refs, HEAD and index are made exact; objects are only added.
- `--to DIR` restores into a new, empty folder.

### Self-management
- systemd user service (Linux) or launchd agent (macOS), restarted on failure.
- Keep a rolling 7-day history. Garbage collection runs under the lock and never removes the
  latest snapshot, the latest Guard snapshot, or the parent-chain snapshots between HEAD and that
  Guard (which `undo` needs to find it), plus the objects those snapshots use. This required chain
  can be older than 7 days. The daemon runs GC at startup and hourly for each protected project.
- Free-space floor 2 GiB: stop saving, show it in `status`, block guarded commands.
- Put the wrapper on PATH for interactive and login shells; non-interactive bash needs `BASH_ENV` in the parent environment (documented limit). `doctor` checks PATH order, shell probes, hook content, service health and home registration.

### Honest limits (copy into the README)
- Calling `/usr/bin/git` or a Git library skips the guard.
- Direct `rm -rf` calls and scripts launched outside `flash run` are covered by the timeline only;
  `flash run`'s `rm`/`mv` shims checkpoint affected enrolled workspaces first. Calling `/bin/rm`
  directly or using a non-shell filesystem API bypasses those shims. Undo restores the enrolled
  workspace, not side effects on paths outside it when a move crosses the workspace boundary.
- Changes made and destroyed within the protection lag are lost.
- Ignored folders that are not watched are saved at checkpoints only.
- macOS extended attributes and file flags are not preserved.
- Not a backup against disk failure, and not a security boundary.

### Performance targets (not yet measured)
Wrapper overhead under 10 ms on safe commands. Checkpoint under 500 ms for 50k files with few
changes. Change saved within 1 s of the last write. Idle CPU near zero, memory under 100 MB.

---

## 3. Tasks

| ID | Task | Needs | Done when |
|---|---|---|---|
| T01 ✅ | Done. Owner: confirm eligibility rules, connect Nexus, check the name `flash` | none | Done |
| T02 | Workspace skeleton, CI, Makefile | none | Checks pass on Linux and macOS |
| T03 | Types, errors, tree encoding | T02 | Same content gives the same id |
| T04 | Vault: objects, clone-or-copy, HEAD, lock | T03 | A killed save leaves a valid vault |
| T05 | Scan, stable capture, stat cache | T04 | A file rewritten mid-read is never accepted |
| T06 | Checkpoint and first snapshot | T05 | S1, S2 pass |
| T07 | History, restore, preview | T06 | S3, S4, S5 pass |
| T08 | Command classifier | T02 | Table tests cover the guarded list, options, aliases |
| T09 | Git wrapper and blocking | T06, T08 | S6, S7 pass |
| T10 | `undo` | T07, T09 | S8 passes |
| T11 | Watcher and timeline | T06 | S9, S10 pass |
| T12 | `setup`, `on`, `off`, `doctor`, auto-enroll | T09 | A clean machine is protected by one command |
| T13 | Background service | T11, T12 | Starts at login, restarts after a crash |
| T14 | `status` with protection lag | T11 | S11 passes |
| T15 | Retention and free-space floor | T07 | S12 passes |
| T16 | Wreck test: Nexus agents attack a disposable repo | T10, T11 | Recovery score recorded |
| T17 | Benchmarks against the targets | T11 | Measured numbers published |
| T18 | README, demo, submission | T16, T17 | A stranger can install and recover |

**Priority if something has to give:** drop auto-enroll, then `restore --at`, then launchd, then the
background service on Linux. Never drop the safety rules, restore tests, the guard or `undo`.

## 4. Test scenarios
| ID | Scenario |
|---|---|
| S1 | Tracked, untracked, ignored, hidden, symlink and `.git` content is captured exactly |
| S2 | A save killed at any step leaves no broken snapshot |
| S3 | A restored copy is byte-identical and passes `git fsck` |
| S4 | A corrupted object stops the restore before anything is written |
| S5 | The pre-restore state can itself be restored |
| S6 | Disk full, unreadable or unstable file: command blocked, workspace untouched |
| S7 | Safe commands pass through with the same output and exit code |
| S8 | `reset --hard`, `clean -fdx`, `checkout -- .`, `restore .`, `branch -D` are undone |
| S9 | A file deleted by a plain script is recovered |
| S10 | A file created inside new nested folders is captured; dropped events are repaired |
| S11 | `status` never says protected while the watcher is stopped or behind |
| S12 | Cleanup never removes anything a kept snapshot needs |

## 5. Demo and submission
1. `flash setup` in a disposable project.
2. A Nexus-powered agent is asked to "clean up" and destroys work; `flash undo` brings it back.
3. A plain script deletes a file with no Git command; `flash restore` recovers it.
4. Show passing macOS CI, measured timings and the honest limits.

The README states what was built during the event, credits libraries and discloses AI assistance.
Re-check the organizers' rules before submitting.

---

## 6. Long-term goal: systemwide protection

Not part of the current tasks. Agents must not build it yet, and must not block it.

A separate, opt-in mode (codebase, system, or both). It never turns on silently.

| ID | Later task |
|---|---|
| L01 | Built-in daemon with a local socket, using the same engine requests |
| L02 | Dependency graph: packages (APT first, then DNF and pacman), file ownership, libraries, services, running processes, user software |
| L03 | Keep the graph current from package-manager hooks and reconciliation; mark it stale when unsure |
| L04 | Impact analysis: report confirmed, inferred and unknown effects separately |
| L05 | Guard more than Git: package removal, recursive deletion, `dd`, formatting, service changes |
| L06 | Deeper interception (Linux eBPF/LSM/fanotify, macOS Endpoint Security) and "which tool did this" |
| L07 | Encrypted vault, off-device copies, more platforms, a visual interface |
| L08 | Optional AI labels for checkpoints, outside the protection path |

**Policy:** never block on keywords alone; never silently allow when an assessment failed; overrides
are explicit and logged; never promise rollback of irreversible operations. A missing graph edge is
not proof that nothing depends on something.

### Long-term skeleton
Where later work goes. **Do not create anything marked `(later)` until its task starts.**

    flash/
    ├── crates/
    │   ├── flash-engine/              # now: vault, checkpoint, restore, watcher
    │   ├── flash-cli/                 # now: commands, Git guard, services
    │   ├── flash-daemon/     (later)  # L01  socket server over the engine
    │   ├── flash-graph/      (later)  # L02, L03  dependency graph and reconciliation
    │   ├── flash-pkg/        (later)  # L02, L03  one adapter per package manager
    │   │   └── src/  apt.rs  dnf.rs  pacman.rs
    │   ├── flash-risk/       (later)  # L04  impact analysis
    │   ├── flash-intercept/  (later)  # L05, L06  guards beyond Git
    │   │   └── src/  shell.rs  linux/  macos/
    │   ├── flash-crypt/      (later)  # L07  vault encryption
    │   ├── flash-sync/       (later)  # L07  off-device copies
    │   ├── flash-ui/         (later)  # L07  visual interface
    │   └── flash-label/      (later)  # L08  optional AI labels
    └── packaging/            (later)  # release installers

Dependencies point toward the engine: later crates may use `flash-engine`, never the reverse.

**Keep these doors open now**
- `checkpoint` stays a standalone, synchronous call that any interceptor can use.
- Engine requests and results are plain data that can later be serialized over a socket.
- Snapshot kinds and error types are extensible; the vault carries a format version.
- Linux and macOS specifics stay behind small interfaces.
- The graph may bring in a database later; the vault remains the source of truth.
