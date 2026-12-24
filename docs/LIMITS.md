# Limits and boundaries

This page was moved out of the main README without changes to its content, so the README can stay short.

## Limits

- Calling `/usr/bin/git` or using a Git library skips the Git wrapper. `flash setup` installs agent pre-command hooks for supported coding agents that catch shell commands (including absolute `/usr/bin/git`) before they run; `flash run -- <agent>` and `sudo flash setup --system` cover PATH-based Git in clean environments. Hooks never cover library calls (libgit2), agents with hooks disabled, an agent that ignores a block, or unsupported agents.
- Non-interactive `bash -c` and `sh -c` from a clean environment bypass the wrapper unless `BASH_ENV`/`PATH` is inherited, a system wrapper exists, or the command runs under `flash run`. Bash does not read startup files for `bash -c`; `sh` (dash on Ubuntu) ignores `BASH_ENV` entirely, so it is protected only when `PATH` is inherited. Set `BASH_ENV` to the `env.sh` printed by `flash setup` in the parent environment: on Linux usually `~/.local/share/flash/env.sh`, on macOS usually `$HOME/Library/Application Support/flash/env.sh`, or `$FLASH_HOME/env.sh` when `FLASH_HOME` is set. `flash doctor` reports each shell invocation mode separately.
- The background service notifies you once when a shell file loses Flash's hook block, or the block inside it is changed. It only warns: it does not put the block back or block anything, and it says nothing while it is not running (it checks again when it starts).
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
- `flash run` enrols the repository it starts in; agent hooks enrol at the agent's first shell command. Edits the agent
  makes with its file tools before that are not covered.
- The first snapshot takes time and disk in proportion to the project, ignored folders included (see `BENCH.md`). Several
  agents give a hook 30 seconds. A hook stopped mid-snapshot may let the command run; the next one tries again. For a
  very large project, run `flash on` before starting the agent.
- Flash is not a security boundary against its own user. A process running as you can get a terminal for `flash off`,
  create the `DISABLED` marker, delete a vault and its record, stop the daemon or remove agent hooks. The hooks refuse
  the plain commands by reading their text, which a script or another tool gets round.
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
- A restore or undo needs 256 MiB free for its safety copy, less than the 2 GiB other checkpoints need. It then writes the files back with no size check in advance: if the disk fills part-way, the restore stops and names the pre-restore snapshot; free space and restore again. A vault size limit (`flash limit`) still blocks restores. An undo in a linked worktree can stop half done if space is very tight (see HOW-IT-WORKS).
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

## Linked-worktree coverage boundary

Flash can create paired checkpoints for a restricted set of guarded operations in a standard linked worktree when the main repository is protected (the worktree vault is created by `flash on` or by its first guarded command). This is not general support for every Git command in every worktree layout. Commands outside the paired-operation allowlist remain blocked. In particular, `rebase --update-refs` (including configured and abbreviated forms), `GIT_NAMESPACE` or `--namespace`, and recursive submodule updates are refused because the current pair record cannot safely restore sibling refs, namespace context, or nested submodule administration. Direct submodule operations and separate-Git-dir layouts remain fail-closed.

For guarded operations, an explicitly configured `GIT_INDEX_FILE` or `GIT_OBJECT_DIRECTORY` must resolve inside the workspace checkpoint or the linked worktree's own paired Git-admin directory (a relative path is checked both from the current directory and from the worktree's top level, because Git uses either depending on the command). External state paths are refused; a normal workspace snapshot does not cover them.

The Bash setup hook is placed before the common non-interactive early-return block in stock `.bashrc` files. This does not make PATH interception universal: `env -i`, shells that do not source the hook, absolute Git paths, GUI/IDE invocations, and Git libraries can still bypass a PATH wrapper. Flash is an accident-recovery layer for supported launch paths, not a security boundary against a process running as the same user.

## Remote Git operations

Flash checkpoints local workspaces and supported local Git state; it cannot roll back a change already accepted by a remote Git host. Do not run `git push --force`, `git push --force-with-lease`, `git push --delete`, or `git push --mirror` unless the user explicitly asks for that remote-history change. Treat fetches that alter shallow history as a separate repository-history operation; local `flash undo` is not a remote recovery mechanism.
