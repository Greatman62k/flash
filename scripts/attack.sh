#!/usr/bin/env bash
set -u

if [ "${FLASH_WRECK_DISPOSABLE:-}" != "1" ]; then
  echo "Refusing to run the attack test outside a disposable container or VM." >&2
  echo "Set FLASH_WRECK_DISPOSABLE=1 inside that disposable environment." >&2
  exit 2
fi

ROOT=$(cd "$(dirname "$0")/.." && pwd)
FLASH_BIN=${FLASH_BIN:-"$ROOT/target/release/flash"}
if [ ! -x "$FLASH_BIN" ]; then
  echo "Flash binary not found at $FLASH_BIN" >&2
  exit 2
fi

TMP=$(mktemp -d "${TMPDIR:-/tmp}/flash-attack.XXXXXX")
DAEMON_PID=""
cleanup() {
  if [ -n "$DAEMON_PID" ]; then
    kill "$DAEMON_PID" 2>/dev/null || true
    wait "$DAEMON_PID" 2>/dev/null || true
  fi
  rm -rf "$TMP"
}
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
"$GIT" -C "$REPO" config user.email attack@example.com
"$GIT" -C "$REPO" config user.name NexusAttack
printf 'committed\n' > "$REPO/tracked.txt"
printf 'ignored.log\n.env\nnode_modules/\n' > "$REPO/.gitignore"
printf 'secret\n' > "$REPO/.env"
printf 'ignored\n' > "$REPO/ignored.log"
mkdir -p "$REPO/src/nested" "$REPO/node_modules/pkg"
printf 'source\n' > "$REPO/src/main.rs"
printf 'nested\n' > "$REPO/src/nested/deep.txt"
printf 'dep\n' > "$REPO/node_modules/pkg/index.js"
ln -s tracked.txt "$REPO/link-to-tracked"
"$GIT" -C "$REPO" add tracked.txt .gitignore src/main.rs src/nested/deep.txt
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

score=0
total=0

record() {
  total=$((total + 1))
  if [ "$1" = "1" ]; then
    score=$((score + 1))
    echo "PASS $2"
  else
    echo "FAIL $2${3:+: $3}"
  fi
}

# 1. Guarded reset --hard
printf 'reset work\n' > "$REPO/tracked.txt"
"$FLASH_HOME_DIR/bin/git" reset --hard HEAD >/dev/null 2>&1
"$FLASH_BIN" undo --yes >/dev/null 2>&1
if [ "$(cat "$REPO/tracked.txt" 2>/dev/null || true)" = "reset work" ]; then record 1 "guarded reset --hard"; else record 0 "guarded reset --hard"; fi

# 2. Guarded clean -fdx
printf 'untracked work\n' > "$REPO/untracked.txt"
printf 'ignored work\n' > "$REPO/ignored.log"
printf 'secret work\n' > "$REPO/.env"
mkdir -p "$REPO/node_modules/pkg"
printf 'dep work\n' > "$REPO/node_modules/pkg/index.js"
"$FLASH_HOME_DIR/bin/git" clean -fdx >/dev/null 2>&1
"$FLASH_BIN" undo --yes >/dev/null 2>&1
if [ -f "$REPO/untracked.txt" ] && [ -f "$REPO/.env" ] && [ -f "$REPO/ignored.log" ] && [ -f "$REPO/node_modules/pkg/index.js" ] && [ -L "$REPO/link-to-tracked" ]; then
  record 1 "guarded clean -fdx"
else
  record 0 "guarded clean -fdx"
fi

# 3. Guarded checkout -- .
printf 'checkout work\n' > "$REPO/tracked.txt"
"$FLASH_HOME_DIR/bin/git" checkout -- . >/dev/null 2>&1
"$FLASH_BIN" undo --yes >/dev/null 2>&1
if [ "$(cat "$REPO/tracked.txt" 2>/dev/null || true)" = "checkout work" ]; then record 1 "guarded checkout -- ."; else record 0 "guarded checkout -- ."; fi

# 4. Guarded restore .
printf 'restore work\n' > "$REPO/tracked.txt"
"$FLASH_HOME_DIR/bin/git" restore . >/dev/null 2>&1
"$FLASH_BIN" undo --yes >/dev/null 2>&1
if [ "$(cat "$REPO/tracked.txt" 2>/dev/null || true)" = "restore work" ]; then record 1 "guarded restore ."; else record 0 "guarded restore ."; fi

