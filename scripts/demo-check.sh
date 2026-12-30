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
fail() { echo "demo failed: $*" >&2; exit 1; }
json_has() {
  case "$1" in
    *"$2"*) return 0 ;;
    *) return 1 ;;
  esac
}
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
# A wrapper-named git earlier on PATH proves setup still records the real Git.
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
# Keep service and Git user configuration inside this demo's temporary home.
# The caller may have XDG_CONFIG_HOME pointing at a real user profile.
export XDG_CONFIG_HOME="$DEMO_HOME/.config"
export FLASH_HOME="$FLASH_HOME_DIR"
export FLASH_TRUST_DIR="$TRUST_DIR"
export PATH="$DEMO_BIN:$SYSTEM_BIN:/usr/bin:/bin"

say "Install with flash setup --no-service in an isolated temp home"
FLASH_TEST_TTY=none "$FLASH_BIN" setup --no-service || fail "flash setup --no-service failed"
[ -L "$FLASH_HOME_DIR/bin/git" ] || fail "setup did not install the Git wrapper"
[ -f "$FLASH_HOME_DIR/env.sh" ] || fail "setup did not write env.sh"
[ -L "$FLASH_HOME_DIR/run-bin/rm" ] || fail "setup did not install the run shims"
[ -f "$TRUST_DIR/HOME" ] && [ -f "$TRUST_DIR/SETUP" ] || fail "setup did not register the home"
[ -f "$FLASH_HOME_DIR/SERVICE_SKIPPED" ] || fail "setup --no-service did not record SERVICE_SKIPPED"

# Drop the fake wrapper used to prove setup skips it when finding real Git, then
# open a new shell: load env.sh and verify the installed commands resolve
# through the setup-created wrapper and binary.
export PATH="$DEMO_BIN:/usr/bin:/bin"
[ "$(cat "$FLASH_HOME_DIR/real-git")" = "$GIT" ] ||
  fail "setup did not record the real Git binary"
. "$FLASH_HOME_DIR/env.sh"
export BASH_ENV="$FLASH_HOME_DIR/env.sh"
[ "$(command -v git)" = "$FLASH_HOME_DIR/bin/git" ] || fail "setup wrapper is not first on PATH"
WRAPPER_GIT="$FLASH_HOME_DIR/bin/git"

# A supervisor-like daemon runs for the rest of the demo. Fake notification
# tools record what it would have shown on the desktop.
mkdir -p "$TMP/fakebin"
: > "$TMP/notes.log"
for tool in notify-send osascript; do
  cat > "$TMP/fakebin/$tool" <<EOF
#!/bin/sh
printf '%s\n' "\$*" >> "$TMP/notes.log"
EOF
  chmod +x "$TMP/fakebin/$tool"
done
PATH="$TMP/fakebin:$PATH" "$FLASH_BIN" daemon >"$TMP/daemon.log" 2>&1 &
DAEMON_PID=$!
for _ in $(seq 1 100); do
  [ -f "$FLASH_HOME_DIR/DAEMON" ] && break
  sleep 0.1
done
[ -f "$FLASH_HOME_DIR/DAEMON" ] || fail "daemon did not start"
wait_for_note() {
  local tries
  for tries in $(seq 1 40); do
    if grep -qF "$1" "$TMP/notes.log"; then return 0; fi
    sleep 0.25
  done
  return 1
}

flash_on() {
  local on_output rc=0
  on_output=$("$FLASH_BIN" on 2>&1) || rc=$?
  if [ "$rc" != 0 ]; then
    printf '%s\n' "$on_output" >&2
    fail "flash on failed"
  fi
  case "$on_output" in
    *"flash: protecting"*|*"timeline only"*) ;;
    *) fail "flash on did not report protection: $on_output" ;;
  esac
}

REPO="$TMP/repo"
mkdir -p "$REPO"
"$GIT" -C "$REPO" init -q -b main
"$GIT" -C "$REPO" config user.email demo@example.com
"$GIT" -C "$REPO" config user.name FlashDemo
printf 'committed\n' > "$REPO/tracked.txt"
"$GIT" -C "$REPO" add tracked.txt
"$GIT" -C "$REPO" commit -q -m initial
cd "$REPO"
flash_on

say "A guarded git reset --hard is undone"
printf 'uncommitted work\n' > "$REPO/tracked.txt"
"$WRAPPER_GIT" reset --hard HEAD >/dev/null
if [ "$(cat "$REPO/tracked.txt")" != "committed" ]; then
  echo "guarded reset did not run as expected" >&2
  exit 1
fi
"$FLASH_BIN" undo --yes >/dev/null
if [ "$(cat "$REPO/tracked.txt")" != "uncommitted work" ]; then
  echo "undo did not restore the uncommitted work" >&2
  exit 1
fi

say "A file deleted by a plain script is restored"
printf 'plain script work\n' > "$REPO/plain.txt"
checkpoint=$("$FLASH_BIN" checkpoint | awk '{print $3}')
rm "$REPO/plain.txt"
"$FLASH_BIN" restore "$checkpoint" --to "$TMP/restored" >/dev/null
if [ "$(cat "$TMP/restored/plain.txt")" != "plain script work" ]; then
  echo "restore did not recover the deleted file" >&2
  exit 1
fi

say "status shows the last snapshot as a UTC time that restore --at accepts"
status_output=$("$FLASH_BIN" status 2>&1) || fail "status failed"
case "$status_output" in
  *"flash: protected"*) ;;
  *) fail "status did not report protected: $status_output" ;;
