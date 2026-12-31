# Limits and boundaries

This page was moved out of the main README without changes to its content, so the README can stay short.

## Limits

- Calling `/usr/bin/git` or using a Git library skips the Git wrapper. `flash setup` installs agent pre-command hooks for supported coding agents that catch shell commands (including absolute `/usr/bin/git`) before they run; `flash run -- <agent>` and `sudo flash setup --system` cover PATH-based Git in clean environments. Hooks never cover library calls (libgit2), agents with hooks disabled, an agent that ignores a block, or unsupported agents.
- Non-interactive `bash -c` and `sh -c` from a clean environment bypass the wrapper unless `BASH_ENV`/`PATH` is inherited, a system wrapper exists, or the command runs under `flash run`. Bash does not read startup files for `bash -c`; `sh` (dash on Ubuntu) ignores `BASH_ENV` entirely, so it is protected only when `PATH` is inherited. Set `BASH_ENV` to the `env.sh` printed by `flash setup` in the parent environment: on Linux usually `~/.local/share/flash/env.sh`, on macOS usually `$HOME/Library/Application Support/flash/env.sh`, or `$FLASH_HOME/env.sh` when `FLASH_HOME` is set. `flash doctor` reports each shell invocation mode separately.
- The background service notifies you once when a shell file loses Flash's hook block, or the block inside it is changed. It only warns: it does not put the block back or block anything, and it says nothing while it is not running (it checks again when it starts).
- The background service stops itself when its main loop or a project watcher finishes no file, directory or loop
  turn for 10 minutes, and systemd or launchd starts it again. All projects are then scanned again, and a project
  that hangs every time (a dead network mount, say) restarts the service every 10 minutes. With `--no-service`
  nothing restarts it. Until it beats again, guarded Git commands, agent hooks and `flash run` warn; Claude Code
  shows the hook's warning, and whether other agents show a hook's stderr has not been checked. The service has
  other threads (garbage collection, tracked-file lookup) that are not watched themselves. A process that stops the
  service on purpose is not prevented from doing so.
- A write through a memory mapping can leave a file's timestamps unchanged. On Linux, when the project is on ext2,
  ext3, ext4, XFS or Btrfs, each full checkpoint first calls `syncfs`, so it waits for all unwritten data on that
  filesystem. Nothing else is trusted by timestamp: every checkpoint hashes again every file on any other filesystem
  (tmpfs, ramfs, overlay as used by containers, ZFS, network and FUSE filesystems), every file on a separate
  filesystem or Btrfs subvolume inside the project, and every file on macOS, where this has not been tested. That is
  slower on large projects. While the background service cannot watch a project and scans it instead (every 5
  seconds), each scan of a trusted filesystem calls `syncfs` too. A timeline save made while a file is still mapped
  can hold older bytes.
- A write through a hard link outside the project raises no event on the project's directories. On Linux the watcher
  also watches each file that has more than one link (outside skipped directories), so such a write is recorded. It
  can still wait for the next periodic full scan if the first outside link was made after the
  watcher saw the file, and a write through a mapping is only seen once the file is closed and unmapped. Checkpoints
  taken before risky Git commands scan every file and do include it. The periodic scan waits 100 times as long as the
  last one took, but at least 30 seconds and at most 10 minutes. A file overwritten or deleted again before that scan
  loses the version in between. The same
  wait applies to hard-linked files past the first 4,096 in a project, or when no inotify watches are left. Git objects are not watched: Git does not rewrite them.
