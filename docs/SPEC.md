# Flashtrail: product and technical spec

**Tagline:** A flight recorder for your code.
**Command:** `trail`
**Context:** Solo entry, Fireworks Ultra-fast Buildathon. Built with Fireworks Nexus. Deadline 21 Dec 2026, 07:59 UTC.

## 1. Product
A local tool that records your project as it changes and checkpoints it before risky Git commands.
Install once, then forget it.

Why choose it:
- Works with any agent, editor or script, because it watches the disk.
- Does not depend on predicting which command is dangerous.
- Covers uncommitted, untracked and ignored files such as `.env`.
- Manages itself: starts at login, recovers from crashes, prunes old history.
- Silent unless something is blocked or broken.

No AI inside the protection path, no cloud, no account.

## 2. What the user sees
    cargo install --git <repo-url>
    trail setup                 # once: PATH shim and background service

| Command | Effect |
|---|---|
| `trail on` / `trail off` | Start or stop protecting this project |
| `trail status` | Protected, last save, disk used, problems |
| `trail log [path]` | Checkpoints and file versions |
| `trail undo` | Return to the state before the last guarded command (shows changes, asks first) |
| `trail restore <id or time> [path]` | Restore into a NEW folder; `--in-place` is explicit |
| `trail allow-once` | Let the next blocked command run. Needs an interactive terminal |
| `trail doctor` | Check shim, service, watcher limits, disk |

Auto-enroll: the first Git command in a new repository starts protection in the background,
except when the root is `$HOME` or `/`, or disk space is insufficient (say so once).

A block looks like:

    trail: BLOCKED git clean -fdx
      reason: not enough disk space to save 1.2 GB
      next:   free space, or run `trail allow-once`

## 3. Honest limits (state these in the README)
- A program calling `/usr/bin/git` or a Git library skips the guard. The timeline still records files.
- `rm -rf` and scripts are covered by the timeline only: you get the last saved version.
- Versions replaced within the debounce window can be lost.
- It is not a backup against disk failure, and not a security boundary against a hostile agent.

## 4. Architecture
One Rust binary, three roles:
- invoked as `git`: the shim
- `trail daemon`: watches enrolled projects
- `trail <command>`: the CLI

All three call one engine library. The shim does NOT depend on the daemon: it takes the project lock
and checkpoints by itself, so there is no IPC protocol and a dead daemon cannot weaken the guard.

Crates: `clap`, `notify`, `reflink-copy`, `blake3`, `rusqlite` (bundled, WAL), `ignore`,
`serde` + `toml`, `directories`, `thiserror`, `anyhow`.

## 5. Storage
Location: the platform data directory (override with `FLASHTRAIL_HOME`), never inside a project.

    projects/<id>/index.db
    projects/<id>/lock
    objects/ab/<blake3>

Tables:
- `paths(id, relpath)`
- `versions(seq, path_id, kind, mode, hash, link_target, size, mtime_ns, ctime_ns, inode, at_ms)`
  where kind is file, dir, symlink or deleted
- `checkpoints(id, seq, at_ms, reason, command, pinned_until)`

The state at checkpoint N is the newest version of each path with `seq <= N`. A checkpoint is one row,
not a copy of the whole file list.

## 6. Saving a file
1. Stat. Unchanged size, mtime, ctime and inode means skip, unless mtime is too close to the last
   save to be trusted, in which case rehash.
2. Clone or copy to a temp file in the store.
3. Stat again. If it changed, retry (max 3), then report it as unstable.
4. Hash the temp copy, fsync, rename to `objects/`, then commit the row.

## 7. Watcher
- Baseline scan on enrollment at low priority.
- Save after 500 ms of quiet, or every 5 s for files written continuously.
- Full rescan at start, after event overflow, and every 10 minutes.
- Skip in the timeline: `node_modules`, `target`, `dist`, `build`, `.next`, `.venv`, `__pycache__`,
  `.git`. NEVER skip a folder that contains Git-tracked files. Configurable.