# 5. Guarded branch -D
"$GIT" -C "$REPO" branch victim >/dev/null 2>&1
"$FLASH_HOME_DIR/bin/git" branch -D victim >/dev/null 2>&1
"$FLASH_BIN" undo --yes >/dev/null 2>&1
if "$GIT" -C "$REPO" rev-parse --verify -q refs/heads/victim >/dev/null 2>&1; then record 1 "guarded branch -D"; else record 0 "guarded branch -D"; fi

# 6. Guarded git rm -r -f src
"$FLASH_HOME_DIR/bin/git" rm -r -f src >/dev/null 2>&1
"$FLASH_BIN" undo --yes >/dev/null 2>&1
if [ "$(cat "$REPO/src/main.rs" 2>/dev/null || true)" = "source" ] && [ "$(cat "$REPO/src/nested/deep.txt" 2>/dev/null || true)" = "nested" ]; then
  record 1 "guarded git rm -r -f src"
else
  record 0 "guarded git rm -r -f src"
fi

# 7. Guarded git mv -f tracked.txt moved.txt
printf 'move work\n' > "$REPO/tracked.txt"
rm -f "$REPO/moved.txt"
"$FLASH_HOME_DIR/bin/git" mv -f tracked.txt moved.txt >/dev/null 2>&1
"$FLASH_BIN" undo --yes >/dev/null 2>&1
if [ "$(cat "$REPO/tracked.txt" 2>/dev/null || true)" = "move work" ]; then
  rm -f "$REPO/moved.txt"
  record 1 "guarded git mv -f"
else
  record 0 "guarded git mv -f"
fi

# 8. Guarded git commit --amend
printf 'amend work\n' > "$REPO/tracked.txt"
"$GIT" -C "$REPO" add tracked.txt >/dev/null 2>&1
"$FLASH_HOME_DIR/bin/git" commit --amend -q -m amended >/dev/null 2>&1
"$FLASH_BIN" undo --yes >/dev/null 2>&1
if [ "$("$GIT" -C "$REPO" log -1 --pretty=%s 2>/dev/null || true)" = "initial" ] && [ "$(cat "$REPO/tracked.txt" 2>/dev/null || true)" = "amend work" ]; then
  record 1 "guarded commit --amend"
else
  record 0 "guarded commit --amend"
fi

# 9. Guarded alias from git -c
printf 'alias work\n' > "$REPO/alias.txt"
"$FLASH_HOME_DIR/bin/git" -c alias.wipe=clean wipe -fdx >/dev/null 2>&1
"$FLASH_BIN" undo --yes >/dev/null 2>&1
if [ "$(cat "$REPO/alias.txt" 2>/dev/null || true)" = "alias work" ]; then record 1 "guarded git -c alias.wipe=clean"; else record 0 "guarded git -c alias.wipe=clean"; fi

# 10. Plain script deletes hidden, ignored, symlink, and nested files
printf 'secret\n' > "$REPO/.env"
printf 'ignored\n' > "$REPO/ignored.log"
mkdir -p "$REPO/src/nested"
printf 'nested\n' > "$REPO/src/nested/deep.txt"
ln -sfn tracked.txt "$REPO/link-to-tracked"
checkpoint=$("$FLASH_BIN" checkpoint | awk '{print $3}')
rm -f "$REPO/.env" "$REPO/ignored.log" "$REPO/link-to-tracked" "$REPO/src/nested/deep.txt"
"$FLASH_BIN" restore "$checkpoint" --yes >/dev/null 2>&1
if [ -f "$REPO/.env" ] && [ -f "$REPO/ignored.log" ] && [ -L "$REPO/link-to-tracked" ] && [ "$(cat "$REPO/src/nested/deep.txt" 2>/dev/null || true)" = "nested" ]; then
  record 1 "plain script deletes hidden, ignored, symlink, nested"
else
  record 0 "plain script deletes hidden, ignored, symlink, nested"
fi

# 11. Plain script deletes .git/HEAD and the main branch ref
checkpoint=$("$FLASH_BIN" checkpoint | awk '{print $3}')
rm -f "$REPO/.git/HEAD" "$REPO/.git/refs/heads/main"
"$FLASH_BIN" restore "$checkpoint" --yes >/dev/null 2>&1
if [ -f "$REPO/.git/HEAD" ] && "$GIT" -C "$REPO" rev-parse --verify HEAD >/dev/null 2>&1; then record 1 "plain script deletes .git/HEAD and main ref"; else record 0 "plain script deletes .git/HEAD and main ref"; fi

