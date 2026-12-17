#!/usr/bin/env bash
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
FLASH_BIN=${FLASH_BIN:-"$ROOT/target/release/flash"}
if [ ! -x "$FLASH_BIN" ]; then
  cargo build --release --manifest-path "$ROOT/Cargo.toml"
fi

TMP=$(mktemp -d "${TMPDIR:-/tmp}/flash-bench.XXXXXX")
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
"$GIT" -C "$REPO" config user.email bench@example.com
"$GIT" -C "$REPO" config user.name FlashBench
printf 'seed\n' > "$REPO/seed.txt"
"$GIT" -C "$REPO" add seed.txt
"$GIT" -C "$REPO" commit -q -m seed
printf '%s' "$GIT" > "$FLASH_HOME_DIR/real-git"
ln -s "$FLASH_BIN" "$FLASH_HOME_DIR/bin/git"

export FLASH_HOME="$FLASH_HOME_DIR"
export FLASH_BIN
cd "$REPO"

python3 - "$GIT" "$FLASH_HOME_DIR/bin/git" "$REPO" <<'PY'
import statistics, subprocess, sys, time
real_git, wrapper, repo = sys.argv[1:4]
def measure(command):
    samples = []
    for _ in range(20):
        start = time.perf_counter()
        subprocess.run(command, cwd=repo, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
        samples.append((time.perf_counter() - start) * 1000)
    return statistics.median(samples)
direct = measure([real_git, "status", "--short"])
guarded = measure([wrapper, "status", "--short"])
print(f"wrapper overhead median: {guarded - direct:.1f} ms (direct {direct:.1f} ms, wrapper {guarded:.1f} ms)")
PY

"$FLASH_BIN" daemon >"$TMP/daemon-small.out" 2>"$TMP/daemon-small.err" &
DAEMON_PID=$!
python3 - "$FLASH_HOME_DIR" <<'PY'
import os, sys, time
flash_home = sys.argv[1]
deadline = time.time() + 20
while time.time() < deadline:
    if os.path.exists(os.path.join(flash_home, "DAEMON")):
        break
    time.sleep(0.1)
else:
    raise SystemExit("daemon heartbeat did not start")
PY
if ! on_output=$("$FLASH_BIN" on 2>&1); then
  printf '%s\n' "$on_output" >&2
  exit 1
fi
python3 - "$FLASH_HOME_DIR" <<'PY'
import glob, os, sys, time
flash_home = sys.argv[1]
deadline = time.time() + 20
while time.time() < deadline:
    if glob.glob(os.path.join(flash_home, "projects", "*", "WATCHER")):
        break
    time.sleep(0.1)
else:
    raise SystemExit("small-repo watcher did not start")
time.sleep(3)
PY
python3 - "$DAEMON_PID" <<'PY'
import subprocess, sys, time
pid = sys.argv[1]
def cpu_seconds():
    text = subprocess.check_output(["ps", "-o", "cputime=", "-p", pid], text=True).strip()
    total = 0.0
    for part in text.split(":"):
        total = total * 60 + float(part)
    return total
before = cpu_seconds()
time.sleep(2)
after = cpu_seconds()
rss = int(subprocess.check_output(["ps", "-o", "rss=", "-p", pid], text=True).strip())
print(f"daemon idle RSS: {rss / 1024:.1f} MiB, CPU: {(after - before) / 2 * 100:.1f}%")
PY
kill "$DAEMON_PID" 2>/dev/null || true
wait "$DAEMON_PID" 2>/dev/null || true
DAEMON_PID=""

python3 - "$REPO/many" <<'PY'
import os, sys
root = sys.argv[1]
os.makedirs(root, exist_ok=True)
for i in range(50_000):
    with open(os.path.join(root, f"f{i:05d}.txt"), "w") as handle:
        handle.write("x\n")
print("created 50000 files")
PY

"$FLASH_BIN" checkpoint >/dev/null
sleep 1.2
python3 - "$REPO/many" <<'PY'
import os, sys
root = sys.argv[1]
for i in range(10):
    with open(os.path.join(root, f"f{i:05d}.txt"), "w") as handle:
        handle.write("changed\n")
PY
python3 - <<'PY'
import os, subprocess, time
start = time.perf_counter()
subprocess.run([os.environ["FLASH_BIN"], "checkpoint"], check=True, stdout=subprocess.DEVNULL)
print(f"checkpoint 50k files few changes: {(time.perf_counter() - start) * 1000:.1f} ms")
PY

"$FLASH_BIN" daemon >"$TMP/daemon-large.out" 2>"$TMP/daemon-large.err" &
DAEMON_PID=$!
python3 - "$FLASH_HOME_DIR" "$REPO" <<'PY'
import glob, os, re, sys, time
flash_home, repo = sys.argv[1:3]
deadline = time.time() + 20
watcher_file = None
while time.time() < deadline:
    matches = glob.glob(os.path.join(flash_home, "projects", "*", "WATCHER"))
    if matches:
        watcher_file = matches[0]
        break
    time.sleep(0.1)
if watcher_file is None:
    raise SystemExit("watcher status did not appear before timeout")

def snapshot_time():
    try:
        text = open(watcher_file).read()
    except OSError:
        return None
    match = re.search(r"last_snapshot_ms=(\d+)", text)
    return match.group(1) if match else None

last = snapshot_time()
if last is None:
    raise SystemExit("watcher has no baseline snapshot")
start = time.perf_counter()
with open(os.path.join(repo, "live.txt"), "w") as handle:
    handle.write("live\n")
while time.perf_counter() - start < 5:
    current = snapshot_time()
    if current and current != last:
        print(f"change saved after last write: {(time.perf_counter() - start) * 1000:.1f} ms")
        break
    time.sleep(0.02)
else:
    raise SystemExit("watcher did not save the change within 5s")
PY
kill "$DAEMON_PID" 2>/dev/null || true
wait "$DAEMON_PID" 2>/dev/null || true
DAEMON_PID=""
