#!/usr/bin/env bash
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
TMP=$(mktemp -d "${TMPDIR:-/tmp}/flash-demo.XXXXXX")
DAEMON_PID=""
cleanup() {
  if [ -n "$DAEMON_PID" ]; then
    kill "$DAEMON_PID" 2>/dev/null || true
    wait "$DAEMON_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP"
}
trap cleanup EXIT

say() { printf '\n== %s\n' "$*"; }
step() { printf '   %s\n' "$*"; }
fail() { echo "demo failed: $*" >&2; exit 1; }
SKIPPED=""
skip() { SKIPPED="$SKIPPED [$1]"; printf '   (skipped: %s)\n' "$2"; }

ensure_seam() {
  if [ -n "${SEAM:-}" ] && [ -x "$SEAM" ]; then
    return 0
  fi
  if ! command -v cargo >/dev/null 2>&1 || [ ! -f "$ROOT/Cargo.toml" ]; then
    return 1
  fi
  local target_dir=${CARGO_TARGET_DIR:-"$TMP/seam-target"}
  (cd "$ROOT" && cargo build --locked -q --manifest-path "$ROOT/Cargo.toml" -p flash-cli \
    --features test-seams --target-dir "$target_dir") >/dev/null 2>&1 || return 1
  SEAM="$target_dir/debug/flash"
}

if ! ensure_seam; then
  fail "demo needs cargo to build the test-seam binary so it never touches your real Flash registration"
fi

DEMO_HOME="$TMP/home"
FLASH_HOME_DIR="$TMP/flash-home"
TRUST_DIR="$TMP/trust"
DEMO_BIN="$TMP/bin"
SYSTEM_BIN="$TMP/system-bin"
mkdir -p "$DEMO_HOME" "$FLASH_HOME_DIR" "$TRUST_DIR" "$DEMO_BIN" "$SYSTEM_BIN"
ln -sf "$SEAM" "$DEMO_BIN/flash"
ln -sf "$SEAM" "$SYSTEM_BIN/git"
FLASH_BIN="$DEMO_BIN/flash"

