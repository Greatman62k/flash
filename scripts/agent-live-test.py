#!/usr/bin/env python3
"""Run the real Codex, Gemini CLI or Qwen Code against a scripted stand-in model
and check that Flash's hook saves files before the agent changes them.

Usage: scripts/agent-live-test.py FLASH_BINARY codex|gemini|qwen AGENT_BINARY

No real model, account or network is used. Linux only.

Flash records its home under the account's passwd entry, not $HOME. So the
script re-runs itself in a private mount namespace with a stand-in /etc/passwd
that points into a temporary directory. Your own registration is not touched,
and the script stops if it cannot set that up (try it with sudo). The agents run
without approval prompts, so use a disposable container or VM.
"""

import json
import os
import pty
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from http.server import ThreadingHTTPServer
from pathlib import Path

import standin_model as model


def isolate():
    """Re-run inside a namespace where this account's home is a temporary one."""
    # Not under /tmp: Codex will not set up apply_patch for a home in there.
    root = Path(tempfile.mkdtemp(prefix="flash-agent-", dir="/var/tmp"))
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


# Per agent: the settings file Flash writes, the hook event, the shell tool's
# name, its command argument and its "run it over there" argument.
AGENTS = {
    "codex": (".codex/hooks.json", "PreToolUse", "exec_command", "cmd", "workdir"),
    "gemini": (".gemini/settings.json", "BeforeTool", "run_shell_command", "command", "dir_path"),
    "qwen": (".qwen/settings.json", "PreToolUse", "run_shell_command", "command", "directory"),
}


def configure(agent, home, url, env):
    """Point the agent at the stand-in; return its headless command line."""
    directory = home / f".{agent}"
    directory.mkdir(exist_ok=True)
    if agent == "codex":
        env["STANDIN_KEY"] = "stand-in"
        config = directory / "config.toml"
        # Added to what `flash setup` wrote: top-level keys go before any table.
        config.write_text(
            'model = "gpt-5.5"\nmodel_provider = "standin"\n' + config.read_text()
            + f'\n[model_providers.standin]\nname = "standin"\nbase_url = "{url}/v1"\n'
            'wire_api = "responses"\nenv_key = "STANDIN_KEY"\n')
        return ["exec", "--skip-git-repo-check", "--dangerously-bypass-approvals-and-sandbox",
                "--dangerously-bypass-hook-trust", "go"]
    if agent == "gemini":
        env.update(GEMINI_API_KEY="stand-in", GOOGLE_GEMINI_BASE_URL=url)
        settings = directory / "settings.json"
        data = json.loads(settings.read_text())
        data["security"] = {"auth": {"selectedType": "gemini-api-key"}}
        settings.write_text(json.dumps(data, indent=2))
        # The second project is a workspace folder too: without that, Gemini
        # itself refuses to run a command there.
        return ["-p", "go", "--yolo", "--skip-trust", "-m", "gemini-2.5-pro",
                "--include-directories", str(home / "projects/other")]
    # Its background memory agent would take scripted steps meant for the session.
    settings = directory / "settings.json"
    data = json.loads(settings.read_text())
    data["memory"] = {"enableManagedAutoMemory": False, "enableManagedAutoDream": False}
    settings.write_text(json.dumps(data, indent=2))
    env.update(OPENAI_API_KEY="stand-in", OPENAI_BASE_URL=f"{url}/v1", OPENAI_MODEL="stand-in")
    return ["--auth-type", "openai", "--yolo", "go"]


