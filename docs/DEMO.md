# Demo

## Safe local demo

```sh
./scripts/demo.sh
```

The script uses a temporary repository and a temporary `FLASH_HOME`; it does not change the real PATH, shell files, or user services.

It demonstrates:

1. A guarded `git reset --hard` is undone with `flash undo --yes`.
2. A file deleted by a plain script is recovered with `flash restore <id> --to DIR`.

## Manual walkthrough

```sh
cargo build --release
export FLASH_BIN="$PWD/target/release/flash"
```

Create a disposable repository and a temporary Flash home:

```sh
TMP=$(mktemp -d)
REPO="$TMP/repo"
export FLASH_HOME="$TMP/flash-home"
mkdir -p "$REPO" "$FLASH_HOME/bin"
git -C "$REPO" init -b main
git -C "$REPO" config user.email demo@example.com
git -C "$REPO" config user.name FlashDemo
printf 'committed\n' > "$REPO/tracked.txt"
git -C "$REPO" add tracked.txt
git -C "$REPO" commit -m initial
printf '%s' "$(command -v git)" > "$FLASH_HOME/real-git"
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

## Measured timings

See [`BENCH.md`](BENCH.md). The wrapper and idle targets were met; the 50k-file checkpoint target was missed.
