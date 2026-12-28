//! Agent hook payload parsing.
//!
//! Each adapter names its own parser in the adapter table. The parsers share
//! the same conservative rule: a payload that names a shell tool but carries
//! no command blocks, and an event that is not a pre-command event allows.

use std::path::PathBuf;

use serde_json::Value;

/// What a hook payload asks Flash to do.
pub(crate) enum Payload {
    /// Not a pre-command event, or a non-shell tool call: allow silently.
    Allow,
    /// A shell command that must be classified before it runs.
    Command {
        command: String,
        cwd: Option<PathBuf>,
    },
    /// An agent's own file-edit tool: the files it is about to write.
    Edit {
        files: Vec<PathBuf>,
        cwd: Option<PathBuf>,
    },
    /// A file edit that names no file, with several folders open.
    Roots { roots: Vec<PathBuf> },
    /// Files to save whatever the command does, and then the command.
    SaveThenCommand {
        files: Vec<PathBuf>,
        command: String,
        cwd: Option<PathBuf>,
    },
    /// Codex's file edit: the text is a patch, not something a shell will run.
    Patch { patch: String, cwd: Option<PathBuf> },
    /// A tool that may change files in ways Flash cannot read from the call:
    /// save the project first. `input` is text typed into a shell, or empty.
    Unclear {
        label: String,
        input: String,
        cwd: Option<PathBuf>,
    },
    /// A shell tool call with no command: fail closed.
    MissingCommand,
}

pub(crate) fn claude(value: &Value) -> Payload {
    if let Some(event) = event_name(value)
        && event != "PreToolUse"
    {
        return Payload::Allow;
    }
    parse_tool(value, &["tool_name"], &["tool_input"])
}

/// Crush. Its hook sees every tool, including custom and MCP tools, so only
/// the tools known to change nothing are let through without a save. A
/// sub-agent's own tool calls run no hook, so starting one saves first.
pub(crate) fn crush(value: &Value) -> Payload {
    if let Some(event) = event_name(value)
        && event != "PreToolUse"
    {
        return Payload::Allow;
    }
    let Some(tool) = value.get("tool_name").and_then(Value::as_str) else {
        return Payload::Allow;
    };
    let input = value.get("tool_input");
    let field = |key: &str| {
        input
            .and_then(|input| input.get(key))
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
    };
    // `bash` and `terminal` can run somewhere other than the project.
    let cwd = match (extract_cwd(value), field("working_dir")) {
        (Some(base), Some(dir)) => Some(base.join(dir)),
        (base, dir) => dir.map(PathBuf::from).or(base),
    };
    let command = |cwd| match field("command") {
        Some(command) => Payload::Command {
            command: command.to_string(),
            cwd,
        },
        None => Payload::MissingCommand,
    };
    let unclear = |text: &str, cwd| Payload::Unclear {
        label: tool.to_string(),
        input: text.to_string(),
        cwd,
    };
    match tool {
        "bash" => command(cwd),
        "terminal" => match field("action") {
            Some("start") => command(cwd),
            Some("read" | "kill" | "handover" | "take") => Payload::Allow,
            _ => unclear(field("text").unwrap_or(""), cwd),
        },
        "edit" | "multiedit" | "write" | "download" | "lsp_replace_symbol" => Payload::Edit {
            files: field("file_path").map(PathBuf::from).into_iter().collect(),
            cwd,
        },
        "view" | "ls" | "glob" | "grep" | "sourcegraph" | "fetch" | "agentic_fetch" | "todos"
        | "question" | "recall" | "job_output" | "job_list" | "job_kill" | "crush_info"
        | "crush_logs" | "lsp_diagnostics" | "lsp_references" | "lsp_restart" | "lsp_symbols"
        | "lsp_definition" | "lsp_call_hierarchy" | "list_mcp_resources" | "read_mcp_resource"
        | "agent_status" | "agent_stop" => Payload::Allow,
        _ => unclear("", cwd),
    }
}

