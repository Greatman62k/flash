//! What an Amp tool call asks Flash to do.
//!
//! Amp's plugin runs for every tool that runs on this machine, MCP and plugin
//! tools included. Only the tools known to change nothing are let through
//! without a save. Tools on Amp's servers run no plugin.

use std::path::PathBuf;

use serde_json::Value;

use super::payload::{Payload, claude, event_name, extract_command, extract_cwd};

pub(crate) fn parse(value: &Value) -> Payload {
    if let Some(event) = event_name(value)
        && event != "PreToolUse"
    {
        return Payload::Allow;
    }
    let Some(tool) = value.get("tool_name").and_then(Value::as_str) else {
        return Payload::Allow;
    };
    let input = value.get("tool_input").unwrap_or(&Value::Null);
    let cwd = extract_cwd(value);
    match tool {
        // The plugin lists every file an edit will touch as `files`.
        "Edit" | "Write" => match input.get("files").and_then(Value::as_array) {
            Some(files) => Payload::Edit {
                files: files
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|file| !file.is_empty())
                    .map(PathBuf::from)
                    .collect(),
                cwd,
            },
            None => claude(value),
        },
        // The plugin sends a shell tool it can read as `Bash`.
        "Bash" | "shell_command" => match extract_command(input, &["command", "cmd"]) {
            Some(command) => Payload::Command { command, cwd },
            None => Payload::MissingCommand,
        },
        "Read"
        | "Grep"
        | "glob"
        | "Glob"
        | "get_diagnostics"
        | "view_media"
        | "web_search"
        | "read_web_page"
        | "search_documents"
        | "get_document"
        | "search_amp_documentation"
        | "find_thread"
        | "read_thread"
        | "ask_context_window"
        | "shell_command_status"
        | "shell_command_kill" => Payload::Allow,
        _ => Payload::Unclear {
            label: tool.to_string(),
            input: String::new(),
            cwd,
        },
    }
}