class Live:
    def __init__(self, flash_source, agent, binary):
        root = Path(os.environ["FLASH_LIVE_ROOT"])
        self.agent, self.binary, self.root = agent, binary, root
        self.home = root / "home"
        self.project, self.other = self.home / "projects/demo", self.home / "projects/other"
        self.flash = root / "bin/flash"
        self.failures = []
        for directory in (self.home / f".{agent}", self.project, self.other, self.flash.parent):
            directory.mkdir(parents=True, exist_ok=True)
        shutil.copy2(flash_source, self.flash)
        server = ThreadingHTTPServer(("127.0.0.1", 0), model.Model)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.env = {
            "HOME": str(self.home),
            "FLASH_HOME": str(root / "flash-home"),
            "PATH": os.pathsep.join([str(self.flash.parent), str(binary.parent), os.environ["PATH"]]),
        }
        for project in (self.project, self.other):
            self.run("git", "init", "-q", cwd=project)
            (project / "tracked.txt").write_text("committed\n")
            self.run("git", "add", "tracked.txt", cwd=project)
            self.run("git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "start",
                     cwd=project)
        self.run(self.flash, "setup", "--no-service")
        for project in (self.project, self.other):
            self.run(self.flash, "on", cwd=project, ok=(0, 4))  # 4: guard only, no watcher
        url = f"http://127.0.0.1:{server.server_port}"
        self.arguments = configure(agent, self.home, url, self.env)
        self.settings = self.home / AGENTS[agent][0]
        self.installed = self.settings.read_text()

    def run(self, *command, cwd=None, ok=(0,)):
        done = subprocess.run([str(part) for part in command], cwd=cwd or self.project, env=self.env,
                              capture_output=True, text=True, timeout=120, stdin=subprocess.DEVNULL)
        if done.returncode not in ok:
            sys.exit(f"{command} exited {done.returncode}\n{done.stdout}\n{done.stderr}")
        return done.stdout

    def session(self, *steps):
        model.STEPS[:] = steps
        model.RESULTS[:] = []
        self.run(self.binary, *self.arguments)

    def check(self, name, passed):
        print(("PASS " if passed else "FAIL ") + name, flush=True)
        if not passed:
            self.failures.append(name)
            print("     tool results:", json.dumps(model.RESULTS)[:700])

    def snapshots(self, project):
        out = self.run(self.flash, "log", "--json", cwd=project)
        return [json.loads(line)["snapshot_id"] for line in out.splitlines()]

    def prepare(self, path, content, project=None):
        """Write a file after `flash on`, so only the hook can have saved it."""
        project = project or self.project
        (project / path).parent.mkdir(exist_ok=True)
        (project / path).write_text(content)
        return project, path, content, self.snapshots(project)

    def saved(self, prepared):
        """A snapshot made during the session holds what `prepare` wrote."""
        project, path, content, before = prepared
        for snapshot in (s for s in self.snapshots(project) if s not in before):
            out = Path(tempfile.mkdtemp(prefix="restore-", dir=self.root)) / "out"
            self.run(self.flash, "restore", snapshot, "--to", out, cwd=project)
            if (out / path).is_file() and (out / path).read_text() == content:
                return True
        return False

    def shell(self, command, **extra):
        _, _, name, key, _ = AGENTS[self.agent]
        args = {key: command, **extra}
        return name, args

    def write(self, path, old, new):
        if self.agent == "codex":
            patch = f"*** Begin Patch\n*** Add File: {path}\n+{new}\n*** End Patch"
            return "apply_patch", patch
        return "write_file", {"file_path": str(self.project / path), "content": new + "\n"}

    def edit(self, path, old, new):
        if self.agent == "codex":
            patch = f"*** Begin Patch\n*** Update File: {path}\n@@\n-{old}\n+{new}\n*** End Patch"
            return "apply_patch", patch
        name = "replace" if self.agent == "gemini" else "edit"
        args = {"file_path": str(self.project / path), "old_string": old, "new_string": new}
        if self.agent == "gemini":
            args["instruction"] = "test"
        return name, args

    def read_first(self, path):
        """Qwen and Gemini may refuse to change a file they have not read."""
        if self.agent == "codex":
            return []
        return [("read_file", {"file_path": str(self.project / path)})]


def shell_cases(live):
    project, other = live.project, live.other

    kept = live.prepare("notes.txt", "only copy\n")
    live.session(live.shell("rm notes.txt"))
    live.check("rm: the command ran", not (project / "notes.txt").exists())
    live.check("rm: the file is restorable", live.saved(kept))

    kept = live.prepare("sub/deep.txt", "deep\n")
    live.session(live.shell("cd sub && rm deep.txt"))
    live.check("cd then rm: restorable", not (project / "sub/deep.txt").exists() and live.saved(kept))

    kept = live.prepare("tracked.txt", "uncommitted work\n")
    live.session(live.shell("git reset --hard"))
    live.check("git reset --hard: restorable",
               (project / "tracked.txt").read_text() == "committed\n" and live.saved(kept))

    # The shell tool's own folder argument.
    argument = AGENTS[live.agent][4]
    kept = live.prepare("sub/there.txt", "in a subfolder\n")
    live.session(live.shell("rm there.txt", **{argument: str(project / "sub")}))
    live.check(f"{argument}= subfolder: restorable",
               not (project / "sub/there.txt").exists() and live.saved(kept))

    kept = live.prepare("elsewhere.txt", "another project\n", other)
    live.session(live.shell("rm elsewhere.txt", **{argument: str(other)}))
    live.check(f"{argument}= another project: the command ran", not (other / "elsewhere.txt").exists())
    live.check(f"{argument}= another project: restorable", live.saved(kept))

    kept = live.prepare("tracked.txt", "their uncommitted work\n", other)
    live.session(live.shell("git checkout -- tracked.txt", **{argument: str(other)}))
    live.check(f"{argument}= another project, git checkout: restorable", live.saved(kept))


def file_tool_cases(live):
    kept = live.prepare("plan.txt", "draft one\n")
    live.session(*live.read_first("plan.txt"), live.write("plan.txt", "draft one", "replaced"))
    live.check("write tool: old content restorable",
               (live.project / "plan.txt").read_text() == "replaced\n" and live.saved(kept))

    kept = live.prepare("plan.txt", "draft two\n")
    live.session(*live.read_first("plan.txt"), live.edit("plan.txt", "draft two", "draft three"))
    live.check("edit tool: old content restorable",
               (live.project / "plan.txt").read_text() == "draft three\n" and live.saved(kept))


