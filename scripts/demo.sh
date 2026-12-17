#!/usr/bin/env bash
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
FLASH_BIN=${FLASH_BIN:-"$ROOT/target/release/flash"}
if [ ! -x "$FLASH_BIN" ]; then
  cargo build --release --manifest-path "$ROOT/Cargo.toml"
fi

TMP=$(mktemp -d "${TMPDIR:-/tmp}/flash-demo.XXXXXX")
cleanup() { rm -rf "$TMP"; }
trap cleanup EXIT

REPO="$TMP/repo"
FLASH_HOME_DIR="$TMP/flash-home"
mkdir -p "$REPO" "$FLASH_HOME_DIR/bin"
GIT=$(command -v git)
git -C "$REPO" init -q -b main
git -C "$REPO" config user.email demo@example.com
git -C "$REPO" config user.name FlashDemo
printf 'committed\n' > "$REPO/tracked.txt"
git -C "$REPO" add tracked.txt
git -C "$REPO" commit -q -m initial
printf '%s' "$GIT" > "$FLASH_HOME_DIR/real-git"
ln -s "$FLASH_BIN" "$FLASH_HOME_DIR/bin/git"

export FLASH_HOME="$FLASH_HOME_DIR"
cd "$REPO"
on_output=$("$FLASH_BIN" on 2>&1) || {
  case "$on_output" in
    *"baseline saved; watcher not active"*) ;;
    *) printf '%s\n' "$on_output" >&2; exit 1 ;;
  esac
}

printf 'uncommitted work\n' > "$REPO/tracked.txt"
"$FLASH_HOME_DIR/bin/git" reset --hard HEAD >/dev/null
if [ "$(cat "$REPO/tracked.txt")" != "committed" ]; then
  echo "guarded reset did not run as expected" >&2
  exit 1
fi
"$FLASH_BIN" undo --yes >/dev/null
if [ "$(cat "$REPO/tracked.txt")" != "uncommitted work" ]; then
  echo "undo did not restore the uncommitted work" >&2
  exit 1
fi

printf 'plain script work\n' > "$REPO/plain.txt"
checkpoint=$("$FLASH_BIN" checkpoint | awk '{print $3}')
rm "$REPO/plain.txt"
"$FLASH_BIN" restore "$checkpoint" --to "$TMP/restored" >/dev/null
if [ "$(cat "$TMP/restored/plain.txt")" != "plain script work" ]; then
  echo "restore did not recover the deleted file" >&2
  exit 1
fi

echo "demo passed: guarded Git undo and plain-script restore both recovered the workspace"
