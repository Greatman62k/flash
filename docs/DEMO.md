# Demo

## Presentation demo

```sh
./scripts/demo.sh
```

Both demo scripts run Flash the way it is installed and used. They build the CLI
with the `test-seams` feature so they can point `FLASH_TRUST_DIR` at a temporary
directory and never touch your real Flash registration. They create an isolated
`HOME`, `FLASH_HOME` and trust directory, run `flash setup --no-service`, open a
new shell by sourcing the generated `env.sh`, and start a real `flash daemon`.
The real PATH, shell files and user services are not changed, and the temporary
directory is removed on exit.

`scripts/demo.sh` is the short presentation. It prints the actual file contents
before and after each loss and rescue:

1. A guarded `git reset --hard` loses uncommitted work; `flash undo` brings it back.
2. A plain `rm` deletes a file; `flash restore` brings it back.
3. An agent runs `git reset --hard` then `git clean -fdx`; `flash undo` restores
   the last checkpoint only and prints the earlier checkpoint's restore command
   (`flash restore`), and running that command brings the rest back.
4. An agent with no terminal tries `flash off` and `flash allow-once`; both are
   refused and protection stays on.

It uses plain language for viewers ("checkpoint", not internal terms) and does
not print JSON, vault paths, FIFOs or a deliberately failing partial restore.

## Full end-to-end check

```sh
./scripts/demo-check.sh
```

The full check uses fake `notify-send` and `osascript` recorders and covers all
of the following:

1. `flash setup --no-service` installs the Git wrapper, `env.sh`, run shims,
   registration and `SERVICE_SKIPPED`; a new shell resolves `git` to the
   installed wrapper.
2. A guarded `git reset --hard` is undone with `flash undo --yes`.
3. A file deleted by a plain script is recovered with `flash restore <id> --to DIR`.
4. `flash status` reports `flash: protected` and the last snapshot as a UTC time
   with its age, for example `last snapshot: 2026-12-19T10:02:34Z (12s ago)`.
   The time is accepted by `restore --at`.
5. After `git reset --hard` and then `git clean -fdx`, `flash undo` reverses only
   the clean and lists the earlier guarded command with a ready-to-run
   `flash restore <id>`. A second `undo` says "nothing to undo" and repeats that
   command, and running it brings the lost edit back.
6. A guarded command that cannot be checkpointed (a FIFO in the workspace) is
   blocked. The message names the path and the file kind. A caller without a
   terminal, such as an agent, is told to tell the user and is not offered
   `flash allow-once`.
7. `flash off` refuses a caller without a terminal. On a pseudo terminal a
   person can switch protection off; it is logged, announced by the daemon and
   shown on every guarded command. A `DISABLED` marker written by hand, without
   `flash`, is announced too.
8. A redirected `FLASH_HOME` is ignored and logged, and removing the
   registration blocks guarded commands instead of following `FLASH_HOME`.
9. `flash allow-once` refuses a caller without a terminal; on a pseudo terminal
   it logs `allow-once`, notifies the daemon, writes the marker, lets one
   blocked command run, consumes the marker and logs `allow-once-used`.
10. After `flash off` then `flash on`, `flash undo` refuses the older guard
    snapshot unless `--force`; `--force --json` restores it and includes the
    snapshot label, time and age fields.
11. A vanished vault blocks a guarded command and is announced by the daemon;
    `flash on` recreates the vault and warns that the earlier history is lost.
12. A FIFO and socket under `node_modules` are tolerated and left untouched by
    exact in-place restore.
13. A partial restore failure (a directory where the snapshot has a file, with a
    skipped FIFO inside it) reports the pre-restore snapshot and recovery
    command; restoring that snapshot recovers the pre-restore state and the
    original snapshot remains restorable.
14. `git branch -m`, a `git config` write, and a `git worktree add` into a folder
    in use outside the project are guarded or blocked as expected.
15. A linked worktree of a protected repository is protected (`flash status
    --json` exits 0 with `guard_blocked: false`). `git clean -fd` there takes a
    paired checkpoint and `flash undo --yes` restores the file; `git gc
    --prune=now` is blocked with the limitation.
16. `flash setup --no-service --system-home` pins a system home. `flash doctor`
    reports the wrapper, registration, running daemon, `BASH_ENV` and
    `bash -c` as healthy and reports each shell probe honestly (on Linux without
    a system wrapper, `sh -c` resolves the real Git and is reported as a problem).
    `flash run -- sh -c 'command -v git'` resolves the Flash wrapper.
