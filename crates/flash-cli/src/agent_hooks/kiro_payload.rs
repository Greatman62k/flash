//! What a Kiro tool call asks Flash to do.
//!
//! Flash's hook matches every tool, so only the tools known to change nothing
//! are let through without a save. The names are Kiro's V3 ones and V2's.

use serde_json::Value;

use super::payload::{Payload, event_name, extract_command, extract_cwd, from_home, is_shell_tool};

pub(crate) fn parse(value: &Value) -> Payload {
    if let Some(event) = event_name(value)
        && event != "PreToolUse"
        && event != "preToolUse"
    {
        return Payload::Allow;
    }
    let tool = value.get("tool_name").and_then(Value::as_str);
    let input = value.get("tool_input").unwrap_or(&Value::Null);
    let field = |key: &str| {
        input
            .get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
    };
    // A command can run somewhere other than the project.
    let cwd = match (extract_cwd(value), field("cwd").map(from_home)) {
        (Some(base), Some(dir)) => Some(base.join(dir)),
        (base, dir) => dir.or(base),
    };
    let unclear = |label: &str, cwd| Payload::Unclear {
        label: label.to_string(),
        input: String::new(),
        cwd,
    };
    let Some(tool) = tool else {
        return unclear("tool call", cwd);
    };
    let command = extract_command(input, &["command", "cmd"]);
    match tool {
        _ if is_shell_tool(tool) || tool == "execute_pwsh" => match command {
            Some(command) => Payload::Command { command, cwd },
            None => Payload::MissingCommand,
        },
        // The IDE's background processes: `start` carries a command.
        "control_bash_process" => match (command, field("action")) {
            (Some(command), _) => Payload::Command { command, cwd },
            (None, Some("stop")) => Payload::Allow,
            (None, _) => unclear(tool, cwd),
        },
        "fs_write" | "write" | "fs_append" | "str_replace" | "delete_file" => Payload::Edit {
            files: ["path", "targetFile", "file_path"]
                .iter()
                .find_map(|key| field(key))
                .map(from_home)
                .into_iter()
                .collect(),
            cwd,
        },
        "read_file" | "read_files" | "list_directory" | "file_search" | "grep_search"
        | "read_code" | "fs_read" | "read" | "thinking" | "todo" | "grep" | "glob"
        | "web_fetch" | "web_search" | "remote_web_search" | "introspect" | "disclose_context"
        | "todo_list" | "get_process_output" | "list_processes" => Payload::Allow,
        _ => unclear(tool, cwd),
    }
}