esac
snapshot_line=$(printf '%s\n' "$status_output" | grep 'last snapshot:' || true)
printf '%s\n' "$snapshot_line"
printf '%s\n' "$snapshot_line" |
  grep -Eq 'last snapshot: [0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z \([0-9]+[smhd] ago\)$' ||
  fail "status did not show the last snapshot as a UTC time with an age"

# The next two scenarios use their own repository so the first one cannot affect them.
REPO2="$TMP/repo2"
mkdir -p "$REPO2"
"$GIT" -C "$REPO2" init -q -b main
"$GIT" -C "$REPO2" config user.email demo@example.com
"$GIT" -C "$REPO2" config user.name FlashDemo
printf 'committed\n' > "$REPO2/tracked.txt"
"$GIT" -C "$REPO2" add tracked.txt
"$GIT" -C "$REPO2" commit -q -m initial
cd "$REPO2"
flash_on

say "An agent runs git reset --hard and then git clean -fdx; undo names the earlier command"
printf 'uncommitted work\n' > "$REPO2/tracked.txt"
"$WRAPPER_GIT" reset --hard HEAD >/dev/null
printf 'scratch\n' > "$REPO2/scratch.txt"
"$WRAPPER_GIT" clean -fdx >/dev/null
first_undo=$("$FLASH_BIN" undo --yes 2>&1)
printf '%s\n' "$first_undo"
case "$first_undo" in
  *"earlier guarded command"*) ;;
  *) fail "undo did not mention the earlier guarded command" ;;
esac
[ "$(cat "$REPO2/tracked.txt")" = "committed" ] ||
  fail "undo should reverse only the last guarded command"
restore_command=$(printf '%s\n' "$first_undo" | grep -o 'flash restore [0-9a-f]\{64\}' | head -n 1 || true)
[ -n "$restore_command" ] || fail "undo did not print a flash restore command"
snapshot_id=${restore_command#flash restore }

say "A second undo is not a dead end"
second_undo=$("$FLASH_BIN" undo --yes 2>&1)
printf '%s\n' "$second_undo"
case "$second_undo" in
  *"nothing to undo"*"$restore_command"*) ;;
  *) fail "the second undo did not repeat the restore command" ;;
esac

say "The printed restore command brings the lost edit back"
"$FLASH_BIN" restore "$snapshot_id" --yes >/dev/null
[ "$(cat "$REPO2/tracked.txt")" = "uncommitted work" ] ||
  fail "restore did not bring back the uncommitted work"

say "A blocked command says why, without pointing an agent round Flash"
mkfifo "$REPO2/pipe"
# No terminal on stdin, like an agent: the hint must not offer allow-once.
if blocked=$("$WRAPPER_GIT" clean -fdx </dev/null 2>&1); then
  fail "git clean ran although a FIFO makes the checkpoint impossible"
fi
printf '%s\n' "$blocked"
case "$blocked" in
  *BLOCKED*) ;;
  *) fail "the command was not reported as BLOCKED" ;;
esac
case "$blocked" in
  *"/pipe is a FIFO"*) ;;
  *) fail "the block did not name the FIFO" ;;
esac
case "$blocked" in
  *"tell the user"*) ;;
  *) fail "the block did not tell the caller to ask the user" ;;
esac
case "$blocked" in
  *allow-once*) fail "a caller without a terminal was offered allow-once" ;;
esac
[ -f "$REPO2/tracked.txt" ] || fail "the blocked command changed the workspace"

# ---------------------------------------------------------------------------
# Protection cannot be switched off quietly.
# ---------------------------------------------------------------------------
# Run a command on a pseudo terminal with an answer typed at it: a person at a keyboard.
on_pty() {
  local answer=$1
  shift
  if script --version >/dev/null 2>&1; then
    printf '%s\n' "$answer" | script -qec "$(printf '%q ' "$@")" /dev/null
  else
    printf '%s\n' "$answer" | script -q /dev/null "$@"
  fi
}

# Run a command with no controlling terminal, like an agent started by a service.
# Returns 127 when this machine has neither `setsid` nor `python3` to do that.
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