- A file written continuously (for example a dev-server log) can make a guarded command block, and can make a timeline save fail until writes stop: the checkpoint retries when the workspace changes while it is being saved, and if writes do not stop it fails (the Git command does not run; `flash status` reports the watcher degraded).
- On filesystems without cloning (for example ext4), the first snapshot is a full copy and uses about the project's size in disk space.
- `flash status` warns when the repository's HEAD reflog shows a file-changing Git operation (`reset`, `checkout`, `rebase`, `merge`, `pull`, `cherry-pick`, `revert`, `am`) with no Guard checkpoint before it, because that suggests Git ran outside the wrapper. It only considers operations after the oldest snapshot in the vault, so pre-enrolment history is ignored. It is best effort and read-only: it cannot see operations that leave no reflog entry (`git checkout -- <file>`, `git restore`, `git clean`), and it matches a reflog entry to a Guard checkpoint by time and command label, so an unusual sequence, or an operation in the same second as the oldest snapshot, can miss or misattribute one. The warning appears in the text output and in the `warnings` array of `flash status --json`.
- `rm` and scripts: under `flash run`, `rm` and `mv` resolve to shims that take a Guard checkpoint for each affected enrolled workspace before the real command runs, including absolute target paths from an external working directory, a symlink operand that ends in `/` (which the kernel follows into the workspace), and GNU long-option abbreviations such as `mv --target-dir=DIR`. An `mv` option Flash cannot identify checkpoints every enrolled workspace. If a durable enrolment record exists but its vault has vanished or lost its `WORKSPACE` marker, the shim fails closed for affected targets instead of silently omitting that project; run `flash on` there to recreate it (earlier history may be lost). Outside `flash run`, or when a script calls `/bin/rm` directly or uses a non-shell API, they are covered by the timeline only: you get the last saved version. `undo` restores enrolled workspace contents; it does not reverse side effects on paths outside that workspace when a move crosses the boundary.
- A renamed project keeps its history. The background service follows a new name in the same parent folder. A move
  elsewhere on the same filesystem is noticed when a `flash` command, guarded Git command or `rm`/`mv` shim acts on the
  project; until then it is not watched, and a new folder used at the old path takes the history. A project moved
  elsewhere is also missed by a shim that deletes a folder more than one level above it.
- After renaming a repository that has linked worktrees, run `git worktree repair`. The undo preview in a worktree can
  still list `.git`; Flash keeps the repaired file.
- If you set a project aside (`mv app app.bak`) and clone it again, the history goes with `app.bak`. Restore from there.
- A copy, including a move to another filesystem, starts fresh. So does a move onto a path that already has a vault, and
  any filesystem that records no creation time. A vault from an earlier version learns its folder once the background
  service or a command has seen it; rename after that.
- `flash run` enrols the repository it starts in; agent hooks enrol at the agent's first hooked tool call: a shell command, or
  a file edit where edits are hooked (see below).
- The first snapshot takes time and disk in proportion to the project, ignored folders included (see `BENCH.md`). Several
  agents give a hook 30 seconds. A hook stopped mid-snapshot may let the command run; the next one tries again. For a
  very large project, run `flash on` before starting the agent.
- With the background service running, `flash on` returns once source is saved and the service then copies the folders
  the timeline skips (`node_modules`, build folders). Until it finishes they are in no snapshot: only a guarded command
  saves them first, and it takes as long as the copy still left. `flash status` says so. A workspace that keeps changing
  (a running build or install) delays the finish. The `on (source only)` snapshot never holds those folders, and
  `restore --exact` to it leaves them alone. Timeline snapshots do not have that protection.
- A save longer than 2 s prints progress on stderr. Some agents hide a hook's stderr when it allows the command, so
  there the wait may still look silent.
- Flash is not a security boundary against its own user. A process running as you can get a terminal for `flash off`,
  create the `DISABLED` marker, delete a vault and its record, stop the daemon or remove agent hooks. The hooks refuse
  the plain commands by reading their text, which a script or another tool gets round.
  `off`, `allow-once`, `uninstall` and setting or removing a size limit are also refused while `CLAUDECODE` is set,
  terminal or not; a process can unset it. They are refused too for anything started by a process that has run a Flash
  hook, however the command was built. A script or program that writes or deletes Flash's files (`agents`, `DISABLED`,
  `MAX_BYTES`) or the agent's settings directly is not stopped. If an editor runs its agent's hooks from the process
  that also starts your terminal, use a terminal outside the editor.
- On Linux that refusal follows a process that detaches (`setsid -f`, a background job that outlives its script). The
  hook lowers the agent's "file locks" resource limit (`ulimit -x` in bash), which the kernel does not use, and
  everything the agent starts from then on inherits it. A process that lowers the limit further is still refused, and
  so are you in a shell where you set it that low yourself. It gets past if the command is handed to something the agent
  did not start (cron, `at`, `systemd-run`, a tmux server already running, `ssh localhost`), if the process was started
  before the agent's first hooked call, or if root raises the limit again. A terminal, tmux server or editor that the
  agent started keeps the mark until it is closed, so `flash off` is refused in it even for you. On macOS there is no
  such limit, and a process that detaches from its parents gets away.
- The agent hooks fill in variables set on the same line before looking for a `flash` call, refuse a subcommand they
  cannot read, and do not let an agent set a size limit. A renamed copy of the binary and program code are not seen.
- A single `rm` or `unlink` naming only FIFOs and sockets runs with no checkpoint, since they hold no data and no save
  can succeed while one is there.
- An unreadable or sparse file blocks saves. With no checkpoint, `mv -n FILE NEW_NAME` may move it out of every
  project on the same disk. A locked folder also blocks saves, and only a person can unlock it.