17. `flash run -- rm` and `flash run -- mv` shims checkpoint before removing or
    overwriting a file, and `flash undo` restores it.
18. `flash uninstall` asks on a pseudo terminal, shows its inline steps, removes
    the wrapper, env file, run shims, shell hooks and registration while keeping
    snapshots and unrelated files, and says Flash is still installed;
    `flash uninstall --purge --yes` removes Flash's data but not an unrelated
    file; `flash uninstall --binary` removes a throwaway executable and reports
    `uninstalled`; `flash setup` works again afterwards.

`flash undo` also prints the command it is reversing, with its UTC time and age,
before it restores (checked by the undo tests rather than by these scripts).

Both scripts exit non-zero with `demo failed: ...` if any step does not behave
as described. Scenarios that need a pseudo terminal (`script`) or Python 3 (to
create a Unix socket) are skipped and listed in the final line.

## Manual walkthrough

```sh
cargo build --release
export FLASH_BIN="$PWD/target/release/flash"
```

If you have already run `flash setup` for this user, the guard and CLI follow
the registered home and ignore `FLASH_HOME`; run the manual walkthrough in a
disposable container or as a user without a registration. Prefer
`./scripts/demo.sh` above, which isolates all of this for you.

Create a disposable repository and a temporary Flash home:

```sh
TMP=$(mktemp -d)
REPO="$TMP/repo"
export FLASH_HOME="$TMP/flash-home"
# Use the real Git binary, not the Flash wrapper on PATH.
REAL_GIT=${REAL_GIT:-/usr/bin/git}
mkdir -p "$REPO" "$FLASH_HOME/bin"
"$REAL_GIT" -C "$REPO" init -b main
"$REAL_GIT" -C "$REPO" config user.email demo@example.com
"$REAL_GIT" -C "$REPO" config user.name FlashDemo
printf 'committed\n' > "$REPO/tracked.txt"
"$REAL_GIT" -C "$REPO" add tracked.txt
"$REAL_GIT" -C "$REPO" commit -m initial
printf '%s' "$REAL_GIT" > "$FLASH_HOME/real-git"
ln -s "$FLASH_BIN" "$FLASH_HOME/bin/git"
cd "$REPO"
```

Protect the project and demonstrate undo:

```sh
"$FLASH_BIN" on
printf 'uncommitted work\n' > tracked.txt
"$FLASH_HOME/bin/git" reset --hard HEAD
"$FLASH_BIN" undo --yes
cat tracked.txt   # uncommitted work
```

Demonstrate restore after a plain script deletion:

```sh
printf 'plain script work\n' > plain.txt
CHECKPOINT=$("$FLASH_BIN" checkpoint | awk '{print $3}')
rm plain.txt
"$FLASH_BIN" restore "$CHECKPOINT" --to "$TMP/restored"
cat "$TMP/restored/plain.txt"   # plain script work
```

See the earlier command that `undo` did not reverse (the second scenario of the script, by hand):

```sh
printf 'uncommitted work\n' > tracked.txt
"$FLASH_HOME/bin/git" reset --hard HEAD
"$FLASH_HOME/bin/git" clean -fdx
"$FLASH_BIN" undo --yes     # reverses the clean and prints: flash restore <id>
"$FLASH_BIN" undo --yes     # "nothing to undo", with the same flash restore <id>
"$FLASH_BIN" restore <id> --yes
cat tracked.txt             # uncommitted work
```

Read the last snapshot time:

```sh
"$FLASH_BIN" status         # last snapshot: 2026-12-19T10:02:34Z (12s ago)
```

Without a running `flash daemon` the manual walkthrough reports `guard only`
(exit 4) because guarded Git commands checkpoint synchronously but the
filesystem timeline is not watched.

## Measured timings

See [`BENCH.md`](BENCH.md). The tmpfs wrapper, idle, and change-saved targets were met; the 50k-file checkpoint target was missed by 2.5 ms (borderline). The ext4 VM wrapper target was met on the 2026-12-17 rerun (7.1 ms) and missed on the 2026-12-20 rerun (14.4 ms median, repeats 11.1-17.0 ms); see `docs/REAL-TESTS.md`.