# The vault of a workspace, found the way an agent would: through its WORKSPACE file.
vault_of() {
  local file
  for file in "$FLASH_HOME_DIR"/projects/*/WORKSPACE; do
    [ -f "$file" ] || continue
    if [ "$(cat "$file")" = "$1" ]; then
      dirname "$file"
      return 0
    fi
  done
  return 1
}

REPO3="$TMP/repo3"
mkdir -p "$REPO3"
"$GIT" -C "$REPO3" init -q -b main
"$GIT" -C "$REPO3" config user.email demo@example.com
"$GIT" -C "$REPO3" config user.name FlashDemo
printf 'committed\n' > "$REPO3/tracked.txt"
"$GIT" -C "$REPO3" add tracked.txt
"$GIT" -C "$REPO3" commit -q -m initial
cd "$REPO3"
flash_on
VAULT3=$(vault_of "$(pwd -P)") || fail "could not find the vault of the third repository"

say "flash off refuses a caller with no terminal, and protection stays on"
printf 'work in progress\n' > "$REPO3/scratch.txt"
rc=0
refused=$(no_tty "$FLASH_BIN" off 2>&1) || rc=$?
if [ "$rc" = 127 ]; then
  skip "no-terminal" "needs setsid or python3 to drop the controlling terminal"
else
  printf '%s\n' "$refused"
  [ "$rc" != 0 ] || fail "flash off worked without a terminal"
  case "$refused" in
    *"needs a person at a terminal"*) ;;
    *) fail "flash off did not say that it needs a person" ;;
  esac
  [ ! -e "$VAULT3/DISABLED" ] || fail "flash off left the project unprotected"
  "$WRAPPER_GIT" clean -fdx >/dev/null
  [ ! -e "$REPO3/scratch.txt" ] || fail "git clean did not run"
  "$FLASH_BIN" undo --yes >/dev/null
  [ -f "$REPO3/scratch.txt" ] || fail "the guard did not checkpoint after the refused off"
fi

say "A person at a terminal can switch protection off; it is logged, announced and shown on every command"
if ! command -v script >/dev/null 2>&1; then
  skip "terminal" "needs the script command to give flash a pseudo terminal"
else
  out=$(on_pty y "$FLASH_BIN" off 2>&1) || fail "flash off failed on a terminal: $out"
  [ -f "$VAULT3/DISABLED" ] || fail "flash off did not switch protection off"
  grep -q "$(printf '\toff\t')" "$FLASH_HOME_DIR/events.log" || fail "events.log has no off line"
  wait_for_note "turned OFF" || fail "the daemon did not announce that protection was turned off"
  for n in 1 2; do
    printf 'x\n' > "$REPO3/off$n.txt"
    out=$("$WRAPPER_GIT" clean -fd 2>&1)
    case "$out" in
      *"protection is OFF"*) ;;
      *) fail "guarded command $n did not say that protection is off" ;;
    esac
  done
  printf '%s\n' "$out"
  flash_on
  sleep 1
fi

say "A marker written by hand, without flash, is announced too"
: > "$VAULT3/DISABLED"
wait_for_note "without the flash command" || fail "the daemon did not announce a hand-written DISABLED marker"
rm -f "$VAULT3/DISABLED"

say "A redirected FLASH_HOME is ignored and logged, and removing the registration does not reopen the hole"
REDIRECT_TRUST="$TMP/redirect-trust"
mkdir -p "$REDIRECT_TRUST" "$TMP/fake-home/projects/$(basename "$VAULT3")"
printf '%s\n' "$FLASH_HOME_DIR" > "$REDIRECT_TRUST/HOME"
printf 'flash setup ran here\n' > "$REDIRECT_TRUST/SETUP"
printf '%s' "$GIT" > "$TMP/fake-home/real-git"
: > "$TMP/fake-home/projects/$(basename "$VAULT3")/DISABLED"
attack() {
  FLASH_TRUST_DIR="$REDIRECT_TRUST" FLASH_HOME="$TMP/fake-home" "$WRAPPER_GIT" clean -fd 2>&1
}
printf 'precious\n' > "$REPO3/precious.txt"
out=$(attack) || fail "the redirected command should still have run"
printf '%s\n' "$out"
case "$out" in
  *"ignoring FLASH_HOME"*) ;;
  *) fail "the guard did not say that it ignored FLASH_HOME" ;;
esac
[ ! -e "$REPO3/precious.txt" ] || fail "git clean did not run"
FLASH_TRUST_DIR="$REDIRECT_TRUST" FLASH_HOME="$TMP/fake-home" "$FLASH_BIN" undo --yes >/dev/null ||
  fail "undo failed"
[ -f "$REPO3/precious.txt" ] || fail "the checkpoint did not land in the registered vault"
[ "$(find "$TMP/fake-home" -type f | wc -l | tr -d ' ')" = 2 ] ||
  fail "the guard wrote into the fake home"
grep -q "$(printf '\thome-mismatch\t')" "$FLASH_HOME_DIR/events.log" ||
  fail "events.log has no home-mismatch line"
wait_for_note "redirected FLASH_HOME" || fail "the daemon did not announce the redirected FLASH_HOME"
rm "$REDIRECT_TRUST/HOME"
printf 'precious\n' > "$REPO3/precious.txt"
if out=$(attack); then
  fail "the guard followed FLASH_HOME after the registration was removed"
fi
printf '%s\n' "$out"
case "$out" in
  *BLOCKED*"registration"*) ;;
  *) fail "the block did not name the missing registration" ;;
esac
[ -f "$REPO3/precious.txt" ] || fail "the blocked command changed the workspace"

# ---------------------------------------------------------------------------
# allow-once: a person at a terminal can let one blocked command run, and the
# approval is logged, announced and consumed.
# ---------------------------------------------------------------------------
REPO4="$TMP/repo4"
mkdir -p "$REPO4"
"$GIT" -C "$REPO4" init -q -b main
"$GIT" -C "$REPO4" config user.email demo@example.com
"$GIT" -C "$REPO4" config user.name FlashDemo
printf 'committed\n' > "$REPO4/tracked.txt"
"$GIT" -C "$REPO4" add tracked.txt
"$GIT" -C "$REPO4" commit -q -m initial
cd "$REPO4"
flash_on
VAULT4=$(vault_of "$(pwd -P)") || fail "could not find the vault of the fourth repository"

say "allow-once needs a person, is logged and announced, and is consumed once"
mkfifo "$REPO4/pipe"
printf 'scratch\n' > "$REPO4/scratch.txt"
rc=0
refused=$(no_tty "$FLASH_BIN" allow-once 2>&1) || rc=$?
if [ "$rc" = 127 ]; then
  skip "no-terminal" "needs setsid or python3 to drop the controlling terminal"
else
  printf '%s\n' "$refused"
  [ "$rc" != 0 ] || fail "allow-once worked without a terminal"
  case "$refused" in
    *"needs a person at a terminal"*) ;;
    *) fail "allow-once did not say that it needs a person" ;;
  esac
  [ ! -e "$VAULT4/ALLOW_ONCE" ] || fail "allow-once wrote a marker without a person"
fi
if ! command -v script >/dev/null 2>&1; then
  skip "terminal" "needs the script command to give flash a pseudo terminal"
else
  out=$(on_pty y "$FLASH_BIN" allow-once 2>&1) || fail "allow-once failed on a terminal: $out"
  printf '%s\n' "$out"
  case "$out" in
    *"will run once"*) ;;
    *) fail "allow-once did not confirm the one-time approval" ;;
  esac
  [ -f "$VAULT4/ALLOW_ONCE" ] || fail "allow-once did not write the marker"
  grep -q "$(printf '\tallow-once\t')" "$FLASH_HOME_DIR/events.log" ||
    fail "events.log has no allow-once line"
  wait_for_note "approved to run unprotected" || fail "the daemon did not announce allow-once"
  out=$("$WRAPPER_GIT" clean -fdx 2>&1) || fail "allow-once did not let the blocked command run: $out"
  [ ! -e "$REPO4/scratch.txt" ] || fail "the allowed command did not run"
  [ ! -e "$VAULT4/ALLOW_ONCE" ] || fail "allow-once marker was not consumed"
  grep -q "$(printf '\tallow-once-used\t')" "$FLASH_HOME_DIR/events.log" ||
    fail "events.log has no allow-once-used line"
  wait_for_note "ran without a checkpoint" || fail "the daemon did not announce allow-once-used"
  rm -f "$REPO4/pipe"
  mkfifo "$REPO4/pipe"
  printf 'scratch2\n' > "$REPO4/scratch2.txt"
  if out=$("$WRAPPER_GIT" clean -fdx 2>&1); then
    fail "allow-once was not consumed after one command"
  fi
  case "$out" in
    *BLOCKED*) ;;
    *) fail "the second blocked command was not reported as BLOCKED: $out" ;;
  esac
  [ -f "$REPO4/scratch2.txt" ] || fail "the second blocked command changed the workspace"
fi
rm -f "$REPO4/pipe" "$REPO4/scratch.txt" "$REPO4/scratch2.txt"

# ---------------------------------------------------------------------------
# undo refuses a snapshot from before an unprotected period unless --force.
# This scenario changes files and config, but creates no branch that needs a
# separate person-at-terminal confirmation during the forced undo.
# ---------------------------------------------------------------------------
REPO5="$TMP/repo5"
mkdir -p "$REPO5"
"$GIT" -C "$REPO5" init -q -b main
"$GIT" -C "$REPO5" config user.email demo@example.com
"$GIT" -C "$REPO5" config user.name FlashDemo
printf 'committed\n' > "$REPO5/tracked.txt"
"$GIT" -C "$REPO5" add tracked.txt
"$GIT" -C "$REPO5" commit -q -m initial
cd "$REPO5"
flash_on

say "undo refuses a snapshot from before an off period unless --force, and reports JSON metadata"
printf 'v1\n' > "$REPO5/doc.txt"
"$WRAPPER_GIT" config flash.demo before >/dev/null 2>&1
stale_undo_id=$("$FLASH_BIN" log --json | grep -F 'guard: git config flash.demo before' | head -n 1 |
  sed -n 's/.*"snapshot_id":"\([0-9a-f]*\)".*/\1/p')
[ -n "$stale_undo_id" ] || fail "could not find the guard snapshot for the config write"
if ! command -v script >/dev/null 2>&1; then
  skip "terminal" "needs the script command to give flash a pseudo terminal"
else
  out=$(on_pty y "$FLASH_BIN" off 2>&1) || fail "flash off failed on a terminal: $out"
  printf 'v2\n' > "$REPO5/doc.txt"
  printf 'new\n' > "$REPO5/newfile.txt"
  flash_on
  rc=0
  refused=$("$FLASH_BIN" undo --yes 2>&1) || rc=$?
  printf '%s\n' "$refused"
  [ "$rc" != 0 ] || fail "undo restored a snapshot from before protection was switched off"
  case "$refused" in
    *"switched off"*"ask the user"*) ;;
    *) fail "the stale undo refusal did not explain the unprotected period" ;;
  esac
  json_has "$refused" "flash restore $stale_undo_id" ||
    fail "the stale undo refusal did not name the snapshot to restore"
  [ "$(cat "$REPO5/doc.txt")" = "v2" ] || fail "the refused undo changed the workspace"
  [ -f "$REPO5/newfile.txt" ] || fail "the refused undo removed the unsnapshotted file"
  json_out=$("$FLASH_BIN" undo --yes --force --json) || fail "undo --force --json failed"
  printf '%s\n' "$json_out"
  json_has "$json_out" '"ok":true' || fail "undo --force --json did not report success"
  json_has "$json_out" '"snapshot_label":"guard: git config flash.demo before"' ||
    fail "undo --force --json did not report the snapshot label"
  json_has "$json_out" '"snapshot_time":"' || fail "undo --force --json did not report the snapshot time"
  json_has "$json_out" '"snapshot_age_ms":' || fail "undo --force --json did not report the snapshot age"
  [ "$(cat "$REPO5/doc.txt")" = "v1" ] || fail "undo --force did not restore doc.txt"
  [ ! -e "$REPO5/newfile.txt" ] || fail "undo --force did not remove newfile.txt"