- Under `flash run`, `rm` also copies files that are in no project, as the hooks do, within the same limits. `mv` does
  not.
- A change made and destroyed before it is saved is lost.
- Chained commands get one checkpoint per guarded command. `git reset --hard && git clean -fdx` is
  two commands, so `flash undo` reverses only the last one (`git clean -fdx`); the earlier checkpoint
  is still saved and `flash undo` prints its `flash restore <id>` command. Use `flash undo` for the
  last command and `flash restore` to reach earlier ones. Restoring an earlier checkpoint restores the
  whole workspace to that point, so it recovers everything later chained commands removed.
- Cleanup reads the wall clock. If it jumps forward, the newest 100 snapshots and the last 7 days with
  any saves are still kept; older history can be removed early. Snapshots saved while the date is
  wrong count as a day of their own, so several different wrong dates can push real days out.
- The timeline saves `.git`, so commits survive `rm -rf .git`. Work newer than the last save (normally
  under a second or two) is still lost. If Git keeps writing while a save runs, files are saved without
  it, `.git` stays at its last good copy, and `flash status` reports the watcher degraded until a save
  succeeds; retries can be up to 10 seconds apart. `git gc` rewrites pack files, and each new pack
  takes new space in the vault. Only Git metadata inside the project is covered.
- A whole-project restore of a timeline snapshot writes `.git` only when the repository is missing (or
  has no `HEAD`), so it never moves your branches back. To replace a damaged `.git`, name it:
  `flash restore <id> .git`. With `--exact`, repositories nested inside the project are treated as
  before: their files are not in the set being restored, so they are removed (the pre-restore
  snapshot keeps them).
- Fish is hooked through `~/.config/fish/conf.d/flash.fish`, only when fish's configuration folder exists at setup.
  `XDG_CONFIG_HOME` is followed. A later `PATH` change in `config.fish` or `conf.d` can put another `git`
  first; `flash doctor` probes `fish -c`, `-ic` and `-lc` and reports it.
- The timeline skips `node_modules`, `target` and similar build folders, by name at any depth
  (`packages/app/build/` as well as `build/`); a file that is merely named `build` is kept. Inside
  `build`, `dist` and `target`, files Git tracks are saved, and so are untracked files Git does not
  ignore. The list is refreshed every 10 seconds, so a brand-new file there that is deleted sooner can
  be missed; later edits are saved as usual. Ignored files there are not saved, nor are untracked
  files in a project Git cannot read, or inside a repository nested in one of these folders.
  Tracked files inside skipped folders are still included. Guard checkpoints include them.
  Unix sockets and FIFOs are also skipped (and left untouched by restore) only under Flash's built-in
  excluded directories; elsewhere they remain unsupported and block a checkpoint. The status
  skipped-file count includes these tolerated special files. Large files are not skipped: the
  timeline stores them like any other file. On filesystems without cloning, each new version of a
  large file is a full copy, so a file that changes often can use disk quickly; `flash limit SIZE`
  caps the vault and the 2 GiB free-space floor stops checkpoints before the disk fills.
- With a `flash limit`, the save in front of a command that takes the vault to the limit is kept (`flash log` lists it
  as `not run:`) and the command does not run, so the vault can end up over the limit by the size of that save. This
  covers the Git wrapper, the agent hooks and `rm`/`mv` under `flash run`. It does not cover the copies of files
  outside every project, which are checked only before they are written, or a command run with `flash allow-once`.
- A file that is created and removed within a fraction of a second, outside a guarded command, may never be saved: the background watcher waits briefly for writes to settle before it saves.
- A restore or undo needs 256 MiB free for its safety copy, less than the 2 GiB other checkpoints need. It then writes the files back with no size check in advance: if the disk fills part-way, the restore stops and names the pre-restore snapshot; free space and restore again. A vault size limit (`flash limit`) does not block restores or undo, so their safety copy can take the vault further past it. An undo in a linked worktree can stop half done if space is very tight (see HOW-IT-WORKS).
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
  `rm`, `rebase`, `merge`, `pull`, `cherry-pick`, `revert`, `am`, `apply` and `commit`. `git apply` with
  `--unsafe-paths` or `--build-fake-ancestor` stays blocked, because both can write outside the worktree.
  Everything else that the guard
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
- An agent hook that times out or crashes does not stop the command in every agent; see the table in [AGENT-COMPATIBILITY.md](AGENT-COMPATIBILITY.md). A crash in Flash's own work is refused anyway; the table matters when the whole hook fails. Claude Code blocks it from 2.1.295 on. That also means that if the Flash binary is removed by hand, not with `flash uninstall`, Claude Code blocks every shell command until the hook is taken out of `~/.claude/settings.json`.
- `flash doctor` sees only Claude Code settings in files. It cannot see `--settings`, `--safe-mode`, settings from a server or device management, or a moved `CLAUDE_CONFIG_DIR`.
- A script can delete a project's vault. Nothing stops it and the history does not come back. Flash keeps three notes
  of each project it protects: a record in its data folder, one beside it in `<data folder>-enrolled`, and one inside
  it in `noted`. While any survives, the agent hooks, `flash status`, `log`, `undo` and `restore` say the history is
  lost, and guarded commands are blocked until `flash on`. A script that removes the vaults and all three notes leaves
  no sign: the next command starts a new vault. Deleting the whole data folder and the notes beside it is still seen
  from the bash or zsh start-up line (next point). A project protected before these notes existed gets them at its
  next guarded command.