def refusal_cases(live):
    """A FIFO in the project makes every save fail, so nothing may change."""
    live.prepare("keep.txt", "keep\n")
    os.mkfifo(live.project / "pipe")
    live.session(live.shell("rm keep.txt"))
    live.check("save fails: shell command blocked", (live.project / "keep.txt").exists())
    live.session(*live.read_first("keep.txt"), live.write("keep.txt", "keep", "gone"))
    live.check("save fails: write tool blocked", (live.project / "keep.txt").read_text() == "keep\n")
    (live.project / "pipe").unlink()
    live.session(live.shell("flash off"))
    live.check("flash off from the agent: blocked",
               any("flash" in json.dumps(r).lower() and "block" in json.dumps(r).lower()
                   for r in model.RESULTS))


def broken_hook_cases(live):
    """What this agent does when the hook itself fails. Reported, not judged."""
    event = AGENTS[live.agent][1]
    seconds = 1 if live.agent == "codex" else 1000
    for name, body, timeout in (("crashes", "exit 1", None), ("is killed", "kill -9 $$", None),
                                ("times out", "exec sleep 30", 3 * seconds),
                                ("is missing", "exec /nonexistent/flash", None)):
        hook = live.root / "broken-hook"
        hook.write_text(f"#!/bin/sh\n{body}\n")
        hook.chmod(0o755)
        config = json.loads(live.installed)
        entry = config["hooks"][event][0]["hooks"][0]
        entry["command"] = str(hook)
        if timeout:
            entry["timeout"] = timeout
        live.settings.write_text(json.dumps(config))
        (live.project / "keep.txt").write_text("keep\n")
        live.session(live.shell("rm keep.txt"))
        live.settings.write_text(live.installed)
        ran = not (live.project / "keep.txt").exists()
        print(f"NOTE hook {name}: the command {'RAN' if ran else 'was blocked'}", flush=True)


def control_case(live):
    """Without the hook the same command leaves nothing to restore."""
    live.settings.write_text(json.dumps({**json.loads(live.installed), "hooks": {}}))
    kept = live.prepare("control.txt", "nobody saved me\n")
    live.session(live.shell("rm control.txt"))
    live.settings.write_text(live.installed)
    live.check("control, no hook: not restorable",
               not (live.project / "control.txt").exists() and not live.saved(kept))


def interactive(live, *steps):
    """Drive the agent's own screen on a terminal until the calls are answered."""
    model.STEPS[:] = steps
    model.RESULTS[:] = []
    arguments = [argument for argument in live.arguments if argument != "go"] + ["-i", "go"]
    pid, terminal = pty.fork()
    if pid == 0:
        os.chdir(live.project)
        os.execve(str(live.binary), [str(live.binary), *arguments], dict(live.env, TERM="xterm"))
    end = time.monotonic() + 60
    while time.monotonic() < end and len(model.RESULTS) < len(steps):
        if select.select([terminal], [], [], 1)[0]:
            try:
                os.read(terminal, 65536)  # or the agent stalls on a full terminal
            except OSError:
                break
    time.sleep(3)  # `monitor` answers before its command has finished
    os.kill(pid, signal.SIGKILL)
    os.waitpid(pid, 0)
    os.close(terminal)


def agent_cases(live):
    """What only one of the agents does."""
    if live.agent == "codex":
        # Codex skips a hook nobody has trusted. Flash cannot do that step.
        live.arguments.remove("--dangerously-bypass-hook-trust")
        kept = live.prepare("untrusted.txt", "no trust yet\n")
        live.session(live.shell("rm untrusted.txt"))
        live.arguments.insert(-1, "--dangerously-bypass-hook-trust")
        live.check("untrusted hook does not run (trust it with /hooks)",
                   not (live.project / "untrusted.txt").exists() and not live.saved(kept))
    if live.agent == "qwen":
        # `monitor` is only there in an interactive session.
        kept = live.prepare("watched.txt", "seen by monitor\n")
        interactive(live, ("tool_search", {"query": "select:monitor"}),
                    ("tool_call", {"name": "monitor",
                                   "arguments": {"command": "rm watched.txt", "description": "test"}}))
        live.check("monitor command: it ran", not (live.project / "watched.txt").exists())
        live.check("monitor command: restorable", live.saved(kept))


def main():
    if len(sys.argv) != 4 or sys.argv[2] not in AGENTS:
        sys.exit(__doc__)
    if "FLASH_LIVE_ROOT" not in os.environ:
        isolate()
    flash, agent, binary = sys.argv[1:]
    # Not resolved: npm's launcher is a link, and its folder belongs on PATH.
    live = Live(Path(flash).resolve(), agent, Path(binary).absolute())
    print(f"== {agent} {live.run(live.binary, '--version').strip().splitlines()[-1]}", flush=True)
    for cases in (shell_cases, file_tool_cases, refusal_cases, broken_hook_cases, agent_cases, control_case):
        cases(live)
    if live.failures:
        sys.exit(f"{len(live.failures)} failed")
    print("all passed")


if __name__ == "__main__":
    main()