fi

# ---------------------------------------------------------------------------
# A vanished vault is blocked, announced, and recreated only by flash on.
# ---------------------------------------------------------------------------
REPO6="$TMP/repo6"
mkdir -p "$REPO6"
"$GIT" -C "$REPO6" init -q -b main
"$GIT" -C "$REPO6" config user.email demo@example.com
"$GIT" -C "$REPO6" config user.name FlashDemo
printf 'committed\n' > "$REPO6/tracked.txt"
"$GIT" -C "$REPO6" add tracked.txt
"$GIT" -C "$REPO6" commit -q -m initial
cd "$REPO6"
flash_on
VAULT6=$(vault_of "$(pwd -P)") || fail "could not find the vault of the sixth repository"

say "a vanished vault blocks a guarded command and flash on warns that earlier history was lost"
rm -rf "$VAULT6"
printf 'precious\n' > "$REPO6/scratch.txt"
if out=$("$WRAPPER_GIT" clean -fd 2>&1); then
  fail "a guarded command ran although the vault was gone"
fi
printf '%s\n' "$out"
case "$out" in
  *BLOCKED*) ;;
  *) fail "the vanished vault was not reported as BLOCKED" ;;
esac
json_has "$out" "history is lost" || fail "the vanished vault block did not say the history was lost"
[ -f "$REPO6/scratch.txt" ] || fail "the blocked command changed the workspace"
[ ! -e "$VAULT6" ] || fail "the blocked command recreated the vault quietly"
wait_for_note "vault was deleted" || fail "the daemon did not announce the vanished vault"
out=$("$FLASH_BIN" on 2>&1) || fail "flash on failed after the vault vanished: $out"
printf '%s\n' "$out"
json_has "$out" "earlier history is lost" ||
  fail "flash on did not warn that earlier history was lost"