/// Factory Droid. `Create` and `Edit` name their file; `ApplyPatch`, which
/// some models get in their place, sends the patch as `input`.
pub(crate) fn factory(value: &Value) -> Payload {
    if let Some(event) = event_name(value)
        && event != "PreToolUse"
    {
        return Payload::Allow;
    }
    let input = value.get("tool_input");
    let cwd = extract_cwd(value);
    let edit = |file: Option<PathBuf>, cwd| Payload::Edit {
        files: file.into_iter().collect(),
        cwd,
    };
    match value.get("tool_name").and_then(Value::as_str) {
        Some("Create" | "Edit") => edit(input.and_then(edited_file), cwd),
        Some("ApplyPatch") => {
            match input.and_then(|input| extract_command(input, &["input", "patch"])) {
                Some(patch) => Payload::Patch { patch, cwd },
                // A shape not seen before: save the project it runs in.
                None => edit(None, cwd),
            }
        }
        _ => claude(value),
    }
}

pub(crate) fn gemini(value: &Value) -> Payload {
    if let Some(event) = event_name(value)
        && event != "BeforeTool"
    {
        return Payload::Allow;
    }
    let payload = parse_tool(value, &["tool_name"], &["tool_input"]);
    in_folder(payload, value, "dir_path")
}

pub(crate) fn qwen(value: &Value) -> Payload {
    in_folder(claude(value), value, "directory")
}

/// Gemini CLI and Qwen Code can run a command in a folder other than the
/// session's. They name it in the tool's input and leave `cwd` alone.
fn in_folder(payload: Payload, value: &Value, key: &str) -> Payload {
    let folder = value
        .get("tool_input")
        .and_then(|input| input.get(key))
        .and_then(Value::as_str)
        .filter(|folder| !folder.is_empty());
    match (payload, folder) {
        (Payload::Command { command, cwd }, Some(folder)) => Payload::Command {
            command,
            cwd: Some(cwd.unwrap_or_default().join(folder)),
        },
        (payload, _) => payload,
    }
}

/// Cursor. Shell lines arrive from `beforeShellExecution`, file tools from
/// `preToolUse`. A user-level hook runs in `~/.cursor`, so a payload without
/// a `cwd` falls back to `workspace_roots`, never to the hook's own folder.
pub(crate) fn cursor(value: &Value) -> Payload {
    if let Some(event) = event_name(value)
        && event != "preToolUse"
        && event != "beforeShellExecution"
        && event != "PreToolUse"
    {
        return Payload::Allow;
    }
    let roots = workspace_roots(value);
    let cwd = extract_cwd(value).or_else(|| roots.first().cloned());
    if let Some(command) = value.get("command").and_then(Value::as_str) {
        return Payload::Command {
            command: command.to_string(),
            cwd,
        };
    }
    let Some(tool) = value
        .get("tool_name")
        .or_else(|| value.get("toolName"))
        .and_then(Value::as_str)
    else {
        return Payload::MissingCommand;
    };
    let raw = value.get("tool_input").or_else(|| value.get("toolInput"));
    // Some Cursor tools send their input as a JSON string.
    let input = match raw {
        Some(Value::String(text)) => serde_json::from_str::<Value>(text)
            .ok()
            .filter(Value::is_object),
        other => other.cloned(),
    };
    let field = |keys: &[&str]| {
        input
            .as_ref()
            .and_then(|input| extract_command(input, keys))
            .filter(|text| !text.is_empty())
    };
    if is_shell_tool(tool) {
        return match field(&["command", "cmd"]) {
            Some(command) => Payload::Command { command, cwd },
            None => Payload::MissingCommand,
        };
    }
    match tool {
        "Write" | "StrReplace" | "Delete" | "Edit" | "MultiEdit" | "EditNotebook" => {}
        "ApplyPatch" => {
            let patch = field(&["input", "patch"])
                .or_else(|| raw.and_then(Value::as_str).map(ToOwned::to_owned));
            if let Some(patch) = patch {
                return Payload::Patch { patch, cwd };
            }
        }
        _ => return Payload::Allow,
    }
    match field(&[
        "file_path",
        "path",
        "target_file",
        "target_notebook",
        "notebook_path",
    ]) {
        Some(file) => Payload::Edit {
            files: vec![PathBuf::from(file)],
            cwd,
        },
        // No file named: save every folder that is open.
        None if roots.len() > 1 => Payload::Roots { roots },
        None => Payload::Edit {
            files: Vec::new(),
            cwd,
        },
    }
}