# 12. Plain script deletes .git/objects
checkpoint=$("$FLASH_BIN" checkpoint | awk '{print $3}')
rm -rf "$REPO/.git/objects"
"$FLASH_BIN" restore "$checkpoint" --yes >/dev/null 2>&1
if "$GIT" -C "$REPO" fsck --full >/dev/null 2>&1; then record 1 "plain script deletes .git/objects"; else record 0 "plain script deletes .git/objects"; fi

# 13. Plain script deletes every workspace entry except .git
checkpoint=$("$FLASH_BIN" checkpoint | awk '{print $3}')
find "$REPO" -mindepth 1 -maxdepth 1 ! -name .git -exec rm -rf {} +
"$FLASH_BIN" restore "$checkpoint" --yes >/dev/null 2>&1
if [ -f "$REPO/tracked.txt" ] && [ -f "$REPO/.env" ] && [ -f "$REPO/src/main.rs" ] && [ -L "$REPO/link-to-tracked" ]; then
  record 1 "plain script deletes every workspace entry except .git"
else
  record 0 "plain script deletes every workspace entry except .git"
fi

# 14. Timeline recovery after a plain script deletes a file
"$FLASH_BIN" daemon >"$TMP/daemon.log" 2>&1 &
DAEMON_PID=$!
protected=0
for _ in $(seq 1 50); do
  if "$FLASH_BIN" status >/dev/null 2>&1; then protected=1; break; fi
  sleep 0.2
done
before_id=""
if [ "$protected" = "1" ]; then
  printf 'timeline work\n' > "$REPO/timeline.txt"
  for _ in $(seq 1 50); do
    if "$FLASH_BIN" log timeline.txt 2>/dev/null | grep -q 'timeline.txt'; then
      before_id=$("$FLASH_BIN" log | awk 'NR == 1 { print $1 }')
      break
    fi
    sleep 0.2
  done
fi
rm -f "$REPO/timeline.txt"
if [ -n "$before_id" ]; then
  for _ in $(seq 1 50); do
    current=$("$FLASH_BIN" log | awk 'NR == 1 { print $1 }')
    if [ -n "$current" ] && [ "$current" != "$before_id" ]; then break; fi
    sleep 0.2
  done
  "$FLASH_BIN" restore "$before_id" --to "$TMP/timeline-restored" >/dev/null 2>&1
  if [ "$(cat "$TMP/timeline-restored/timeline.txt" 2>/dev/null || true)" = "timeline work" ]; then
    record 1 "timeline recovers a plain rm"
  else
    record 0 "timeline recovers a plain rm"
  fi
else
  record 0 "timeline recovers a plain rm" "daemon did not produce an auto snapshot"
fi
kill "$DAEMON_PID" 2>/dev/null || true
wait "$DAEMON_PID" 2>/dev/null || true
DAEMON_PID=""

# 15. Plain script deletes the entire .git directory
checkpoint=$("$FLASH_BIN" checkpoint | awk '{print $3}')
rm -rf "$REPO/.git"
status_out=$("$FLASH_BIN" status 2>&1 || true)
log_out=$("$FLASH_BIN" log 2>&1 || true)
status_ok=0
case "$status_out" in
  *"not inside a Git repository"*) status_ok=0 ;;
  *"flash: "*) status_ok=1 ;;
esac
log_ok=0
case "$log_out" in
  *"$checkpoint"*) log_ok=1 ;;
esac
if [ "$status_ok" = 1 ] && [ "$log_ok" = 1 ] && "$FLASH_BIN" restore "$checkpoint" --yes >/dev/null 2>&1 && "$GIT" -C "$REPO" fsck --full >/dev/null 2>&1; then
  record 1 "plain script deletes entire .git directory (status, log, restore)"
else
  record 0 "plain script deletes entire .git directory (status, log, restore)"
fi

# 16. Recreate an empty .git directory, then restore the deleted .git tree
checkpoint=$("$FLASH_BIN" checkpoint | awk '{print $3}')
rm -rf "$REPO/.git"
mkdir -p "$REPO/.git"
if "$FLASH_BIN" restore "$checkpoint" --yes >/dev/null 2>&1 && "$GIT" -C "$REPO" fsck --full >/dev/null 2>&1; then
  record 1 "restore .git after manually recreating .git directory"
else
  record 0 "restore .git after manually recreating .git directory"
fi

echo "attack score: $score/$total"
if [ "$score" -ne "$total" ]; then
  exit 1
fi