[ -d "$VAULT6" ] || fail "flash on did not recreate the vault"
"$WRAPPER_GIT" clean -fd >/dev/null 2>&1 ||
  fail "guarded command failed after flash on recreated the vault"
[ ! -e "$REPO6/scratch.txt" ] || fail "git clean did not run"
"$FLASH_BIN" undo --yes >/dev/null
[ -f "$REPO6/scratch.txt" ] || fail "the recreated vault did not checkpoint the guarded command"

# ---------------------------------------------------------------------------
# A FIFO and socket under node_modules are tolerated by exact restore.
# ---------------------------------------------------------------------------
REPO7="$TMP/repo7"
mkdir -p "$REPO7"
"$GIT" -C "$REPO7" init -q -b main
"$GIT" -C "$REPO7" config user.email demo@example.com
"$GIT" -C "$REPO7" config user.name FlashDemo
printf 'committed\n' > "$REPO7/tracked.txt"
"$GIT" -C "$REPO7" add tracked.txt
"$GIT" -C "$REPO7" commit -q -m initial
cd "$REPO7"
flash_on

say "a FIFO and socket under node_modules survive exact restore"
mkdir -p "$REPO7/node_modules/.cache"
printf 'before\n' > "$REPO7/node_modules/.cache/managed.txt"
special_checkpoint=$("$FLASH_BIN" checkpoint | awk '{print $3}')
[ -n "$special_checkpoint" ] || fail "checkpoint did not print a snapshot id"
mkfifo "$REPO7/node_modules/.cache/worker.pipe"
have_socket=0
if command -v python3 >/dev/null 2>&1; then
  python3 -c 'import socket,sys; s=socket.socket(socket.AF_UNIX); s.bind(sys.argv[1]); s.close()' \
    "$REPO7/node_modules/.cache/language-server.sock"
  have_socket=1
else
  skip "socket" "needs python3 to create a Unix socket"
fi
printf 'after\n' > "$REPO7/node_modules/.cache/managed.txt"
printf 'extra\n' > "$REPO7/node_modules/.cache/extra.txt"
"$FLASH_BIN" restore "$special_checkpoint" --exact --yes >/dev/null ||
  fail "exact restore failed with a FIFO and socket under node_modules"
[ "$(cat "$REPO7/node_modules/.cache/managed.txt")" = "before" ] ||
  fail "exact restore did not restore managed.txt"
[ ! -e "$REPO7/node_modules/.cache/extra.txt" ] || fail "exact restore did not remove extra.txt"
[ -p "$REPO7/node_modules/.cache/worker.pipe" ] || fail "exact restore removed the FIFO"
if [ "$have_socket" = 1 ]; then
  [ -S "$REPO7/node_modules/.cache/language-server.sock" ] || fail "exact restore removed the socket"
fi

# ---------------------------------------------------------------------------
# A partial restore failure reports the pre-restore snapshot and recovers.
# ---------------------------------------------------------------------------
REPO8="$TMP/repo8"
mkdir -p "$REPO8"
"$GIT" -C "$REPO8" init -q -b main
"$GIT" -C "$REPO8" config user.email demo@example.com
"$GIT" -C "$REPO8" config user.name FlashDemo
printf 'committed\n' > "$REPO8/tracked.txt"
"$GIT" -C "$REPO8" add tracked.txt
"$GIT" -C "$REPO8" commit -q -m initial
cd "$REPO8"
flash_on

