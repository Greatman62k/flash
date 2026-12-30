# Recovering your work

This page was moved out of the main README without changes to its content, so the README can stay short.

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

## A plain delete or script change

For a plain `rm` or a script that deletes a file, use the file history and restore only that path:

```sh
flash log path/to/file
flash restore <id> path/to/file
```

Choose a snapshot from before the deletion. `flash undo` reverses the last guarded Git command, so using it
for a plain deletion can roll back later commits and edits along with that command's checkpoint.

If you do not know which files changed, compare a snapshot with the current project:

```sh
flash changes --since <id-or-time>
```

The command reports deleted paths, possible moves inferred from matching file content, removed text lines, and
files it could not compare line by line. It is read-only. `--lines` prints the removed text, which may contain
secrets; `--json` prints one object per reported path. Use the snapshot ID in the output with
`flash restore <id> <path>` to restore only a path. It does not restore files by itself.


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

## The `.git` folder was deleted

Run `flash status`. When `.git` is missing and Flash has a copy, it prints the command:

```sh
flash restore <id> .git
```

Then run `git fsck` and `git log`. If the copy was caught part-way through the damage, pick an
earlier snapshot from `flash log .git`. If you have already run `git init` again, `flash status`
stays quiet; take the ID from `flash log .git`.
