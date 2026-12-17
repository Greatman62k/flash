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

real_path() {
  if command -v readlink >/dev/null 2>&1 && readlink -f "$1" >/dev/null 2>&1; then
    readlink -f "$1"
  elif command -v python3 >/dev/null 2>&1; then
    python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$1"
  else
    printf '%s\n' "$1"
  fi
}

resolve_real_git() {
  local flash_real candidate candidate_real target_name dir path_list
  flash_real=$(real_path "$FLASH_BIN")
  if [ -n "${REAL_GIT:-}" ]; then
    candidate_real=$(real_path "$REAL_GIT")
    if [ ! -x "$REAL_GIT" ] || [ "$candidate_real" = "$flash_real" ] || [ "$(basename "$candidate_real")" = "flash" ]; then
      echo "REAL_GIT is not a real Git binary: $REAL_GIT" >&2
      return 1
    fi
    printf '%s\n' "$REAL_GIT"
    return 0
  fi
  path_list=${PATH:-}
  while IFS= read -r -d: dir || [ -n "$dir" ]; do
    [ -n "$dir" ] || dir=.
    candidate="$dir/git"
    [ -x "$candidate" ] || continue
    if [ "$candidate" = "$FLASH_HOME_DIR/bin/git" ]; then
      continue
    fi
    candidate_real=$(real_path "$candidate")
    target_name=$(basename "$candidate_real")
    if [ "$candidate_real" = "$flash_real" ] || [ "$target_name" = "flash" ]; then
      continue
    fi
    printf '%s\n' "$candidate"
    return 0
  done <<< "${path_list}:"
  return 1
}

if ! GIT=$(resolve_real_git); then
  echo "could not find real Git on PATH (excluding the Flash wrapper); set REAL_GIT" >&2
  exit 2
fi
"$GIT" -C "$REPO" init -q -b main
"$GIT" -C "$REPO" config user.email demo@example.com
"$GIT" -C "$REPO" config user.name FlashDemo
printf 'committed\n' > "$REPO/tracked.txt"
"$GIT" -C "$REPO" add tracked.txt
"$GIT" -C "$REPO" commit -q -m initial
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