say "a partial restore reports the pre-restore snapshot and can be recovered"
mkdir -p "$REPO8/node_modules/.cache"
printf 'a\n' > "$REPO8/a.txt"
printf 'before\n' > "$REPO8/node_modules/.cache/managed.txt"
partial_checkpoint=$("$FLASH_BIN" checkpoint | awk '{print $3}')
printf 'changed\n' > "$REPO8/a.txt"
rm "$REPO8/node_modules/.cache/managed.txt"
mkdir -p "$REPO8/node_modules/.cache/managed.txt"
mkfifo "$REPO8/node_modules/.cache/managed.txt/worker.pipe"
rc=0
failed=$("$FLASH_BIN" restore "$partial_checkpoint" --yes 2>&1) || rc=$?
printf '%s\n' "$failed"
[ "$rc" != 0 ] || fail "restore succeeded although a directory contained an unscanned FIFO"
json_has "$failed" "pre-restore snapshot" ||
  fail "the partial restore did not report the pre-restore snapshot"
pre_id=$(printf '%s\n' "$failed" | grep -o 'pre-restore snapshot [0-9a-f]\{64\}' | head -n 1 | awk '{print $3}')
[ -n "$pre_id" ] || fail "the partial restore did not print the pre-restore snapshot id"
json_has "$failed" "flash restore $pre_id --yes" ||
  fail "the partial restore did not print a recovery command"
[ -p "$REPO8/node_modules/.cache/managed.txt/worker.pipe" ] ||
  fail "the failed restore removed the FIFO"
"$FLASH_BIN" restore "$pre_id" --yes >/dev/null ||
  fail "recovering the pre-restore snapshot failed"
[ "$(cat "$REPO8/a.txt")" = "changed" ] ||
  fail "pre-restore recovery did not restore a.txt"
[ -d "$REPO8/node_modules/.cache/managed.txt" ] ||
  fail "pre-restore recovery did not keep the directory"
"$FLASH_BIN" restore "$partial_checkpoint" --to "$TMP/partial-restored" >/dev/null ||
  fail "the original snapshot was no longer restorable"
[ "$(cat "$TMP/partial-restored/a.txt")" = "a" ] ||
  fail "restoring the original snapshot to a new dir failed"
[ "$(cat "$TMP/partial-restored/node_modules/.cache/managed.txt")" = "before" ] ||
  fail "restoring the original snapshot did not restore managed.txt"

# ---------------------------------------------------------------------------
# Guard hardening: branch rename, config write and external worktree add.
# ---------------------------------------------------------------------------
REPO9="$TMP/repo9"
mkdir -p "$REPO9"
"$GIT" -C "$REPO9" init -q -b main
"$GIT" -C "$REPO9" config user.email demo@example.com
"$GIT" -C "$REPO9" config user.name FlashDemo
printf 'committed\n' > "$REPO9/tracked.txt"
"$GIT" -C "$REPO9" add tracked.txt
"$GIT" -C "$REPO9" commit -q -m initial
cd "$REPO9"
flash_on

say "branch rename, config write and an external worktree add are guarded"
"$WRAPPER_GIT" branch -m renamed >/dev/null 2>&1 || fail "guarded branch rename failed"
[ "$("$GIT" symbolic-ref --short HEAD)" = "renamed" ] || fail "branch rename did not run"
"$WRAPPER_GIT" config user.name "Flash Demo 2" >/dev/null 2>&1 || fail "guarded config write failed"
[ "$("$GIT" config user.name)" = "Flash Demo 2" ] || fail "config write did not run"
guard_log=$("$FLASH_BIN" log --json)
json_has "$guard_log" '"label":"guard: git branch -m renamed"' ||
  fail "branch rename was not checkpointed"
json_has "$guard_log" '"label":"guard: git config user.name Flash Demo 2"' ||
  fail "config write was not checkpointed"
outside_wt="$TMP/outside-worktree"
mkdir -p "$outside_wt"
printf 'keep\n' > "$outside_wt/keep.txt"
if out=$("$WRAPPER_GIT" worktree add --detach "$outside_wt" 2>&1); then
  fail "worktree add into a folder in use outside the project was not blocked"
fi
printf '%s\n' "$out"
json_has "$out" "outside protected project" ||
  fail "the external worktree block did not say the destination is outside the project"
[ ! -e "$outside_wt/.git" ] || fail "the external worktree was created"

# A linked worktree of a protected repository: guarded commands are paired,
# undone on both sides, and the commands Flash cannot undo there stay blocked.
# ---------------------------------------------------------------------------
REPO10="$TMP/repo10"
mkdir -p "$REPO10"
"$GIT" -C "$REPO10" init -q -b main
"$GIT" -C "$REPO10" config user.email demo@example.com
"$GIT" -C "$REPO10" config user.name FlashDemo
printf 'committed\n' > "$REPO10/tracked.txt"
"$GIT" -C "$REPO10" add tracked.txt
"$GIT" -C "$REPO10" commit -q -m initial
cd "$REPO10"
flash_on

say "a linked worktree of a protected repository is protected; a guarded command is paired and undone"
LINKED="$TMP/linked-worktree"
"$GIT" -C "$REPO10" worktree add -q --detach "$LINKED"
cd "$LINKED"
flash_on
rc=0
linked_status=$("$FLASH_BIN" status --json 2>/dev/null) || rc=$?
printf '%s\n' "$linked_status"
[ "$rc" = 0 ] || fail "status in a linked worktree of a protected repository exited $rc, expected 0"
json_has "$linked_status" '"protected":true' ||
  fail "status in a linked worktree of a protected repository did not report protected"
