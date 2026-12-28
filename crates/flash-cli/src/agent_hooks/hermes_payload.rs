//! What a Hermes tool call asks Flash to do.
//!
//! The Flash plugin passes every tool that can change files, with `cwd` set to
//! the folder the session's tools work in.

use std::path::PathBuf;

use serde_json::Value;

use super::payload::{Payload, event_name, extract_command, extract_cwd, from_home, is_shell_tool};

pub(crate) fn parse(value: &Value) -> Payload {
    if let Some(event) = event_name(value)
        && event != "pre_tool_call"
        && event != "PreToolUse"
    {
        return Payload::Allow;
    }
    let Some(tool) = value.get("tool_name").and_then(Value::as_str) else {
        return Payload::Allow;
    };
    let input = value.get("tool_input").unwrap_or(&Value::Null);
    let field = |key: &str| {
        input
            .get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
    };
    let cwd = extract_cwd(value);
    let edit = |file: &str, cwd| Payload::Edit {
        files: vec![from_home(file)],
        cwd,
    };
    let unclear = |label: &str, input: &str, cwd| Payload::Unclear {
        label: label.to_string(),
        input: input.to_string(),
        cwd,
    };
    match tool {
        "write_file" => match field("path") {
            Some(path) => edit(path, cwd),
            None => unclear(tool, "", cwd),
        },
        "patch" => match (field("mode"), field("patch"), field("path")) {
            (Some("patch"), Some(patch), _) => Payload::Patch {
                patch: patch.to_string(),
                cwd,
            },
            (_, _, Some(path)) => edit(path, cwd),
            _ => unclear(tool, "", cwd),
        },
        // The code is Python, so it is not read as shell input. Its own tool
        // calls come through here one by one.
        "execute_code" => unclear(tool, "", cwd),
        // `process_manage` is the name on Hermes's development branch.
        "process" | "process_manage" => match field("action") {
            Some("write" | "submit") => unclear("process input", field("data").unwrap_or(""), cwd),
            _ => Payload::Allow,
        },
        "text_to_speech" => match field("output_path") {
            Some(path) => edit(path, cwd),
            None => Payload::Allow,
        },
        _ if tool.starts_with("mcp_") => unclear(tool, "", cwd),
        _ if is_shell_tool(tool) => match extract_command(input, &["command", "cmd"]) {
            Some(command) => Payload::Command {
                command,
                cwd: in_workdir(cwd, field("workdir")),
            },
            None => Payload::MissingCommand,
        },
        _ => Payload::Allow,
    }
}

/// The folder a terminal command runs in: its `workdir`, if it names one.
fn in_workdir(cwd: Option<PathBuf>, workdir: Option<&str>) -> Option<PathBuf> {
    match (cwd, workdir.map(from_home)) {
        (Some(base), Some(dir)) => Some(base.join(dir)),
        (base, dir) => dir.or(base),
    }
}
