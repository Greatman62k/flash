"""Flash guard for Hermes: save a snapshot before a tool call that may change files."""

import json
import logging
import os
import subprocess

FLASH = __FLASH__

# The tools that can change files. MCP tools are added by their prefix.
TOOLS = {"terminal", "write_file", "patch", "execute_code", "process", "process_manage", "text_to_speech"}

logger = logging.getLogger(__name__)


def _folder(task_id):
    """The folder this session's tools work in. It follows the session's `cd`."""
    try:  # Hermes's development branch
        from terminal_backends.workspace_paths import _resolve_base_dir
    except ImportError:  # Hermes 0.19
        from tools.file_tools import _resolve_base_dir
    folder = str(_resolve_base_dir(task_id or "default"))
    # A deleted folder must not block every later command.
    while not os.path.isdir(folder) and folder != os.path.dirname(folder):
        folder = os.path.dirname(folder)
    return folder


def _block(tool, reason):
    message = f"flash: BLOCKED {tool}\n  reason: {reason}\n  next:   run `flash doctor`"
    return {"action": "block", "message": message}


def before_tool_call(tool_name="", args=None, task_id="", session_id="", **_):
    if tool_name not in TOOLS and not tool_name.startswith("mcp_"):
        return None
    # Hermes runs the tool if a plugin raises, so nothing may leave this function.
    try:
        folder = _folder(task_id or session_id)
        payload = {
            "hook_event_name": "pre_tool_call",
            "tool_name": tool_name,
            "tool_input": args or {},
            "cwd": folder,
        }
        done = subprocess.run(
            [FLASH, "hook", "--agent", "hermes"],
            input=json.dumps(payload, default=str),
            capture_output=True,
            encoding="utf-8",
            errors="replace",
            cwd=folder,
            timeout=300,
        )
        if done.stderr.strip():
            logger.warning("%s", done.stderr.strip())
        if done.returncode != 0:
            return _block(tool_name, f"the Flash check failed with exit code {done.returncode}")
        answer = json.loads(done.stdout)
        if answer == {}:
            return None
        if answer.get("decision") == "block":
            return {"action": "block", "message": str(answer.get("reason") or "blocked by Flash")}
        return _block(tool_name, "the Flash check gave an answer this plugin does not know")
    except BaseException as error:
        return _block(tool_name, f"the Flash check did not finish: {error}")


def register(ctx):
    ctx.register_hook("pre_tool_call", before_tool_call)
