//! Copilot's hook payloads: the CLI's own, and VS Code's Local harness, which
//! reads the same hook file.

use std::path::PathBuf;

use serde_json::Value;

use super::payload::{
    Payload, event_name, extract_command, extract_cwd, is_shell_tool, parse_tool,
};
use super::vscode_payload;

pub(crate) fn copilot(value: &Value) -> Payload {
    if let Some(event) = event_name(value)
        && event != "PreToolUse"
        && event != "preToolUse"
    {
        return Payload::Allow;
    }
    if let Some(tool) = value.get("toolName").and_then(Value::as_str) {
        return copilot_tool(tool, value);
    }
    // VS Code's Local harness.
    if let Some(tool) = value.get("tool_name").and_then(Value::as_str) {
        return vscode_payload::parse(tool, value);
    }
    parse_tool(value, &["tool_name"], &["tool_input"])
}

/// Copilot CLI's own payload. `toolArgs` is an object, or that object as a
/// JSON string; `apply_patch` sends the patch itself as the string.
fn copilot_tool(tool: &str, value: &Value) -> Payload {
    let raw = value.get("toolArgs");
    let args = match raw {
        Some(Value::String(text)) => serde_json::from_str::<Value>(text)
            .ok()
            .filter(Value::is_object),
        other => other.cloned(),
    };
    let field = |keys: &[&str]| args.as_ref().and_then(|args| extract_command(args, keys));
    let cwd = extract_cwd(value);
    let edit = |file: Option<String>, cwd| Payload::Edit {
        files: file.into_iter().map(PathBuf::from).collect(),
        cwd,
    };
    match tool {
        "create" | "edit" => edit(field(&["path", "file_path"]), cwd),
        "apply_patch" => match field(&["input", "patch"])
            .or_else(|| raw.and_then(Value::as_str).map(ToOwned::to_owned))
        {
            Some(patch) => Payload::Patch { patch, cwd },
            // A shape not seen before: save the project it runs in.
            None => edit(None, cwd),
        },
        _ if is_shell_tool(tool) => match field(&["command", "cmd"]) {
            Some(command) => Payload::Command { command, cwd },
            None => Payload::MissingCommand,
        },
        _ => Payload::Allow,
    }
}
