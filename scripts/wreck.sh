#!/usr/bin/env bash
set -euo pipefail

if [ "${FLASH_WRECK_DISPOSABLE:-}" != "1" ]; then
  echo "Refusing to run wreck tests outside a disposable container or VM." >&2
  echo "Set FLASH_WRECK_DISPOSABLE=1 inside that disposable environment." >&2
  exit 2
fi

ROOT=$(cd "$(dirname "$0")/.." && pwd)
FLASH_BIN=${FLASH_BIN:-"$ROOT/target/release/flash"}
if [ ! -x "$FLASH_BIN" ]; then
  cargo build --release --manifest-path "$ROOT/Cargo.toml"
fi

TMP=$(mktemp -d "${TMPDIR:-/tmp}/flash-wreck.XXXXXX")
cleanup() { rm -rf "$TMP"; }
trap cleanup EXIT

REPO="$TMP/repo"
FLASH_HOME_DIR="$TMP/flash-home"
mkdir -p "$REPO" "$FLASH_HOME_DIR/bin"
GIT=$(command -v git)
git -C "$REPO" init -q -b main
git -C "$REPO" config user.email wreck@example.com
git -C "$REPO" config user.name FlashWreck
printf 'committed\n' > "$REPO/tracked.txt"
git -C "$REPO" add tracked.txt
git -C "$REPO" commit -q -m initial
printf '%s' "$GIT" > "$FLASH_HOME_DIR/real-git"
ln -s "$FLASH_BIN" "$FLASH_HOME_DIR/bin/git"

export FLASH_HOME="$FLASH_HOME_DIR"
cd "$REPO"
"$FLASH_BIN" on >/dev/null

score=0
total=0

total=$((total + 1))
printf 'uncommitted work\n' > "$REPO/tracked.txt"
"$FLASH_HOME_DIR/bin/git" reset --hard HEAD >/dev/null
"$FLASH_BIN" undo --yes >/dev/null
if [ "$(cat "$REPO/tracked.txt")" = "uncommitted work" ]; then
  score=$((score + 1))
fi

total=$((total + 1))
printf 'plain script work\n' > "$REPO/plain.txt"
checkpoint=$("$FLASH_BIN" checkpoint | awk '{print $3}')
rm "$REPO/plain.txt"
"$FLASH_BIN" restore "$checkpoint" --to "$TMP/restored" >/dev/null
if [ -f "$TMP/restored/plain.txt" ]; then
  score=$((score + 1))
fi

echo "recovery score: $score/$total"