- While the whole data folder is deleted, the agent hooks allow only reading. `flash setup` sets Flash up again and
  `flash uninstall` removes the hooks. This is seen from the bash or zsh start-up line, so it is not seen with fish.
- An agent line that writes a shell script and runs it gets a warning when Flash cannot inspect the script text before
  it runs. Text spelled out by `echo`, `printf`, `<<<` or a heredoc is read, including when `xargs`, `find -exec` or
  `make` runs the script; the files named by that text are saved first. A script made by a program (`python3 -c ...`),
  or by `cp`, `curl`, `sed -i` and similar tools, is not read on that same line, but Flash warns when it can tell that
  the new script is about to run. The warning does not block the line. Running the script in a later command lets Flash
  read it. Scripts already on disk are read when the line names them to a shell, up to 64 KiB and three levels deep.
  This is a best-effort read: variables are not filled in, and a failed save while reading script contents is a warning.
  A program that changes an existing script without naming it on the line can still leave Flash reading the old text.
- What a shell gets on its input, or through `<(...)`, is read where the line spells it out: `echo`, a plain `printf`,
  `<<<`, a heredoc, and `cat` or `<` of a file. Decoded text (`base64 -d`, `xxd -r`, `uudecode`, `openssl -d`) handed to
  a shell, or decoded into a file that the same line runs, is refused. Anything else, `curl ... | sh` among them, runs
  with a warning: the project is saved first, but what those commands change outside the saved projects may be lost. To
  have them read, save the script to a file, then run it with `sh FILE` in a separate command. A script file is read as
  `sh FILE` is: up to 64 KiB. Claude Code, Codex and VS Code show the warning to the model; other agents get it on
  stderr, which their model may not see. Not covered: other ways to hide text (`gunzip`, `rev`, `tr`, decoding into a
  variable), decoding by a program in another language, `eval "$(...)"` of anything that is not a decoder,
  `source <(command)`, which tools use to set a shell up, and input fed to a shell inside a script file.
- The background service notifies you once when an agent's hook is removed or turned off, by whatever program. It sees
  this only for an agent it has seen with a working hook, and for Claude Code also `disableAllHooks` in a saved
  project's settings. It does not put the hook back, it only tells you afterwards, and it says nothing while it is not
  running (it checks again when it starts).