json_has "$linked_status" '"guard_blocked":false' ||
  fail "status in a linked worktree of a protected repository reported a blocked guard"
printf 'keep\n' > "$LINKED/scratch.txt"
"$WRAPPER_GIT" clean -fd >/dev/null 2>&1 || fail "clean in a linked worktree was blocked"
[ ! -f "$LINKED/scratch.txt" ] || fail "clean did not run in the linked worktree"
"$FLASH_BIN" undo --yes >/dev/null 2>&1 || fail "undo in the linked worktree failed"
[ -f "$LINKED/scratch.txt" ] || fail "undo did not restore the file in the linked worktree"
if out=$("$WRAPPER_GIT" gc --prune=now 2>&1); then
  fail "a command Flash cannot undo ran in a linked worktree"
fi
json_has "$out" "linked-worktree command blocked" ||
  fail "the linked worktree block did not explain the paired-operation policy"
json_has "$out" "paired-operation allowlist" ||
  fail "the linked worktree block did not name the paired-operation allowlist"
cd "$REPO10"

# ---------------------------------------------------------------------------
# Setup registration, doctor checks and flash run shims.
# ---------------------------------------------------------------------------
say "setup --no-service and --system-home register homes; doctor checks them; flash run shims checkpoint rm and mv"
SYS_USER_HOME="$TMP/sys-user-home"
SYS_HOME="$TMP/sys-home"
SYS_TRUST="$TMP/sys-trust"
mkdir -p "$SYS_USER_HOME" "$SYS_HOME" "$SYS_TRUST"
HOME="$SYS_USER_HOME" FLASH_TRUST_DIR="$SYS_TRUST" FLASH_SYSTEM_TRUST_DIR="$SYS_TRUST" \
  FLASH_TEST_TTY=none FLASH_HOME="$SYS_HOME" "$FLASH_BIN" setup --no-service --system-home >/dev/null ||
  fail "flash setup --no-service --system-home failed"
[ -f "$SYS_TRUST/HOME" ] && [ "$(cat "$SYS_TRUST/HOME")" = "$SYS_HOME" ] ||
  fail "setup --system-home did not pin the home"
[ -f "$SYS_HOME/SERVICE_SKIPPED" ] || fail "setup --system-home did not record SERVICE_SKIPPED"
[ -L "$SYS_HOME/bin/git" ] || fail "setup --system-home did not install the wrapper"

cd "$REPO9"
doctor_json=$("$FLASH_BIN" doctor --json 2>/dev/null || true)
json_has "$doctor_json" '"name":"Git wrapper","problems":[],"state":"ok"' ||
  fail "doctor did not report the Git wrapper as ok"
json_has "$doctor_json" '"name":"Flash home registration","problems":[],"state":"ok"' ||
  fail "doctor did not report the home registration as ok"
json_has "$doctor_json" '"name":"Background service","problems":["daemon heartbeat is fresh' ||
  fail "doctor did not recognise the running daemon"
json_has "$doctor_json" '"name":"BASH_ENV in current environment","problems":[],"state":"ok"' ||
  fail "doctor did not report BASH_ENV as ok"
json_has "$doctor_json" '"name":"Non-interactive bash (bash -c)","problems":[],"state":"ok"' ||
  fail "doctor did not report bash -c as protected"
json_has "$doctor_json" '"name":"POSIX sh (sh -c)"' ||
  fail "doctor did not probe POSIX sh"

sys_doctor=$(HOME="$SYS_USER_HOME" FLASH_TRUST_DIR="$SYS_TRUST" FLASH_SYSTEM_TRUST_DIR="$SYS_TRUST" \
  FLASH_HOME="$SYS_HOME" PATH="$SYS_HOME/bin:$DEMO_BIN:/usr/bin:/bin" BASH_ENV="$SYS_HOME/env.sh" \
  "$FLASH_BIN" doctor --json 2>/dev/null || true)
json_has "$sys_doctor" '"name":"Flash home registration","problems":[],"state":"ok"' ||
  fail "doctor did not accept the --system-home registration"

run_git=$("$FLASH_BIN" run -- sh -c 'command -v git')
[ "$run_git" = "$FLASH_HOME_DIR/bin/git" ] ||
  fail "flash run did not put the wrapper first for sh -c: $run_git"

REPO11="$TMP/repo11"
mkdir -p "$REPO11"
"$GIT" -C "$REPO11" init -q -b main
"$GIT" -C "$REPO11" config user.email demo@example.com
"$GIT" -C "$REPO11" config user.name FlashDemo
printf 'committed\n' > "$REPO11/tracked.txt"
"$GIT" -C "$REPO11" add tracked.txt
"$GIT" -C "$REPO11" commit -q -m initial
cd "$REPO11"
flash_on
printf 'keep me\n' > "$REPO11/rm-target.txt"
"$FLASH_BIN" run -- rm rm-target.txt || fail "flash run -- rm failed"
[ ! -e "$REPO11/rm-target.txt" ] || fail "flash run -- rm did not remove the file"
"$FLASH_BIN" undo --yes >/dev/null
[ "$(cat "$REPO11/rm-target.txt")" = "keep me" ] ||
  fail "undo did not restore the file removed under flash run"
mkdir -p "$REPO11/nested"
printf 'original\n' > "$REPO11/nested/target.txt"
printf 'replacement\n' > "$TMP/mv-source.txt"
"$FLASH_BIN" run -- mv "$TMP/mv-source.txt" "$REPO11/nested/target.txt" ||
  fail "flash run -- mv failed"