real_path() {
  local path=$1 target
  while [ -L "$path" ]; do
    target=$(readlink "$path") || break
    case "$target" in
      /*) path=$target ;;
      *) path="$(dirname "$path")/$target" ;;
    esac
  done
  printf '%s\n' "$path"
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

export HOME="$DEMO_HOME"
export XDG_CONFIG_HOME="$DEMO_HOME/.config"
export FLASH_HOME="$FLASH_HOME_DIR"
export FLASH_TRUST_DIR="$TRUST_DIR"
export PATH="$DEMO_BIN:$SYSTEM_BIN:/usr/bin:/bin"

say "Install Flash in a temporary home"
FLASH_TEST_TTY=none "$FLASH_BIN" setup --no-service >/dev/null || fail "flash setup --no-service failed"
[ -L "$FLASH_HOME_DIR/bin/git" ] || fail "setup did not install the Git wrapper"
[ -f "$FLASH_HOME_DIR/env.sh" ] || fail "setup did not write env.sh"
[ -L "$FLASH_HOME_DIR/run-bin/rm" ] || fail "setup did not install the run shims"
[ -f "$TRUST_DIR/HOME" ] && [ -f "$TRUST_DIR/SETUP" ] || fail "setup did not register the home"
export PATH="$DEMO_BIN:/usr/bin:/bin"
. "$FLASH_HOME_DIR/env.sh"
export BASH_ENV="$FLASH_HOME_DIR/env.sh"
[ "$(command -v git)" = "$FLASH_HOME_DIR/bin/git" ] || fail "setup wrapper is not first on PATH"
WRAPPER_GIT="$FLASH_HOME_DIR/bin/git"
PATH="$TMP/fakebin:$PATH" "$FLASH_BIN" daemon >"$TMP/daemon.log" 2>&1 &
DAEMON_PID=$!
for _ in $(seq 1 100); do
  [ -f "$FLASH_HOME_DIR/DAEMON" ] && break
  sleep 0.1
done
[ -f "$FLASH_HOME_DIR/DAEMON" ] || fail "daemon did not start"
step "Flash is installed and its background watcher is running."

flash_on() {
  local on_output rc=0
  on_output=$("$FLASH_BIN" on 2>&1) || rc=$?
  if [ "$rc" != 0 ]; then
    printf '%s\n' "$on_output" >&2
    fail "flash on failed"
  fi
  case "$on_output" in
    *"flash: protecting"*) ;;
    *) fail "flash on did not report protection: $on_output" ;;
  esac
}

no_tty() {
  if command -v setsid >/dev/null 2>&1; then
    setsid -w "$@" </dev/null
  elif command -v python3 >/dev/null 2>&1; then
    python3 -c 'import os, sys
if os.fork():
    sys.exit(os.waitstatus_to_exitcode(os.wait()[1]))
os.setsid()
os.execvp(sys.argv[1], sys.argv[1:])' "$@" </dev/null
  else
    return 127
  fi
}

# ---------------------------------------------------------------------------
# 1. A guarded git reset --hard loses work; flash undo brings it back.
# ---------------------------------------------------------------------------
REPO="$TMP/repo"
mkdir -p "$REPO"
"$GIT" -C "$REPO" init -q -b main
"$GIT" -C "$REPO" config user.email demo@example.com
"$GIT" -C "$REPO" config user.name FlashDemo
printf 'committed version\n' > "$REPO/tracked.txt"
"$GIT" -C "$REPO" add tracked.txt
"$GIT" -C "$REPO" commit -q -m initial
cd "$REPO"
flash_on

say "A risky command loses work; flash undo brings it back"
printf 'uncommitted work\n' > "$REPO/tracked.txt"
step "before: tracked.txt = \"$(cat "$REPO/tracked.txt")\""
step "$ git reset --hard"
"$WRAPPER_GIT" reset --hard HEAD >/dev/null 2>&1
[ "$(cat "$REPO/tracked.txt")" = "committed version" ] || fail "reset --hard did not run"
step "after git reset --hard: tracked.txt = \"$(cat "$REPO/tracked.txt")\"  (the uncommitted work is gone)"
step "$ flash undo --yes"
"$FLASH_BIN" undo --yes >/dev/null 2>&1 || fail "flash undo failed"
[ "$(cat "$REPO/tracked.txt")" = "uncommitted work" ] || fail "undo did not restore tracked.txt"
step "after flash undo: tracked.txt = \"$(cat "$REPO/tracked.txt")\"  (recovered)"

# ---------------------------------------------------------------------------
# 2. A file deleted by a plain script is restored from a checkpoint.
# ---------------------------------------------------------------------------
say "A file deleted by a plain script is restored"
printf 'notes I forgot to commit\n' > "$REPO/notes.txt"
checkpoint_id=$("$FLASH_BIN" checkpoint | awk '{print $3}')
[ -n "$checkpoint_id" ] || fail "checkpoint did not print an id"
step "before: notes.txt = \"$(cat "$REPO/notes.txt")\""
step "$ rm notes.txt"
rm "$REPO/notes.txt"
[ ! -e "$REPO/notes.txt" ] || fail "rm did not remove notes.txt"
step "after rm: notes.txt is gone"
step "$ flash restore <checkpoint> --yes"
"$FLASH_BIN" restore "$checkpoint_id" --yes >/dev/null 2>&1 || fail "flash restore failed"
[ "$(cat "$REPO/notes.txt")" = "notes I forgot to commit" ] || fail "restore did not bring notes.txt back"
step "after flash restore: notes.txt = \"$(cat "$REPO/notes.txt")\"  (recovered)"

# ---------------------------------------------------------------------------
# 3. An agent runs two destructive commands; undo names the earlier checkpoint.
# ---------------------------------------------------------------------------
REPO2="$TMP/repo2"
mkdir -p "$REPO2"
"$GIT" -C "$REPO2" init -q -b main
"$GIT" -C "$REPO2" config user.email demo@example.com
"$GIT" -C "$REPO2" config user.name FlashDemo
printf 'committed version\n' > "$REPO2/tracked.txt"
"$GIT" -C "$REPO2" add tracked.txt
"$GIT" -C "$REPO2" commit -q -m initial
cd "$REPO2"
flash_on

say "An agent loses work in two commands; undo restores the last checkpoint and points to the earlier one"
printf 'precious uncommitted work\n' > "$REPO2/tracked.txt"
printf 'scratch file\n' > "$REPO2/scratch.txt"
step "before: tracked.txt = \"$(cat "$REPO2/tracked.txt")\"; scratch.txt = \"$(cat "$REPO2/scratch.txt")\""
step "$ git reset --hard"
"$WRAPPER_GIT" reset --hard HEAD >/dev/null 2>&1
step "$ git clean -fdx"
"$WRAPPER_GIT" clean -fdx >/dev/null 2>&1
[ "$(cat "$REPO2/tracked.txt")" = "committed version" ] || fail "reset --hard did not run"
[ ! -e "$REPO2/scratch.txt" ] || fail "git clean did not remove scratch.txt"
step "after both commands: tracked.txt = \"$(cat "$REPO2/tracked.txt")\"; scratch.txt is gone  (both lost)"
step "flash undo reverses the last checkpoint only; flash restore reaches earlier ones."
step "$ flash undo --yes"
undo_output=$("$FLASH_BIN" undo --yes 2>&1) || fail "flash undo failed"
[ "$(cat "$REPO2/scratch.txt")" = "scratch file" ] || fail "undo did not restore scratch.txt"
[ "$(cat "$REPO2/tracked.txt")" = "committed version" ] || fail "undo should reverse only the last command"
step "after flash undo: scratch.txt = \"$(cat "$REPO2/scratch.txt")\"  (the last checkpoint is reversed)"
step "tracked.txt is still \"$(cat "$REPO2/tracked.txt")\"; Flash says the earlier checkpoint is still saved."
restore_id=$(printf '%s\n' "$undo_output" | grep -o 'flash restore [0-9a-f]\{64\}' | head -n 1 | awk '{print $3}')
[ -n "$restore_id" ] || fail "undo did not print a restore command for the earlier checkpoint"
step "$ flash restore <checkpoint> --yes"
"$FLASH_BIN" restore "$restore_id" --yes >/dev/null 2>&1 || fail "flash restore of the earlier checkpoint failed"
[ "$(cat "$REPO2/tracked.txt")" = "precious uncommitted work" ] || fail "restore did not bring tracked.txt back"
[ "$(cat "$REPO2/scratch.txt")" = "scratch file" ] || fail "restore lost scratch.txt"
step "after flash restore: tracked.txt = \"$(cat "$REPO2/tracked.txt")\"; scratch.txt = \"$(cat "$REPO2/scratch.txt")\"  (both recovered)"

# ---------------------------------------------------------------------------
# 4. An agent cannot switch protection off or approve a bypass.
# ---------------------------------------------------------------------------
say "An agent cannot switch protection off or approve a bypass"
rc=0
refused_off=$(no_tty "$FLASH_BIN" off 2>&1) || rc=$?
if [ "$rc" = 127 ]; then
  skip "no-terminal" "needs setsid or python3 to drop the controlling terminal"
else
  [ "$rc" != 0 ] || fail "flash off worked without a terminal"
  step "$ flash off"
  step "$(printf '%s' "$refused_off" | head -n 1)"
  rc=0
  refused_allow=$(no_tty "$FLASH_BIN" allow-once 2>&1) || rc=$?
  [ "$rc" != 0 ] || fail "flash allow-once worked without a terminal"
  step "$ flash allow-once"
  step "$(printf '%s' "$refused_allow" | head -n 1)"
  status_line=$("$FLASH_BIN" status 2>&1 | head -n 1)
  case "$status_line" in
    "flash: protected"*) ;;
    *) fail "protection did not stay on: $status_line" ;;
  esac
  step "protection stayed on: $status_line"
fi

echo
if [ -n "$SKIPPED" ]; then
  echo "demo passed, skipping:$SKIPPED"
else
  echo "demo passed: every failure above was real, and every rescue was performed by Flash"
fi
