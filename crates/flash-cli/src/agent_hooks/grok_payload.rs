//! What a Grok Build tool call asks Flash to do.
//!
//! Flash's hook has no matcher, so it sees every tool, MCP tools included.
//! Only the tools known to change nothing are let through without a save.

use std::path::PathBuf;

use serde_json::Value;

use super::payload::{Payload, event_name, extract_command, extract_cwd, from_home, is_shell_tool};

pub(crate) fn parse(value: &Value) -> Payload {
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
    let input = value.get("toolInput").or_else(|| value.get("tool_input"));
    let cwd = extract_cwd(value);
    match tool {
        // `monitor` runs its command in a shell, in the background.
        _ if is_shell_tool(tool) || tool == "monitor" => {
            match input.and_then(|input| extract_command(input, &["command", "cmd"])) {
                Some(command) => Payload::Command { command, cwd },
                None => Payload::MissingCommand,
            }
        }
        "search_replace" | "write" | "hashline_edit" | "StrReplace" | "Write" | "Edit"
        | "MultiEdit" | "EditNotebook" => Payload::Edit {
            files: input.and_then(edited_file).into_iter().collect(),
            cwd,
        },
        // A sub-agent's own tool calls run this hook one by one.
        "read_file"
        | "hashline_read"
        | "list_dir"
        | "grep"
        | "hashline_grep"
        | "web_search"
        | "web_fetch"
        | "todo_write"
        | "spawn_subagent"
        | "get_command_or_subagent_output"
        | "kill_command_or_subagent"
        | "search_tool"
        | "ask_user_question"
        | "enter_plan_mode"
        | "exit_plan_mode"
        | "scheduler_create"
        | "scheduler_delete"
        | "scheduler_list"
        | "send_feedback"
        | "Read"
        | "Grep"
        | "Glob"
        | "LS"
        | "AwaitShell"
        | "AskQuestion"
        | "TodoWrite" => Payload::Allow,
        _ => Payload::Unclear {
            label: tool.to_string(),
            input: String::new(),
            cwd,
        },
    }
}

/// The file an edit names: `file_path`, or `path` in Grok's Cursor-style tools.
fn edited_file(input: &Value) -> Option<PathBuf> {
    ["file_path", "path", "target_notebook"]
        .iter()
        .find_map(|key| input.get(key).and_then(Value::as_str))
        .filter(|file| !file.is_empty())
        .map(from_home)
}