[ "$(cat "$REPO11/nested/target.txt")" = "replacement" ] ||
  fail "flash run -- mv did not overwrite the target"
"$FLASH_BIN" undo --yes >/dev/null
[ "$(cat "$REPO11/nested/target.txt")" = "original" ] ||
  fail "undo did not restore the file overwritten under flash run"

# ---------------------------------------------------------------------------
# Uninstall stops the daemon and removes the integration; --purge removes data.
# ---------------------------------------------------------------------------
say "uninstall stops the daemon and removes the integration; --purge removes Flash data"
kill "$DAEMON_PID" 2>/dev/null || true
wait "$DAEMON_PID" 2>/dev/null || true
DAEMON_PID=""
printf 'user file\n' > "$FLASH_HOME_DIR/keep-user-file"
ui_expected=1
if [ "${TERM:-}" = dumb ] || [ -n "${CI:-}" ]; then
  ui_expected=0
fi
uninstall_out=$(on_pty y "$FLASH_BIN" uninstall 2>&1) || fail "flash uninstall failed: $uninstall_out"
printf '%s\n' "$uninstall_out"
json_has "$uninstall_out" "Flash is still installed." || fail "uninstall did not say Flash is still installed"
json_has "$uninstall_out" "flash uninstall --binary" || fail "uninstall did not name --binary"
json_has "$uninstall_out" "snapshots kept" || fail "uninstall did not say snapshots were kept"
if [ "$ui_expected" = 1 ]; then
  json_has "$uninstall_out" "Removing background service" || fail "uninstall did not show the inline progress step"
  json_has "$uninstall_out" "Removing shell hooks" || fail "uninstall did not show the shell hook step"
fi
if printf '%s\n' "$uninstall_out" | grep -q "uninstalled"; then
  fail "uninstall claimed it was uninstalled without --binary"
fi
[ ! -e "$FLASH_HOME_DIR/bin/git" ] || fail "uninstall left the Git wrapper"
[ ! -e "$FLASH_HOME_DIR/env.sh" ] || fail "uninstall left env.sh"
[ ! -e "$FLASH_HOME_DIR/run-bin/rm" ] || fail "uninstall left the run shims"
[ ! -e "$FLASH_HOME_DIR/real-git" ] || fail "uninstall left real-git"
[ ! -e "$TRUST_DIR/HOME" ] && [ ! -e "$TRUST_DIR/SETUP" ] ||
  fail "uninstall left the home registration"
if grep -q '# >>> flash >>>' "$DEMO_HOME/.bashrc" "$DEMO_HOME/.zshrc" "$DEMO_HOME/.zshenv" "$DEMO_HOME/.zprofile" "$DEMO_HOME/.profile" 2>/dev/null; then
  fail "uninstall left a shell hook"
fi
[ -d "$FLASH_HOME_DIR/projects" ] || fail "default uninstall removed snapshots"

purge_out=$(on_pty y "$FLASH_BIN" uninstall --purge --yes 2>&1) || fail "flash uninstall --purge failed: $purge_out"
printf '%s\n' "$purge_out"
json_has "$purge_out" "Flash is still installed." || fail "purge did not say Flash is still installed"
if [ "$ui_expected" = 1 ]; then
  json_has "$purge_out" "Removing Flash home registration" || fail "purge did not show the registration step"
fi
if printf '%s\n' "$purge_out" | grep -q "uninstalled"; then
  fail "purge claimed it was uninstalled without --binary"
fi
[ ! -e "$FLASH_HOME_DIR/projects" ] || fail "purge left the vaults"
[ ! -e "$FLASH_HOME_DIR/enrolled" ] || fail "purge left enrolment records"
[ ! -e "$FLASH_HOME_DIR/events.log" ] || fail "purge left events.log"
[ -f "$FLASH_HOME_DIR/keep-user-file" ] || fail "purge removed an unrelated user file"
printf '#!/bin/sh\nexit 0\n' > "$TMP/fake-flash"
chmod 755 "$TMP/fake-flash"
binary_out=$(on_pty y env FLASH_TEST_EXE="$TMP/fake-flash" "$FLASH_BIN" uninstall --binary 2>&1) ||
  fail "flash uninstall --binary failed: $binary_out"
printf '%s\n' "$binary_out"
json_has "$binary_out" "flash: uninstalled" || fail "uninstall --binary did not report completion"
if [ "$ui_expected" = 1 ]; then
  json_has "$binary_out" "Removing Flash binary" || fail "uninstall --binary did not show the binary step"
fi
[ ! -e "$TMP/fake-flash" ] || fail "uninstall --binary left the throwaway executable"
[ -x "$SEAM" ] || fail "uninstall --binary deleted the real test-seam binary"
FLASH_TEST_TTY=none "$FLASH_BIN" setup --no-service >/dev/null || fail "flash setup failed after uninstall"
[ -L "$FLASH_HOME_DIR/bin/git" ] || fail "setup after uninstall did not recreate the wrapper"

echo
if [ -n "$SKIPPED" ]; then
  echo "demo passed, skipping:$SKIPPED"
else
  echo "full check passed: real setup and shell environment, daemon notifications, guarded Git undo, earlier-command hints, status and exit codes, block messages, allow-once, off/on stale-undo refusal, vanished vaults, plain-script restore, special files, partial-restore recovery, guard hardening, linked worktrees, doctor checks, flash run shims and uninstall all worked"
fi