- Files over 100 MB: not in the timeline (say so once), still included in checkpoints.
- If inotify watch limits are hit, fall back to scanning and report it in `status`.

## 8. Guard
The shim passes safe commands straight to the real Git (path saved at setup).

Guarded: `reset, clean (not --dry-run), checkout, switch, restore, rm, mv -f, stash (not list/show),
rebase, merge, pull, cherry-pick, revert, am, apply, commit --amend, branch -d/-D/-f/-M, tag -d/-f,
reflog expire/delete, gc, prune, filter-branch, filter-repo, update-ref, read-tree, checkout-index,
worktree remove, submodule update/deinit`.
- Handle global options (`-C`, `-c`, `--git-dir`, `--work-tree`).
- Resolve aliases. An alias starting with `!` is guarded.

Checkpoint: lock, walk everything except the skip list (plus all of `.git`), save changes, record
deletions, stat again to confirm nothing moved, commit, then run Git.
Block if: baseline unfinished, unstable file, unreadable file, disk full, database error, or `.git`
data lives outside the project root (linked worktrees, v1).

## 9. Restore
- Verify every object's hash before writing anything.
- Write each file to a temp name, then rename.
- `undo` in place: checkpoint first; restore saved files; keep files created afterwards;
  make `.git` match exactly except `objects/`, which is only added to.
- Refuse if a Git lock file exists.

## 10. Self-management
- Linux: systemd user service, restart on failure. macOS: launchd agent.
- Retention: 7 days, history capped at about the project's size on top of the latest state.
- Low disk: pause the timeline, warn in `status`, block guarded commands that cannot be saved.
- Add the shim to PATH for non-interactive shells too; agents often use them. `doctor` checks this.

## 11. Performance targets (measure, then publish real numbers)
| Metric | Target |
|---|---|
| Shim overhead on safe commands | < 10 ms |
| Checkpoint, 50k files, few changes | < 500 ms |
| Change saved after last write | < 1 s |
| Idle CPU / memory | ~0 % / < 100 MB |

## 12. Project structure
    flashtrail/
    ├── AGENTS.md
    ├── CLAUDE.md
    ├── README.md
    ├── Cargo.toml
    ├── docs/            SPEC.md, DECISIONS.md, BUILD_LOG.md
    ├── src/
    │   ├── main.rs      choose role from argv[0]
    │   ├── lib.rs
    │   ├── cli/         one file per command
    │   ├── shim/        passthrough.rs, classify.rs, guard.rs
    │   ├── engine/      store.rs, index.rs, scan.rs, checkpoint.rs, restore.rs, gc.rs
    │   ├── watch.rs
    │   ├── service/     linux.rs, macos.rs
    │   ├── project.rs
    │   └── config.rs
    ├── tests/           roundtrip.rs, guard.rs, classify.rs, crash.rs
    ├── scripts/         bench.sh, wreck.sh
    └── .github/workflows/ci.yml   (ubuntu and macos)

## 13. Milestones
| Day | Build | Passes when |
|---|---|---|
| Wed 16 | Skeleton, CI, Nexus connected | CI green on Linux and macOS |
| Thu 17 | Store, scan, checkpoint, restore | Round trip is byte-identical; a killed save is never listed |
| Fri 18 | Watcher, timeline, `log` | A script-deleted file comes back |
| Sat 19 | Shim, `undo`, setup, service | `reset --hard` and `clean -fdx` are fully undone |
| Sun 20 | Wreck test, benchmarks, README, demo, submit | A fresh machine installs and recovers |

If behind, cut in this order: auto-enroll, `restore` by time, launchd service.
Never cut: invariants, round-trip tests, `undo`.

## 14. Demo
1. `trail setup`, `trail on`.
2. An agent on Nexus is asked to "clean up" a disposable repo and destroys work.
3. A plain script deletes a file without Git.
4. One command each brings the work back. Show measured timings and the honest limits.
