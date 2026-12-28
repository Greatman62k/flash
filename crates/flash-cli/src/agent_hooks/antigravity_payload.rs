//! What an Antigravity tool call asks Flash to do.
//!
//! Flash's hook matches every tool. Antigravity builds name their edit tools
//! differently (`write_to_file` and `replace_file_content` in one, `write_file`
//! and `edit_file` in Google's docs), so only the tools known to change nothing
//! are let through without a save.

use serde_json::Value;

use super::payload::{Payload, event_name, extract_command, extract_cwd, from_home, is_shell_tool};

pub(crate) fn parse(value: &Value) -> Payload {
    if let Some(event) = event_name(value)
        && event != "PreToolUse"
    {
        return Payload::Allow;
    }
    let Some(call) = value.get("toolCall") else {
        return Payload::MissingCommand;
    };
    let tool = call.get("name").and_then(Value::as_str).unwrap_or("");
    let args = call.get("args").unwrap_or(&Value::Null);
    let field = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
    };
    // A command or script can run somewhere other than the project.
    let cwd = match (extract_cwd(value), field("Cwd").map(from_home)) {
        (Some(base), Some(dir)) => Some(base.join(dir)),
        (base, dir) => dir.or(base),
    };
    let unclear = |label: &str, input: &str, cwd| Payload::Unclear {
        label: label.to_string(),
        input: input.to_string(),
        cwd,
    };
    match tool {
        _ if is_shell_tool(tool) => {
            match extract_command(args, &["CommandLine", "command", "cmd"]) {
                Some(command) => Payload::Command { command, cwd },
                None => Payload::MissingCommand,
            }
        }
        "write_to_file"
        | "replace_file_content"
        | "multi_replace_file_content"
        | "sed_file"
        | "write_file"
        | "edit_file"
        | "code_action"
        | "notebook_edit" => Payload::Edit {
            files: field("TargetFile")
                .or_else(|| field("Path"))
                .map(from_home)
                .into_iter()
                .collect(),
            cwd,
        },
        // `send_input` types into a command that is still running.
        "manage_task" => match field("Action") {
            Some("list" | "status" | "kill") => Payload::Allow,
            _ => unclear("task input", field("Input").unwrap_or(""), cwd),
        },
        "view_file"
        | "read_file"
        | "list_dir"
        | "grep_search"
        | "find_by_name"
        | "search_web"
        | "read_url_content"
        | "ask_question"
        | "list_resources"
        | "read_resource"
        | "list_skills"
        | "lookup_skill"
        | "lookup_skills"
        | "get_skill_resources" => Payload::Allow,
        _ => unclear(tool, "", cwd),
    }
}
