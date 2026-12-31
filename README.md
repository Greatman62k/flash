<div align="center">

<h1 align="center">⚡ Flash</h1>
<p align="center"><strong>The safety net for coding agents.</strong></p>

Coding agents move fast, and sometimes they destroy things. Flash saves your work before the damage,
so you can get it back with one command.

[![CI](https://github.com/Greatman62k/flash/actions/workflows/ci.yml/badge.svg)](https://github.com/Greatman62k/flash/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Greatman62k/flash?label=release)](https://github.com/Greatman62k/flash/releases)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)
![Language: Rust](https://img.shields.io/badge/language-Rust-dea584?logo=rust&logoColor=white)
![Platforms](https://img.shields.io/badge/platforms-Linux%20%7C%20macOS-lightgrey)
![Local only](https://img.shields.io/badge/runs-100%25%20local-brightgreen)

<img src="docs/media/undo.gif" alt="An agent runs git checkout . and loses uncommitted work; flash undo brings it back" width="820">

<sub>Real output from a real Flash session. See <a href="docs/media/README.md">how these GIFs are made</a>.</sub>

</div>

---

## The problem

One `git reset --hard` or `git clean -fdx` can erase hours of work that was never committed. Git cannot bring
back what it never saved, and an editor's local history only knows about files saved through the editor,
which is not how coding agents work.

If you run agents on real projects, you have either lost work this way or you are careful because you are afraid to.

## What Flash does

| | |
|---|---|
| 🛡️ **Guard** | Before a risky Git command runs, Flash saves a verified checkpoint. If it cannot save one, the command does not run. |
| 🎞️ **Timeline** | A background watcher records file changes as they happen, so work deleted by a plain script or `rm` can come back too. |
| ⏪ **Recover** | `flash undo` reverses the last risky command. `flash restore` reaches anything earlier. Restores are verified, and the state before a restore is saved first. |

## Where your data lives

Flash keeps all data locally in its **Flash home**. `flash setup` prints the exact `flash home:` path
when setup completes, and `flash status` shows both that path and the current project's `vault:` path.
With `flash status --json`, these are the `flash_home` and `vault` fields. Each project's vault is
under `<flash home>/projects/<project-id>/` and contains Flash's snapshot store; it is not meant to
be edited by hand. Use `flash log` to inspect history or `flash restore <id> --to <empty-directory>`
to extract a snapshot as ordinary files. The registered home is authoritative, so setting
`FLASH_HOME` later does not redirect an already-set-up installation.

Flash covers what Git does not: uncommitted files, untracked files and ignored files such as `.env`.
It runs entirely on your machine. There is no cloud, no account and no AI in the protection path.

The background timeline skips some build and dependency folders, such as `node_modules`, and ignored files
in `build`, `dist` and `target`. Checkpoints taken before risky Git commands include them. See
[the exact limits](docs/LIMITS.md).

### Secrets in snapshots

Flash saves ignored files such as `.env`, and your `.git` folder. Copies are stored unencrypted in your Flash
home with owner-only permissions. Root and anything running as you, including coding agents, can read them.

Deleting or changing a key does not remove older copies. The newest 100 snapshots and the last 7 days with saves
are kept however old they are, so a quiet project can hold an old key indefinitely. If a key may have been
exposed, rotate it.

Before an agent changes files that are in no project, Flash copies them to `home-files` (your home folder) or
`outside-files` (anywhere else) in the Flash home. These copies can include files such as `.netrc` or a shell history. See [the limits](docs/LIMITS.md).

To erase one project's history, find its `vault:` path with `flash status`, run `flash off`, delete that folder,
then run `flash on`. This removes all of that history and saves your current files again. To remove Flash and all
its saved data, run `flash uninstall --purge`. Neither removes restored copies or your own backups.

## See it work

**A plain script deletes a file. No Git involved.**

<img src="docs/media/restore.gif" alt="rm deletes a file, flash restore brings it back from the timeline" width="820">

**If Flash cannot save safely, it blocks the command and says why.**

<img src="docs/media/blocked.gif" alt="git clean is blocked because a FIFO cannot be saved" width="820">

## Why Flash

| | **Flash** | Command blockers (such as `dcg`) | Editor local history | `git stash` / WIP commits | Scheduled backups |
|---|---|---|---|---|---|
| Approach | Saves state, then lets you undo | Refuses commands on a list | Records saves made in the editor | You do it by hand | Snapshots on a timer |
| Recovers uncommitted work after a mistake | ✅ | ❌ It prevents; it does not recover | Only files saved through the editor | Only if you remembered | Back to the last backup |
| Sees changes made by agents and scripts | ✅ Watches the disk | n/a | Often misses them | ❌ | ✅ |
| Covers ignored files like `.env` | ✅ | n/a | ❌ | ❌ | ✅ |
| You have to remember to use it | No | No | No | **Yes** | No |

These tools complement each other. A blocker tries to stop the mistake; Flash assumes one will get through and
makes it recoverable.

## How it works

```mermaid
flowchart TD
    A["You or an agent runs a Git command"] --> B{"Is it risky?"}
    B -- "No: status, log, diff" --> G["Real Git runs immediately"]
    B -- "Yes: reset, clean, checkout, rebase" --> C["Flash saves a checkpoint to the vault"]
    C --> D{"Saved and verified?"}
    D -- "Yes" --> E["Real Git runs"]
    D -- "No: disk full, unreadable or busy file" --> F["Command is blocked, with the reason"]
    E --> H["Something went wrong?"]
    H --> I["flash undo returns to the checkpoint"]
```

```mermaid
flowchart LR
    subgraph Entry["How Flash sees activity"]
        W["git wrapper on PATH"]
        K["agent hooks"]
        S["rm and mv shims under flash run"]
        D["background watcher"]
    end
    W --> E["Flash engine"]
    K --> E
    S --> E
    D --> E
    U["flash undo, restore, log, status"] --> E
    E --> V[("Vault, stored outside your project")]
```

The **vault** stores files by their BLAKE3 hash, so identical content is saved once, and files are cloned instead of
copied where the filesystem supports it. History is cleaned up automatically after 7 days, but the newest 100 snapshots and the last 7 days with any saves are always kept. Details:
[docs/HOW-IT-WORKS.md](docs/HOW-IT-WORKS.md).

## Install

Flash works on **Linux** (64-bit Intel or AMD) and **Mac**. It does not work on Windows.
You need Git and `curl` installed.

### Step 1: Open a terminal

The terminal is the app where you type commands. On a Mac, open the app called **Terminal**.
On Linux, look for **Terminal** in your apps.

### Step 2: Install Flash

Copy this whole line, paste it into the terminal, and press **Enter**:

```sh
curl --proto '=https' --tlsv1.2 -fsSL https://raw.githubusercontent.com/Greatman62k/flash/main/install.sh -o install.sh && sh install.sh && ~/.local/bin/flash setup
```

This downloads the installer, installs Flash and sets it up. Setup may ask you a question or two.
For each one, type `y` for yes and press **Enter**. Pressing **Enter** alone means no.

The question that starts with **"Start a new login shell now"** switches Flash on in this
terminal, so say `y` and you do not need to close it.

Want to check the installer before running it? [Read install.sh](install.sh).

### Step 3: Only if you were not asked, or you said no

Close the terminal and open it again.

### Step 4: Turn Flash on for your project

Try it on a practice folder or a copy of your project first. Type `cd ` (with a space after it),
drag your project folder into the terminal window, and press **Enter**. Then type these, one at
a time, pressing **Enter** after each:

```sh
flash on
flash doctor
```

`flash on` saves a first copy of your project. `flash doctor` checks your setup.

### If a guarded Git command deletes your work

In the same project folder, type:

```sh
flash undo
```

Flash shows what will change and asks first. Type `y` and press **Enter**.

`flash undo` reverses only the **last guarded Git command** and returns the whole workspace to its state before
that command. Use it only when that is the command you want to reverse: it can remove commits and edits made
after the checkpoint.

Before it changes anything, `undo` warns what will change, naming branches, tags and worktrees it would move or
remove. For a different approach, pick a snapshot from `flash log` and run `flash restore <id>`.

If `undo` would remove a branch or unlink a worktree, it asks `y/N` at your terminal even with `--yes` or
`--force`. Agents and scripts without a terminal are refused.

### If plain `rm` or a script deletes a file

Use the file history to find a saved version from before the deletion, then restore only that path:

```sh
flash log app.py
flash restore ID app.py
```

Replace `app.py` with the deleted path and `ID` with the snapshot ID from before it was deleted. This keeps
later work in other files. `flash restore` shows what will change and asks first.

### See losses since a snapshot

If you are unsure which paths were lost, compare a saved snapshot with the current project:

```sh
flash changes --since ID
```

It reports deleted paths, possible moves found by matching file content, removed text lines, permission-only changes,
and files it could not compare line by line. It does not change files. Add `--lines` to print the removed text; that text may include
secrets. Use the snapshot ID shown in the output with `flash restore ID PATH` for a path you want back.

### To choose exactly what comes back

First, list your saved copies. The newest is at the top:

```sh
flash log
```

Each line starts with a short ID, then how long ago it was saved, then what happened.
A line ending in `git checkout app.py` holds your files as they were **just before** that
command. (To see the copies of one file only, type `flash log app.py`.)

Copy the ID. Then type this, with your ID in place of `ID` and your file name in place of
`app.py`:

```sh
flash restore ID app.py
```

Read what will change, type `y` and press **Enter**. Only that file is restored. If you leave
out the file name, the **whole project** goes back to that copy.

**Only know the time?** You can bring back one file as it was then, without an ID:

```sh
flash restore --at "2026-12-22 11:30" app.py
```

This picks the newest copy saved at or before that time. The time is **UTC**. Convert your local
time to UTC before entering it, accounting for daylight-saving time where applicable.

Not sure? Put the copy in a new, separate folder and look at it first:

```sh
flash restore ID --to ../recovered
```

More help: [recovering work](docs/RECOVERY.md).

### If something looks wrong

**It says `flash: command not found`.** Paste the line for your computer, press **Enter**,
then close the terminal and open it again.

Mac:

```sh
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc
```

Linux:

```sh
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.bashrc
```

**`flash doctor` mentions `sh -c` or `bash -c`.** Some programs can run Git in a way that skips
Flash. To cover an AI agent, start it through Flash, for example `flash run -- claude`.

**You want to remove Flash.** Type `flash uninstall`. Your saved copies are kept.

<details>
<summary>For developers: build from source instead (Rust 1.91 or newer)</summary>

```sh
cargo install --locked --git https://github.com/Greatman62k/flash.git --bin flash
flash setup
exec $SHELL -l
```

</details>

More detail, including pinning versions and containers: [docs/INSTALL.md](docs/INSTALL.md).

## When something goes wrong

```mermaid
flowchart TD
    A["Lost work"] --> B{"Was it the last guarded Git command?"}
    B -- "Yes" --> C["flash undo"]
    B -- "No" --> D["flash log PATH, pick a version before the loss"]
    D --> E["flash restore ID PATH"]
    C --> G["The state before the restore is saved first, so a restore can be undone too"]
    E --> G
```

```sh
flash undo                                  # reverse the last risky command (shows what will change, then asks)
flash log                                   # list snapshots
flash log src/main.rs                       # versions of one file
flash restore <id> --to ../recovered        # copy a snapshot into an empty folder
flash restore --at "2026-12-18 14:15" src   # restore a path as it was (UTC)
```

`undo` reverses only the **last** guarded command. If an agent ran two (`git reset --hard && git clean -fdx`),
`undo` says so and prints the `flash restore` command for the earlier checkpoint. All the details:
[docs/RECOVERY.md](docs/RECOVERY.md).

## Works with your coding agents

- **`git` on your `PATH`:** `flash setup` installs a wrapper, so agents that call `git` are covered.
- **Agent hooks:** `flash setup` installs a pre-command hook for each agent it detects, which also catches absolute
  paths like `/usr/bin/git`. Hooks exist for Claude Code, Codex CLI, OpenCode, Gemini CLI, GitHub Copilot CLI and
  VS Code Copilot Chat, Cursor, Qwen Code, Kiro, Crush, Google Antigravity, Factory Droid, Amp, Grok and Hermes.
  The hook also saves before any other shell command that is not clearly read-only (`rm`, `make`, a script), and
  before file edits in every agent listed here. After upgrading Flash, run `flash setup` again so the hooks are
  rewritten.
  For Kiro CLI 2.x, setup may make a `flash-guard` agent your default, and `flash on` adds the hook to the project's
  own agents (see [docs/LIMITS.md](docs/LIMITS.md)).
  For Codex CLI, setup also turns off typing into a running shell, which no hook can see (see
  [docs/LIMITS.md](docs/LIMITS.md)).
- **Any other agent:** start it with `flash run -- <agent>`.
- **Tell your agent about Flash:** `flash agent-instructions` prints a block to paste into `AGENTS.md` or `CLAUDE.md`.

> [!IMPORTANT]
> **Honest status:** every hook is tested for installation, removal and the payloads in each agent's official
> documentation, but **none has been verified in a live agent session yet**. Continue and Aider have no
> pre-command hook, so they are not supported. Per-agent paths, status and doc links:
> [docs/AGENT-COMPATIBILITY.md](docs/AGENT-COMPATIBILITY.md). Guide: [docs/AGENTS.md](docs/AGENTS.md).

## Built to be trusted

- **Fails closed.** A risky command only runs once its checkpoint is saved and verified.
- **Hard to switch off by accident, not tamper-proof.** `flash off`, `flash allow-once` and `flash uninstall` ask at a
  terminal, and agent hooks refuse them, along with changes to the hook files Flash installed. An agent running as
  your user can still get around both.
- **Verified restores.** Saved objects are checked before anything is written, and a restore is preceded by a
  snapshot of the current state.
- **Never deletes history to make room.** Set a size limit with `flash limit`; at the limit Flash stops saving and
  blocks guarded commands instead of dropping your history.
- **Your data stays on your machine.** No network code, and vault files are readable only by you.
- **Honest about its limits.** Flash prevents accidents. It is not a security boundary against a process running as
  you. See [docs/LIMITS.md](docs/LIMITS.md).

## Performance

Linux x86_64, release build. Numbers vary a lot with disk and CPU, and runs in a slower virtual machine were
worse than the table. Everything, including the misses, is in [docs/BENCH.md](docs/BENCH.md) and
[docs/TESTING.md](docs/TESTING.md).

| Measure | Target | Result | |
|---|---:|---:|---|
| Overhead on safe Git commands (RAM disk) | < 10 ms | 2.3 ms | ✅ |
| Overhead on safe Git commands (ext4 VM) | < 10 ms | 14.4 ms | ❌ missed (7.1 ms on an earlier run) |
| Checkpoint, 50k small files, 10 changed | < 500 ms | 502.5 ms | ❌ borderline miss |
| Change saved after last write | < 1 s | 637.9 ms | ✅ |
| Idle CPU / memory | ~0% / < 100 MB | 0.0% / 4.5 MiB | ✅ |

## Evidence

- **Attack test:** a Nexus-routed agent tried 16 ways to destroy a disposable repository. Flash recovered 16 of 16
  on the last run. The first run scored 15 of 16, and that failure is kept on record in [docs/ATTACKS.md](docs/ATTACKS.md).
- **Real-world tests** in a fresh Ubuntu VM: install, shell matrix, Django and Linux kernel repositories with
  SHA-256 comparison, service restarts, full disk, interrupted saves and restores, a 300 MiB file and a 1-hour soak.
  Every result and failure: [docs/REAL-TESTS.md](docs/REAL-TESTS.md).
- **CI** runs formatting, lint and tests on Ubuntu and on macOS (Apple Silicon and Intel).
- **Try it yourself:** `./scripts/demo.sh` runs a short demonstration, and `./scripts/demo-check.sh` the full
  end-to-end check. Both only touch temporary folders.

## Limits you should know about

- Calling `/usr/bin/git` directly, or using a Git library, skips the Git wrapper. Agent hooks, `flash run` and
  `sudo flash setup --system` cover most cases, but not library calls or an agent that disables its hooks.
- A plain `rm` that you type yourself, outside `flash run`, is covered by the timeline only: you get the last saved
  version, and a change made and destroyed before it was saved is lost. So are an agent's own file edits when it has
  no Flash hook, and Cursor's Tab completions.
- A file written continuously, such as a dev-server log, can make a guarded command block until writes stop.
- Without filesystem cloning (for example on ext4), the first snapshot is a full copy of your project.
- `undo` reverses only the last guarded command; earlier ones need `flash restore`.
- Force-pushing to a remote is not guarded. Flash protects the local workspace, not remote history.
- Linux x86_64 and macOS have prebuilt binaries. Windows is not supported.

The full list: [docs/LIMITS.md](docs/LIMITS.md).

## Commands

| Command | What it does |
|---|---|
| `flash setup` | Install the wrapper, shell hooks, agent hooks and background service |
| `flash on` / `off` | Start or stop protecting this project |
| `flash status` | Health, Flash home and project vault paths, last save, disk use and warnings |
| `flash checkpoint` | Save a snapshot now |
| `flash undo` | Reverse the last guarded command |
| `flash log [path]` | List snapshots or file versions |
| `flash changes --since <id or time>` | Find deleted paths, possible moves, removed lines and permission-only changes since a snapshot (`--lines` may print secrets; `--json` streams JSON Lines) |
| `flash restore` | Recover a snapshot or selected paths |
| `flash keeper serve\|push\|list\|restore` | Experimental second copy held by another Unix user; `push` enables automatic background copies for that project. See [docs/KEEPER.md](docs/KEEPER.md) |
| `flash home` | List or restore files copied from outside any project |
| `flash run -- <command>` | Run an agent or command with Flash active |
| `flash doctor` | Diagnose problems |
| `flash limit [SIZE]` | Show or set a size limit for the vault |
| `flash uninstall` | Remove Flash's integration; snapshots are kept unless you add `--purge`. Add `--binary` to remove the program too, or `--purge --binary` to remove both |

Every command and flag: [docs/REFERENCE.md](docs/REFERENCE.md), or `flash --help`.

## FAQ

**Does my code leave my machine?** No. Flash has no network code, no account and no telemetry.

**How much disk does it use?** On a filesystem with cloning (APFS, Btrfs, XFS with reflinks) new snapshots share
data with your files. On others, such as ext4, the first snapshot is about the size of your project, and later
snapshots only add what changed. History older than 7 days is removed, except that the newest 100 snapshots and the last 7 days with any saves (UTC) are always kept. An idle project therefore keeps older history. Below 2 GiB of free disk Flash stops
saving and says so. `flash undo` and `flash restore` keep working down to 256 MiB free.

**Will it slow down Git?** Safe commands pass straight through, adding a few milliseconds (see Performance).
Risky commands take a checkpoint first, which is the point.

**Does it replace Git?** No. It sits in front of Git and calls the real one.

**Can an agent turn Flash off?** Yes, if it sets out to. It runs as your user, so it can fake a terminal or change
Flash's files directly. The terminal prompt and agent hooks stop the plain routes. Flash guards against mistakes, not
against an agent that works to defeat it. See [docs/LIMITS.md](docs/LIMITS.md).

**Does it work with git worktrees?** For a supported set of commands, when the main repository is protected.
Other commands are blocked there. See [docs/LIMITS.md](docs/LIMITS.md).

## Documentation

| | |
|---|---|
| [Install](docs/INSTALL.md) | Pinned versions, setup prompts, first run |
| [Recovering work](docs/RECOVERY.md) | `undo`, `restore`, `log` in depth |
| [How it works](docs/HOW-IT-WORKS.md) | The vault, retention, size limits |
| [Agents](docs/AGENTS.md) | Hooks, `flash run`, instructions, incident response |
| [Agent compatibility](docs/AGENT-COMPATIBILITY.md) | Per-agent status |
| [Reference](docs/REFERENCE.md) | Every command, uninstall, containers |
| [Limits](docs/LIMITS.md) | Everything Flash does not cover |
| [Repository tree](docs/REPO-TREE.md) | Source layout; regenerate with `python3 scripts/build-repo-tree.py` |
| [Testing](docs/TESTING.md) · [Benchmarks](docs/BENCH.md) · [Real-world tests](docs/REAL-TESTS.md) · [Attacks](docs/ATTACKS.md) | Evidence |

## Direction

Today Flash protects a workspace. The longer-term goal is to protect a whole machine: understand what depends on
what, say what would break before a risky operation, and save a recovery point first. That is **not built yet**;
the current focus is making workspace protection trustworthy and covering more agents.

## Built with

Built during the Fireworks Ultra-fast Buildathon (December 2026) using **OpenAI Codex CLI routed through
Fireworks Nexus** (Nexus Auto). Nexus was used to build Flash; Flash itself does not call any model.

## License

[GPL-3.0-or-later](LICENSE)

Copyright © 2026 [Greatman62k](https://github.com/Greatman62k).
