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
GIT=$(command -v git)
git -C "$REPO" init -q -b main
git -C "$REPO" config user.email bench@example.com
git -C "$REPO" config user.name FlashBench
printf 'seed\n' > "$REPO/seed.txt"
git -C "$REPO" add seed.txt
git -C "$REPO" commit -q -m seed
printf '%s' "$GIT" > "$FLASH_HOME_DIR/real-git"
ln -s "$FLASH_BIN" "$FLASH_HOME_DIR/bin/git"

export FLASH_HOME="$FLASH_HOME_DIR"
export FLASH_BIN
cd "$REPO"
"$FLASH_BIN" on >/dev/null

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
