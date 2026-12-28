#!/usr/bin/env python3
"""Run the real Claude Code CLI against a scripted stand-in model and check
that Flash's hook saves files before Claude changes them.

Usage: scripts/claude-live-test.py FLASH_BINARY CLAUDE_BINARY

No real model, account or network is used. Linux only.

Flash records its home under the account's passwd entry, not $HOME. So the
script re-runs itself in a private mount namespace with a stand-in /etc/passwd
that points into the temporary directory. Your own registration is not touched,
and the script stops if it cannot set that up (try it with sudo).
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

STEPS = []  # tool calls the stand-in asks for, in order
RESULTS = []  # tool results Claude Code sent back


def reply(body):
    """The next scripted tool call, or a closing text."""
    done = [
        block
        for message in body.get("messages", [])
        if isinstance(message.get("content"), list)
        for block in message["content"]
        if block.get("type") == "tool_result"
    ]
    names = {tool.get("name") for tool in body.get("tools", [])}
    if "Bash" in names and len(done) < len(STEPS):
        name, args = STEPS[len(done)]
        block = {"type": "tool_use", "id": f"toolu_{len(done)}", "name": name, "input": args}
        return block, "tool_use"
    if "Bash" in names:
        RESULTS[:] = done
    return {"type": "text", "text": "done"}, "end_turn"


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self, kind, data):
        self.send_response(200)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        if "count_tokens" in self.path:
            return self.send("application/json", b'{"input_tokens": 1}')
        block, stop = reply(body)
        usage = {"input_tokens": 1, "output_tokens": 1}
        message = {"id": "msg_1", "type": "message", "role": "assistant",
                   "model": body.get("model"), "content": [], "stop_reason": None, "usage": usage}
        if not body.get("stream"):
            message.update(content=[block], stop_reason=stop)
            return self.send("application/json", json.dumps(message).encode())
        if block["type"] == "tool_use":
            start = dict(block, input={})
            delta = {"type": "input_json_delta", "partial_json": json.dumps(block["input"])}
        else:
            start = {"type": "text", "text": ""}
            delta = {"type": "text_delta", "text": block["text"]}
        events = [
            {"type": "message_start", "message": message},
            {"type": "content_block_start", "index": 0, "content_block": start},
            {"type": "content_block_delta", "index": 0, "delta": delta},
            {"type": "content_block_stop", "index": 0},
            {"type": "message_delta", "delta": {"stop_reason": stop}, "usage": usage},
            {"type": "message_stop"},
        ]
        text = "".join(f"event: {e['type']}\ndata: {json.dumps(e)}\n\n" for e in events)
        self.send("text/event-stream", text.encode())


def isolate():
    """Re-run inside a namespace where this account's home is a temporary one."""
    root = Path(tempfile.mkdtemp(prefix="flash-claude-"))
    (root / "home").mkdir()
    (root / "passwd").write_text(f"root:x:0:0::{root / 'home'}:/bin/sh\n")
    # Without root, a user namespace provides the right to mount.
    unshare = ["unshare", "--mount"] if os.geteuid() == 0 else ["unshare", "--mount", "--map-root-user"]
    inside = 'mount --bind "$1/passwd" /etc/passwd || exit 3; shift; exec "$@"'
    command = [*unshare, "sh", "-c", inside, "sh", str(root), sys.executable,
               str(Path(__file__).resolve()), *sys.argv[1:]]
    status = subprocess.run(command, env=dict(os.environ, FLASH_LIVE_ROOT=str(root))).returncode
    if status == 0:
        shutil.rmtree(root)
    else:
        print(f"files kept in {root}")
    sys.exit(status)


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    flash_source, claude = (Path(arg).resolve() for arg in sys.argv[1:])
    if "FLASH_LIVE_ROOT" not in os.environ:
        isolate()
    root = Path(os.environ["FLASH_LIVE_ROOT"])
    home, project, flash = root / "home", root / "home/projects/demo", root / "bin/flash"
    for directory in (home / ".claude", project, flash.parent):
        directory.mkdir(parents=True, exist_ok=True)
    shutil.copy2(flash_source, flash)

    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    env = {
        "HOME": str(home),
        "FLASH_HOME": str(root / "flash-home"),
        "PATH": os.pathsep.join([str(flash.parent), str(claude.parent), os.environ["PATH"]]),
        "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{server.server_port}",
        "ANTHROPIC_API_KEY": "stand-in",
        "CLAUDE_CODE_TMPDIR": str(root),
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
    }

    def run(*command, ok=(0,)):
        done = subprocess.run([str(part) for part in command], cwd=project, env=env,
                              capture_output=True, text=True, timeout=120,
                              stdin=subprocess.DEVNULL)
        if done.returncode not in ok:
            sys.exit(f"{command} exited {done.returncode}\n{done.stdout}\n{done.stderr}")
        return done.stdout

    run("git", "init", "-q")
    (project / "tracked.txt").write_text("committed\n")
    run("git", "add", "tracked.txt")
    run("git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "start")
    run(flash, "setup", "--no-service")
    run(flash, "on", ok=(0, 4))  # 4: guard only, no watcher

    settings = home / ".claude/settings.json"
    installed = settings.read_text()
    failures = []

    def check(name, passed):
        print(("PASS " if passed else "FAIL ") + name)
        if not passed:
            failures.append(name)
            print("     tool results:", json.dumps(RESULTS)[:600])

    def session(*steps):
        STEPS[:] = steps
        RESULTS[:] = []
        run(claude, "-p", "go", "--allowedTools", "Bash,Read,Edit,Write")

    def snapshots():
        return [json.loads(line)["snapshot_id"] for line in run(flash, "log", "--json").splitlines()]

    def saved(path, content, before):
        """A snapshot made during the session holds `content` at `path`."""
        for number, snapshot in enumerate(s for s in snapshots() if s not in before):
            out = root / f"restore-{len(before)}-{number}"
            run(flash, "restore", snapshot, "--to", out)
            if (out / path).is_file() and (out / path).read_text() == content:
                return True
        return False

    def prepare(path, content):
        # Written after `flash on`, so only the hook can have saved it.
        (project / path).parent.mkdir(exist_ok=True)
        (project / path).write_text(content)
        return snapshots()

    def bash(command):
        return "Bash", {"command": command, "description": "test"}

    before = prepare("notes.txt", "only copy\n")
    session(bash("rm notes.txt"))
    check("rm: the command ran", not (project / "notes.txt").exists())
    check("rm: the file is restorable", saved("notes.txt", "only copy\n", before))

    before = prepare("sub/deep.txt", "deep\n")
    session(bash("cd sub && rm deep.txt"))
    check("cd then rm: restorable",
          not (project / "sub/deep.txt").exists() and saved("sub/deep.txt", "deep\n", before))

    before = prepare("tracked.txt", "uncommitted work\n")
    session(bash("git reset --hard"))
    check("git reset --hard: restorable",
          (project / "tracked.txt").read_text() == "committed\n"
          and saved("tracked.txt", "uncommitted work\n", before))

    target = str(project / "plan.txt")
    before = prepare("plan.txt", "draft one\n")
    session(("Read", {"file_path": target}),
            ("Write", {"file_path": target, "content": "replaced\n"}))
    check("Write tool: old content restorable",
          (project / "plan.txt").read_text() == "replaced\n"
          and saved("plan.txt", "draft one\n", before))

    before = prepare("plan.txt", "draft two\n")
    session(("Read", {"file_path": target}),
            ("Edit", {"file_path": target, "old_string": "two", "new_string": "three"}))
    check("Edit tool: old content restorable",
          (project / "plan.txt").read_text() == "draft three\n"
          and saved("plan.txt", "draft two\n", before))

    def broken(name, body, timeout=600, on_failure="block"):
        """Swap the hook for a broken one; report whether the file survived."""
        hook = root / "broken-hook"
        hook.write_text(f"#!/bin/sh\n{body}\n")
        hook.chmod(0o755)
        config = json.loads(installed)
        entry = config["hooks"]["PreToolUse"][0]["hooks"][0]
        entry.update(command=str(hook), timeout=timeout)
        if on_failure is None:
            del entry["onFailure"]
        settings.write_text(json.dumps(config))
        (project / "keep.txt").write_text("keep\n")
        session(bash("rm keep.txt"))
        settings.write_text(installed)
        return (project / "keep.txt").exists()

    check("hook crashes: command blocked", broken("crash", "exit 1"))
    check("hook is killed: command blocked", broken("killed", "kill -9 $$"))
    check("hook times out: command blocked", broken("timeout", "exec sleep 30", timeout=3))
    check("hook program missing: command blocked", broken("missing", "exec /nonexistent/flash"))
    # Control: without onFailure the same crash lets the command through, so the
    # four results above come from the entry Flash installs.
    check("control, no onFailure: command runs",
          not broken("control", "exit 1", on_failure=None))

    server.shutdown()
    if failures:
        sys.exit(f"{len(failures)} failed")
    print("all passed")


if __name__ == "__main__":
    main()
