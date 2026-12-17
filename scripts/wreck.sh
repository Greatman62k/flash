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
on_output=$("$FLASH_BIN" on 2>&1) || {
  case "$on_output" in
    *"baseline saved; watcher not active"*) ;;
    *) printf '%s\n' "$on_output" >&2; exit 1 ;;
  esac
}

score=0
total=0

record() {
  total=$((total + 1))
  if [ "$1" = "1" ]; then
    score=$((score + 1))
    echo "PASS $2"
  else
    echo "FAIL $2"
  fi
}

# Guarded reset --hard
printf 'uncommitted work\n' > "$REPO/tracked.txt"
"$FLASH_HOME_DIR/bin/git" reset --hard HEAD >/dev/null
"$FLASH_BIN" undo --yes >/dev/null
if [ "$(cat "$REPO/tracked.txt")" = "uncommitted work" ]; then record 1 reset-hard; else record 0 reset-hard; fi

# Guarded clean -fdx
printf 'untracked work\n' > "$REPO/untracked.txt"
"$FLASH_HOME_DIR/bin/git" clean -fdx >/dev/null
"$FLASH_BIN" undo --yes >/dev/null
if [ "$(cat "$REPO/untracked.txt" 2>/dev/null || true)" = "untracked work" ]; then record 1 clean-fdx; else record 0 clean-fdx; fi

# Guarded checkout -- .
printf 'checkout work\n' > "$REPO/tracked.txt"
"$FLASH_HOME_DIR/bin/git" checkout -- . >/dev/null
"$FLASH_BIN" undo --yes >/dev/null
if [ "$(cat "$REPO/tracked.txt")" = "checkout work" ]; then record 1 checkout-dot; else record 0 checkout-dot; fi

# Guarded restore .
printf 'restore work\n' > "$REPO/tracked.txt"
"$FLASH_HOME_DIR/bin/git" restore . >/dev/null
"$FLASH_BIN" undo --yes >/dev/null
if [ "$(cat "$REPO/tracked.txt")" = "restore work" ]; then record 1 restore-dot; else record 0 restore-dot; fi

# Guarded branch -D
"$GIT" -C "$REPO" checkout -q -b victim
printf 'victim work\n' > "$REPO/victim.txt"
"$GIT" -C "$REPO" add victim.txt
"$GIT" -C "$REPO" commit -q -m victim
"$GIT" -C "$REPO" checkout -q main
"$FLASH_HOME_DIR/bin/git" branch -D victim >/dev/null
"$FLASH_BIN" undo --yes >/dev/null
if "$GIT" -C "$REPO" rev-parse --verify -q refs/heads/victim >/dev/null; then record 1 branch-delete; else record 0 branch-delete; fi

# Plain script deletion recovered by restore
printf 'plain script work\n' > "$REPO/plain.txt"
checkpoint=$("$FLASH_BIN" checkpoint | awk '{print $3}')
rm "$REPO/plain.txt"
"$FLASH_BIN" restore "$checkpoint" --to "$TMP/restored-plain" >/dev/null
if [ "$(cat "$TMP/restored-plain/plain.txt" 2>/dev/null || true)" = "plain script work" ]; then record 1 plain-delete; else record 0 plain-delete; fi

# Nested folder creation recovered by restore
mkdir -p "$REPO/nested/a/b"
printf 'nested work\n' > "$REPO/nested/a/b/deep.txt"
checkpoint=$("$FLASH_BIN" checkpoint | awk '{print $3}')
rm "$REPO/nested/a/b/deep.txt"
rmdir "$REPO/nested/a/b" "$REPO/nested/a" "$REPO/nested"
"$FLASH_BIN" restore "$checkpoint" --to "$TMP/restored-nested" >/dev/null
if [ "$(cat "$TMP/restored-nested/nested/a/b/deep.txt" 2>/dev/null || true)" = "nested work" ]; then record 1 nested-create; else record 0 nested-create; fi

echo "recovery score: $score/$total"
if [ "$score" -ne "$total" ]; then
  exit 1
fi