fn workspace_roots(value: &Value) -> Vec<PathBuf> {
    value
        .get("workspace_roots")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|root| !root.is_empty())
        .map(PathBuf::from)
        .collect()
}

pub(super) fn parse_tool(value: &Value, tool_keys: &[&str], input_keys: &[&str]) -> Payload {
    let tool = tool_keys
        .iter()
        .find_map(|key| value.get(*key).and_then(Value::as_str));
    if tool.is_some_and(is_edit_tool) {
        return Payload::Edit {
            files: input_keys
                .iter()
                .find_map(|key| value.get(*key).and_then(edited_file))
                .into_iter()
                .collect(),
            cwd: extract_cwd(value),
        };
    }
    let Some(command) = input_keys
        .iter()
        .find_map(|key| value.get(*key).and_then(extract_any_command))
    else {
        return match tool {
            Some(tool) if is_shell_tool(tool) => Payload::MissingCommand,
            _ => Payload::Allow,
        };
    };
    let cwd = extract_cwd(value);
    if tool == Some("apply_patch") {
        return Payload::Patch {
            patch: command,
            cwd,
        };
    }
    Payload::Command { command, cwd }
}

/// The file-edit tools of Claude Code, Gemini CLI and Qwen Code.
fn is_edit_tool(tool: &str) -> bool {
    matches!(
        tool,
        "Edit"
            | "Write"
            | "MultiEdit"
            | "NotebookEdit"
            | "write_file"
            | "replace"
            | "edit"
            | "notebook_edit"
    )
}

fn edited_file(input: &Value) -> Option<PathBuf> {
    extract_command(input, &["file_path", "notebook_path"])
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

fn extract_any_command(input: &Value) -> Option<String> {
    extract_command(input, &["command", "cmd"]).or_else(|| input.as_str().map(ToOwned::to_owned))
}

pub(super) fn extract_command(value: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(command) = value.get(*key).and_then(Value::as_str) {
            return Some(command.to_string());
        }
    }
    None
}

pub(super) fn event_name(value: &Value) -> Option<&str> {
    value
        .get("hook_event_name")
        .or_else(|| value.get("hookEventName"))
        .and_then(Value::as_str)
}

pub(crate) fn extract_cwd(value: &Value) -> Option<PathBuf> {
    for pointer in [
        "/cwd",
        "/tool_input/cwd",
        "/input/cwd",
        "/workspace",
        "/worktree",
        "/workspaceRoot",
    ] {
        if let Some(cwd) = value.pointer(pointer).and_then(Value::as_str)
            && !cwd.is_empty()
        {
            return Some(PathBuf::from(cwd));
        }
    }
    value
        .get("workspacePaths")
        .and_then(Value::as_array)
        .and_then(|paths| paths.first())
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn is_shell_tool(tool: &str) -> bool {
    matches!(
        tool,
        "Bash"
            | "bash"
            | "shell"
            | "Shell"
            | "exec"
            | "exec_command"
            | "local_shell"
            | "terminal"
            | "run_shell_command"
            | "monitor"
            | "run_command"
            | "run_terminal_command"
            | "Execute"
            | "execute_bash"
    )
}

/// `~` and `~/x`, which some agents' tools expand themselves.
pub(super) fn from_home(path: &str) -> PathBuf {
    let rest = match path.strip_prefix('~') {
        Some("") => "",
        Some(rest) if rest.starts_with('/') => &rest[1..],
        _ => return PathBuf::from(path),
    };
    match std::env::var_os("HOME") {
        Some(home) => std::path::Path::new(&home).join(rest),
        None => PathBuf::from(path),
    }
}
