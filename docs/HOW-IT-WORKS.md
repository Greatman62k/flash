# How Flash works

This page was moved out of the main README without changes to its content, so the README can stay short.

## How it works

1. **Guard.** A `git` wrapper on your PATH recognises risky commands, aliases included, and takes a
   checkpoint before handing them to the real Git. Unknown or external `git-*` helpers are checkpointed
   too.
2. **Timeline.** A background service saves files as they change, so work deleted by `rm` or a script
   can be recovered from the last saved version.
3. **Vault.** Snapshots live outside your project. Files are stored by their BLAKE3 hash, so identical
   content is stored once, and cloned instead of copied where the filesystem supports it.
4. **Restore.** Saved objects are verified before anything is written.

## Where the data is stored

Flash keeps its data locally in the **Flash home**. A successful `flash setup` prints its exact
`flash home:` path. `flash status` prints that path and the current project's `vault:` path; JSON
status exposes them as `flash_home` and `vault`. A project vault lives under
`<flash home>/projects/<project-id>/`. Its internal object store is managed by Flash—do not edit or
remove files inside it manually. Use `flash log` to inspect snapshots and
`flash restore <id> --to <empty-directory>` to get a normal file-tree copy. After setup, the
registered home is authoritative; setting `FLASH_HOME` in a later shell does not redirect Flash.

Flash keeps a rolling 7-day history and runs garbage collection automatically in the background daemon. The daemon also always keeps the 100 newest snapshots and every snapshot from the seven most recent distinct UTC days that have saves, counted in snapshot order. These floors do not depend on the current clock, so a forward clock jump cannot empty recent history; an idle project still keeps its last active days. A snapshot made under a wrong date can count as one of those days. Flash also retains the latest snapshot, the latest Guard snapshot, and the parent-chain snapshots between them because `flash undo` locates its recovery point by walking that chain. This safety chain can therefore be older than 7 days. Below 2 GiB of free disk space, Flash stops saving and blocks guarded commands. `flash undo` and `flash restore` work down to 256 MiB: they save the current state first, and refuse if they cannot. An undo in a linked worktree takes two such copies, one after the other. If the first uses up the room the second needs, the undo stops half done and says so: free space and run `flash undo --force` to finish. A vault can also be given a size limit with `flash limit SIZE` (for example `flash limit 20GiB`; a whole number of bytes, or a number with `KiB`, `MiB`, `GiB` or `TiB`, all powers of 1024). `flash limit` alone shows the limit and `flash limit --remove` removes it. The limit is the file `MAX_BYTES` in that project's vault directory, which can still be written by hand as one decimal number of bytes. While the vault is at or over that size Flash stops saving and blocks guarded commands, and `flash status` does not say `protected`; it never deletes history to make room. The size is checked before a checkpoint, so one checkpoint can take the vault past the limit. The save in front of a command is checked again once it is stored: if it took the vault to the limit, the save is kept and the command does not run. A `MAX_BYTES` that is not a whole number above zero also blocks, rather than being ignored. There is no limit unless you set one. Setting a first limit or a lower one needs no confirmation, but an agent may not set any limit, since a small one blocks every guarded command. Raising or removing a limit, or replacing one that cannot be read, lifts a block, so it needs a person at a terminal, like `flash allow-once`, and is written to `events.log` first. A sparse file (a VM disk image or a preallocated database, say) is read back as zeros for its holes, so Flash would save it at its full length. A checkpoint that meets a file with 1 GiB or more of holes (as the filesystem reports them) whose content the vault does not already hold is refused instead, naming the file, and guarded commands are blocked until the file is moved out of the project or shrunk, or `flash allow-once` runs one command without a checkpoint. Smaller sparse files are saved as before. The check runs when a file is first saved or has changed. A large sparse file that an earlier version already saved stays unblocked while it is unchanged, and also if Flash's stat cache for the project is lost: Flash then reads the file once to hash it (reading holes writes nothing to the vault) and accepts it only if the vault already holds that exact content, since that takes no new space. That read is skipped when no stored blob has the file's length, so a sparse file that is new to the vault is refused without being read; on a file of tens of gigabytes the read takes as long as hashing that many bytes. There is no setting to exclude a file from checkpoints. On a platform or filesystem with no hole map the check does nothing.
