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

pub(crate) fn gemini(value: &Value) -> Payload {
    if let Some(event) = event_name(value)
        && event != "BeforeTool"
    {
        return Payload::Allow;
    }
    parse_tool(value, &["tool_name"], &["tool_input"])
}

pub(crate) fn copilot(value: &Value) -> Payload {
    if let Some(event) = event_name(value)
        && event != "PreToolUse"
        && event != "preToolUse"
    {
        return Payload::Allow;
    }
    if let Some(tool) = value.get("toolName").and_then(Value::as_str) {
        if !is_shell_tool(tool) {
            return Payload::Allow;
        }
        let args = value.get("toolArgs");
        let command = match args {
            Some(Value::String(text)) => serde_json::from_str::<Value>(text)
                .ok()
                .and_then(|parsed| extract_command(&parsed, &["command", "cmd"])),
            Some(other) => extract_command(other, &["command", "cmd"]),
            None => None,
        };
        return match command {
            Some(command) => Payload::Command {
                command,
                cwd: extract_cwd(value),
            },
            None => Payload::MissingCommand,
        };
    }
    parse_tool(value, &["tool_name"], &["tool_input"])
}

pub(crate) fn cursor(value: &Value) -> Payload {
    if let Some(event) = event_name(value)
        && event != "preToolUse"
        && event != "beforeShellExecution"
        && event != "PreToolUse"
    {
        return Payload::Allow;
    }
    if let Some(command) = value.get("command").and_then(Value::as_str) {
        return Payload::Command {
            command: command.to_string(),
            cwd: extract_cwd(value),
        };
    }
    if let Some(tool) = value
        .get("tool_name")
        .or_else(|| value.get("toolName"))
        .and_then(Value::as_str)
    {
        if !is_shell_tool(tool) {
            return Payload::Allow;
        }
        let command = value
            .get("tool_input")
            .or_else(|| value.get("toolInput"))
            .and_then(|input| extract_command(input, &["command", "cmd"]));
        return match command {
            Some(command) => Payload::Command {
                command,
                cwd: extract_cwd(value),
            },
            None => Payload::MissingCommand,
        };
    }
    Payload::MissingCommand
}

pub(crate) fn antigravity(value: &Value) -> Payload {
    if let Some(event) = event_name(value)
        && event != "PreToolUse"
    {
        return Payload::Allow;
    }
    let Some(call) = value.get("toolCall") else {
        return Payload::MissingCommand;
    };
    let tool = call.get("name").and_then(Value::as_str).unwrap_or("");
    if !is_shell_tool(tool) {
        return Payload::Allow;
    }
    let command = call
        .get("args")
        .and_then(|args| extract_command(args, &["CommandLine", "command", "cmd"]));
    match command {
        Some(command) => Payload::Command {
            command,
            cwd: extract_cwd(value),
        },
        None => Payload::MissingCommand,
    }
}

pub(crate) fn grok(value: &Value) -> Payload {
    if let Some(event) = event_name(value)
        && event != "PreToolUse"
        && event != "pre_tool_use"
    {
        return Payload::Allow;
    }
    let Some(tool) = value
        .get("toolName")
        .or_else(|| value.get("tool_name"))
        .and_then(Value::as_str)
    else {
        return Payload::Allow;
    };
    if !is_shell_tool(tool) {
        return Payload::Allow;
    }
    let input = value.get("toolInput").or_else(|| value.get("tool_input"));
    match input.and_then(|input| extract_command(input, &["command", "cmd"])) {
        Some(command) => Payload::Command {
            command,
            cwd: extract_cwd(value),
        },
        None => Payload::MissingCommand,
    }
}

pub(crate) fn hermes(value: &Value) -> Payload {
    if let Some(event) = event_name(value)
        && event != "pre_tool_call"
        && event != "PreToolUse"
    {
        return Payload::Allow;
    }
    let Some(tool) = value.get("tool_name").and_then(Value::as_str) else {
        return Payload::Allow;
    };
    if !is_shell_tool(tool) {
        return Payload::Allow;
    }
    match value
        .get("tool_input")
        .and_then(|input| extract_command(input, &["command", "cmd"]))
    {
        Some(command) => Payload::Command {
            command,
            cwd: extract_cwd(value),
        },
        None => Payload::MissingCommand,
    }
}

fn parse_tool(value: &Value, tool_keys: &[&str], input_keys: &[&str]) -> Payload {
    let tool = tool_keys
        .iter()
        .find_map(|key| value.get(*key).and_then(Value::as_str));
    let Some(command) = input_keys
        .iter()
        .find_map(|key| value.get(*key).and_then(extract_any_command))
    else {
        return match tool {
            Some(tool) if is_shell_tool(tool) => Payload::MissingCommand,
            _ => Payload::Allow,
        };
    };
    Payload::Command {
        command,
        cwd: extract_cwd(value),
    }
}

fn extract_any_command(input: &Value) -> Option<String> {
    extract_command(input, &["command", "cmd"]).or_else(|| input.as_str().map(ToOwned::to_owned))
}

fn extract_command(value: &Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(command) = value.get(*key).and_then(Value::as_str) {
            return Some(command.to_string());
        }
    }
    None
}

fn event_name(value: &Value) -> Option<&str> {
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
            | "run_command"
            | "run_terminal_command"
            | "Execute"
            | "execute_bash"
    )
}