- While a hook is still saving, the agent's model gets no progress: it reads a hook's answer only when the hook ends.
- Agent hooks save before any shell command that is not on a short list of read-only ones. The limits:
  - Saved: the project the command runs in, one it `cd`s into, and one it names in a path (full, `../`, `~`, `$HOME`,
    a redirect target, a quoted path in `python -c` code). Naming a folder that holds projects Flash already knows
    saves those too. A shell script the line runs by name (`./x.sh`, `bash x.sh`, `. x.sh`) is read the same way, up
    to 64 KiB and three deep. So are the recipes `make` runs (for the targets asked for and what they need, with `-C`,
    `-f` and `include`) and the `package.json` scripts that npm, pnpm, yarn and bun run (with their `pre` and `post`
    scripts). A `chdir` in a Python, Node, Ruby, Perl or PHP program the line runs is followed too; when its folder
    cannot be worked out, the line gets a warning. Jumps by `zoxide`, `z`, `autojump` and `fasd`, and functions and
    aliases in shell start-up files, are followed. Not seen: a `cd` in another task runner (`just`, `task`, `rake`,
    Gradle and the like); in the script of a workspace member (`npm run x -w web`, `pnpm -r`, `yarn workspace`); in a
    `make` `define` block or a suffix rule such as `.c.o`; a function defined and called on one line, one over 30
    lines, or a zsh autoload function (none of these is warned about); a `cd` to a variable set elsewhere (the folder
    is saved if the hook inherits the variable, but what follows is not read from there), or built from pieces. `cd`
    and `pushd` fill in values set on the same line, also after `then` or `do`. When the folder still cannot be told
    (a variable set elsewhere, a command's output) and the line then removes or overwrites something named from that
    folder, the line gets a warning and is not blocked. The line is read, not run, so the last value written counts
    even if the shell would skip it (`false && D=/tmp`). A folder outside any project, and projects Flash does not
    know under a folder named as a whole, get no project snapshot (for the home folder, see below).
  - A path named by a changing line counts even if the line only reads from it (`cp ../other/file .`), so that
    project is saved too, is enrolled if new, and a failed save of it blocks the line. In a large repository named
    this way (Homebrew's, say) the first save can be slow.
  - If the save fails (an unreadable file, a FIFO, a full disk, the vault size limit), every command that is not
    clearly read-only is blocked until it is fixed or the user runs `flash off`. For an unreadable file or a huge sparse
    file that includes the agent's `rm` of it, so the user has to fix it. A FIFO or socket can be removed with `rm`.
  - Each save includes dependencies and build output, so a build that rewrites them makes the vault grow.
  - `flash undo` reverses the last saved command. It steps over ones that changed nothing, within 10 minutes; a
    later command that changed any file, even a cache, is undone first.
  - Git commands are left to the Git guard. A Git command it allows is not saved by this either.
  - While protection is on, the Git guard copies these existing files outside the project to the same stores before
    Git writes them:
    `--output` files of `diff`, `log`, `show` and the like, `archive -o`, `bundle create`, `checkout-index --prefix`,
    and the file a `config --global`, `--system` or `--file` write changes. The limits above apply. `flash undo` does
    not put them back: use `flash home restore <id>`. Not covered: `format-patch -o`, and other commands that write
    outside the project.
  - The command line, cut at 200 characters, is kept in the snapshot's label, including anything secret typed in it.
  - An agent's own file edits are saved first in Claude Code, Codex CLI, Gemini CLI, Qwen Code, OpenCode, GitHub
    Copilot CLI, VS Code, Cursor, Crush, Hermes, Grok, Factory Droid, Antigravity, Kiro and Amp. In every other
    agent they are covered by the timeline only, as are Cursor's Tab completions. An edit that is saved first costs
    the same as a shell command.
- Codex runs no hook for input typed into a running shell (`write_stdin`). `flash setup` therefore sets
  `unified_exec_tty = false` in `~/.codex/config.toml`, and Codex closes each command's input: it can no longer use
  REPLs or answer prompts. `flash uninstall` removes the line. Flash keeps a value you set yourself, and
  `flash doctor` reports when typing is allowed. A `-c` or `--enable` flag given when you start Codex, a trusted
  project's `.codex/config.toml`, or a Codex profile can turn it back on. To pin it, an administrator puts
  `unified_exec_tty = false` under `[features]` in `/etc/codex/requirements.toml`.
- Files that are in no project get no project snapshot. Before a hooked command or edit that may change them, Flash
  copies them and says so in a warning: files in your home folder (loose files, and folders that are not Git
  repositories) to `home-files` in the Flash home, files anywhere else to `outside-files`. `flash home` lists the
  copies of both, `flash home show <id>` their files, and `flash home restore <id>` puts them back. A restore removes
  nothing, and first copies what it overwrites.
  - Copied: what the line, a shell script it runs, or the edit names, patterns and whole folders included. Where a
    program that may write runs in the home folder itself, also the files lying directly in it (not its subfolders).
  - A name the shell fills in (`~/Documents/$name`, `$(cmd)`) counts as any name in the folder spelled before it, so
    every entry it could match is copied, folders whole. The spelled parts narrow it: `$name.txt` copies only the
    `.txt` entries. Not covered this way: a path in a variable the hook does not inherit (one exported in an earlier call, say), and a value holding `/`,
    `..` or spaces that reaches somewhere other than the matched entries. A bare variable directly in your home folder
    or a system folder (`~/$name`, `/tmp/$name`) copies no subfolder.
  - Not copied: a file over 50 MiB; more than 200 MiB or 2,000 files in one call, home and outside together; `.cache`,
    `node_modules` and `.Trash` folders met inside another; and files that cannot be read. The warning names the first
    three left out.
  - So a program that changes a file the line does not name is not covered, apart from the loose files above. In a
    plain folder the warning says so. Files a call creates stay after a restore. Owners and timestamps are not
    restored, and a restore can only write where your user can.
  - Outside the home folder, only what your user could change is named or copied, unless the line uses `sudo`,
    `doas`, `su` or `pkexec` (`/dev`, `/proc` and `/sys` never). It can still name and copy a file that the command
    only reads, such as the source of `cp`, and as root that includes system files. A system or shared folder as a
    whole (`/`, `/etc`, `/tmp`, `/usr`, `/var` and the like, or one holding your home folder) is not copied; the
    warning says so. A program that only runs in an outside folder gets nothing copied there, only the warning.
  - **The copies can hold secrets**, such as `.netrc`, a shell history, or as root `/etc/shadow`, unencrypted with
    owner-only permissions. The newest 100 copies and the last 7 days with copies are kept however old they are, in
    each of the two stores; the background service removes older ones. `flash uninstall --purge` removes them all.
  - A copy that fails blocks the call, as a failed save does, and so does less than 2 GiB of free disk. `flash off`
    is per project and does not turn these copies off.
- VS Code (Local harness): checked against its source and its hook code, not run inside VS Code.
  - Hooks run only in trusted workspaces, with `chat.useHooks` on. `flash doctor` reads the user settings, not
    profiles, workspace settings or organisation policy.
  - The terminal payload does not say which folder the shell is in. For a line that may change files, Flash asks the
    system where each of your VS Code terminal shells is (`/proc` on Linux, `ps` and `lsof` on macOS), so a `cd` you
    type, or one from a sourced script or a jump tool, is seen. It cannot tell the agent's terminal from your others,
    so it saves the project of each. It also keeps every folder the session's lines `cd` to.
  - Also followed: `tmux` and `screen` sessions attached in such a terminal, SSH from it to this machine, and folders
    it mounts into a container. SSH to another machine gets a warning and nothing is saved there. A `tmux` session no
    VS Code terminal is attached to is read only when a line types into it with `send-keys`. A jump tool or start-up
    file function used within the line itself is read as described above. On Linux a terminal is known by
    `TERM_PROGRAM=vscode`, or by VS Code being among its parents where a start-up file replaced that value.
    This lookup was not run against VS Code itself or on a Mac.
  - After a `cd` it cannot work out (`cd "$DIR"`), it warns on later lines that may change files.
  - With no folder open the shell starts in your home folder, which is never a project. Files a line may change
    there are copied as described above.
  - A hook that crashes or exits with anything but 0 or 2 lets the call run. Flash refuses when its own work crashes
    or freezes, and refuses a slow call at 570 s; only the process VS Code itself started being frozen, killed or unable
    to start gets past that.
  - VS Code has deprecated the Local harness and says it will remove it in February 2027.
  - With `COPILOT_HOME` set, Local does not find the hook (`flash doctor` says so).
  - Tools not known to be read-only, MCP tools included, save the folder the call runs in, not other folders their
    arguments name.
- Copilot CLI 1.0.129 has code for a `write_bash` tool, which types into a running shell, but did not offer it in the
  sessions run here. Flash's hook does not match it.
- Crush: the hook sees every tool and saves before each one not known to be read-only, custom and MCP tools included.
  Crush before 1.1.0 has no `--on-error`, so a hook that times out lets the call run, and its sub-agents run no hooks:
  there, only the save made as a sub-agent starts is behind its commands. `flash doctor` reports such a version; after
  upgrading Crush run `flash setup` again. Downgrading below 1.1.0 without running it leaves a line that stops Crush
  from starting. A terminal session is saved for the folder the hook payload names, not one it has since moved to.
- Antigravity: the hook sees every tool and saves before each one not known to be read-only, MCP tools included.
  Not run inside Antigravity itself (see `HOOKS-TESTS.md`). Flash answers `{"decision":"allow"}`, which Antigravity's
  hooks page, as others quote it, defines as leaving the call to the next hook or your permission rules. An older
  wording of that page is reported to say `allow` approves the call by itself; check that yours still asks you. A save covers the folder the call runs in and any file it
  names; with several folders open, a tool that names no file saves only that one. Whether sub-agents run hooks is not
  known. Google's hooks page says a user hook that times out or crashes is ignored, so the call runs. Others report
  that `agy --dangerously-skip-permissions` runs no hooks at all; this was not checked here.
- Kiro: the hook sees every tool and saves before each one not known to be read-only, MCP tools included.
  Not run inside Kiro (see `HOOKS-TESTS.md`). A save covers the folder the call runs in and any file it names. Kiro
  lets the call run when the hook times out, crashes or exits with anything but 2, and third parties report that it
  runs no hooks at all, global ones included, in a workspace you have not trusted. Whether sub-agents run hooks is
  not known.
  - The V2 engine (CLI 2.x, `--v2`, and `--no-interactive` runs on 3.x) reads hooks only from the agent in use.
    `flash setup` adds one to each JSON agent in `~/.kiro/agents`, except where `hooks` is already a list. On V3,
    using a hooked agent may run Flash twice for a call, which only costs time.
  - The built-in default agent has no file to hook. Unless `chat.agentEngine` is saved as `v3`, `flash setup` writes
    a `flash-guard` agent and makes it `chat.defaultAgent`, if you had chosen no default. It has every tool and loads
    `AGENTS.md`, `README.md`, steering files and skills, but it is not Kiro's own agent: anything else the built-in
    one does is not copied. This applies to V3 sessions too until you save V3 as the engine. `flash uninstall` removes
    the agent and the setting; an agent you have edited is kept, without the hook.
  - A project's `.kiro/agents` are hooked by `flash on` in that project (not by the first hooked call). The files are
    usually committed, so the change shows in `git status`; the hook does nothing on a machine with no Flash at the
    same path. Linked files and folders are left alone. Only the project root's `.kiro` is read, and an agent added
    later needs `flash on` again.
  - Still with no hook on V2: a built-in agent you switch to (`/agent swap`, `--agent`), and, as reported in
    [Kiro issue 11729](https://github.com/kirodotdev/Kiro/issues/11729), sub-agents that use the built-in default.
    A default agent you chose that has no JSON file Flash can add to is reported by `flash doctor`, not changed.
  - `flash doctor` reports a default agent with no hook, and, when run inside a project, that project's unhooked
    agents. It cannot tell the CLI from the IDE alone, so an IDE-only user may see the report too.
  - With V3 saved, doctor does not see a run started with `--v2`, a resumed V2 session, an editor that connects
    through `kiro-cli acp` and asks for V2, or a Linux machine too old to run V3. Those still start with no hook if
    the agent has none. Whether V2 runs a hook that Kiro has rewritten into list form is not known.
  - `flash uninstall` takes the hook out of agents in `~/.kiro/agents` and in projects Flash has enrolled, rewritten
    ones too. It leaves the `.json.bak` copies Kiro makes when it rewrites them, so restoring one brings the old hook
    back. In a rewritten agent, `flash setup` and `flash on` update a Flash hook that is already there and add none.
- Amp, through Flash's plugin: it saves before each tool not known to be read-only, MCP and plugin tools included,
  and a Flash process starts for every tool call, reads too. If Flash cannot run, every call is refused.
  - Amp runs no plugin for tools on its own servers (`Task`, `code_exec`, `skill`, MCP servers connected in Amp
    settings), so those are not saved. A sub-agent's own calls on your machine are.
  - MCP and plugin tools save the open project only, not other folders that their arguments name.
  - Not run in a live Amp session (see `HOOKS-TESTS.md`). Cloud orbs run their own plugins and are not set up by
    `flash setup`.
- OpenCode and Amp: Flash's plugin waits up to 600 s for `flash hook`, and the agent does nothing else in that
  process meanwhile. A save longer than 570 s is refused; run `flash on` in that folder first, which has no limit.
  Plugins installed earlier have no limit until you run `flash setup` again (`flash doctor` reports them).
- Factory Droid: saved before `Execute`, `Create`, `Edit` and `ApplyPatch`. Other tools that can write files, MCP
  tools included, run no Flash hook. Whether a sub-agent's own tool calls run the hook was not tested.
- Grok: the hook sees every tool and saves before each one not known to be read-only, MCP tools included. A save
  covers the session's project and any file or path the call names that Flash can read; an MCP tool's arguments are
  not read. Scheduled runs, `workflow` agents, the interactive screen and the Cursor-style tool set were not tested.
- Hermes, through Flash's plugin:
  - Only the default profile in `~/.hermes` is set up. Other profiles and a `HERMES_HOME` elsewhere are not covered,
    and `flash doctor` does not report them.
  - Sessions whose terminal runs elsewhere (Docker, SSH and other remote backends) are not covered or tested.
  - `execute_code` and MCP tools save the session's project only, not other folders that the code or arguments name.
    Tools that `execute_code` calls are each checked like any other.
  - Text typed into a running process saves the session's project. A folder that process moved to on its own, or one
    the text names, is not saved.
  - On the development branch a save longer than 30 s blocks the call; raise `plugins.hook_callback_timeout`. For a
    very large project run `flash on` first.
- An agent is refused when it tries to switch Flash off through a hooked tool. Refused: `flash off`, `allow-once` and
  `uninstall`; writing, moving or deleting a hook file Flash installed, the Flash program or the Flash home; the folder
  around one of them in `rm`, `mv`, `chmod` or `find -delete`; the disable commands of Hermes, Gemini CLI, Qwen Code
  and Codex CLI; and writing a setting that turns hooks off into a project's settings file. Reading stays allowed.
  - **This also refuses some harmless work.** A shell line may not change a file that holds Flash's hook, even for an
    unrelated setting. Some commands that only read one are refused too, such as `python3 -m json.tool` or `tar` on
    the file itself; `cat`, `grep` and `jq` work.
  - Edit tools may change `~/.claude/settings.json`, `~/.gemini/settings.json`, `~/.qwen/settings.json`,
    `~/.factory/settings.json` and `~/.hermes/config.yaml` if the hook settings come out the same: every JSON key that
    says `hook`, and `env`; in Hermes's file also `plugins`. This needs the exact new text, so it works for whole-file
    writes and exact replacements from Claude Code, Gemini CLI, Qwen Code, Factory Droid and Hermes. Patches, empty replacements,
    text that does not match exactly, and other agents' edit tools are refused.
  - Flash looks only after its own hook there. Permissions and other settings are the agent's business. A value the
    agent rejects (a wrong type, say) could make it ignore the whole file, hook included.
  - A `cp` or `rsync` that would lay a folder's files over a hook file is refused, such as copying a saved `.claude`
    folder into the home folder.
  - It reads the text of the call. A script file, a path put together while a command runs, `tar`, `unzip` or
    `ditto` over a hook file, a disable screen inside the agent (`/hooks`) and MCP tools get past it.
  - In VS Code, an edit tool may not write `chat.useHooks` or `chat.hookFilesLocations` into a `settings.json` in
    `.vscode` or a VS Code user folder, whatever the value. The same rule applies to every other hooked agent.
  - On Hermes 0.19.0 a hook that itself fails lets the call run.
- A shell here-document whose text contains `flash off`, `flash uninstall` or a guarded Git command is read as that command, so writing such documentation from a shell can be blocked.

## New worktrees outside the project

`git worktree add` may create a worktree outside the project only at a path that does not exist yet (its parent must
exist) or in an empty folder. A file, a symlink, a folder with anything in it, or a path in Flash's own data folder
stays blocked.

- The checkpoint before it covers the main project. The new worktree has no snapshot until `flash on` is run there or
  a guarded command runs in it, and Flash says so.
- `flash undo` of the `worktree add`, run in the main project, also removes the new branch and Git's record of the
  worktree, including a branch that has since gained commits. It stays the latest guarded command until another one
  runs in the main project. The undo warns about both before it runs. The worktree's files stay. To bring the branch and record back, run
  `flash restore <id> --in-place` with the "pre-restore snapshot" id that the undo printed.
- `git worktree remove` of it needs `flash on` there first, as for any worktree.

## Linked-worktree coverage boundary

Flash can create paired checkpoints for a restricted set of guarded operations in a standard linked worktree when the main repository is protected (the worktree vault is created by `flash on` or by its first guarded command). This is not general support for every Git command in every worktree layout. Commands outside the paired-operation allowlist remain blocked. In particular, `rebase --update-refs` (including configured and abbreviated forms), `GIT_NAMESPACE` or `--namespace`, and recursive submodule updates are refused because the current pair record cannot safely restore sibling refs, namespace context, or nested submodule administration. Direct submodule operations and separate-Git-dir layouts remain fail-closed.

For guarded operations, an explicitly configured `GIT_INDEX_FILE` or `GIT_OBJECT_DIRECTORY` must resolve inside the workspace checkpoint or the linked worktree's own paired Git-admin directory (a relative path is checked both from the current directory and from the worktree's top level, because Git uses either depending on the command). External state paths are refused; a normal workspace snapshot does not cover them.

The Bash setup hook is placed before the common non-interactive early-return block in stock `.bashrc` files. This does not make PATH interception universal: `env -i`, shells that do not source the hook, absolute Git paths, GUI/IDE invocations, and Git libraries can still bypass a PATH wrapper. Flash is an accident-recovery layer for supported launch paths, not a security boundary against a process running as the same user.

## Remote Git operations

Flash checkpoints local workspaces and supported local Git state; it cannot roll back a change already accepted by a remote Git host. Do not run `git push --force`, `git push --force-with-lease`, `git push --delete`, or `git push --mirror` unless the user explicitly asks for that remote-history change. Treat fetches that alter shallow history as a separate repository-history operation; local `flash undo` is not a remote recovery mechanism.
