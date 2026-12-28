//! What a tool call from VS Code's Local harness asks Flash to do.
//!
//! Local ignores the hook's matcher, so every tool arrives here and only those
//! known to change nothing in a project are let through without a save. Names
//! and arguments are the ones in VS Code's tool schemas.

use std::path::PathBuf;

use serde_json::Value;

use super::payload::{Payload, extract_command, extract_cwd, is_shell_tool};

pub(super) fn parse(tool: &str, value: &Value) -> Payload {
    let input = value.get("tool_input").unwrap_or(&Value::Null);
    let text = |key: &str| input.get(key).and_then(Value::as_str);
    let path = |key: &str| text(key).filter(|path| !path.is_empty()).map(PathBuf::from);
    // The task tools say which workspace folder they run in.
    let cwd = path("workspaceFolder").or_else(|| extract_cwd(value));
    let command = extract_command(input, &["command", "cmd"]);
    let edit = |files: Vec<PathBuf>, cwd| Payload::Edit { files, cwd };
    let unclear = |typed: String, cwd| Payload::Unclear {
        label: tool.to_string(),
        input: typed,
        cwd,
    };
    match tool {
        // Text typed at a prompt can confirm anything, so it is always saved.
        "send_to_terminal" => match command {
            Some(command) => Payload::SaveThenCommand {
                files: Vec::new(),
                command,
                cwd,
            },
            None => Payload::MissingCommand,
        },
        // Writes `.vscode/tasks.json` and then runs the task.
        "create_and_run_task" => match input.get("task").and_then(task_line) {
            Some(command) => Payload::SaveThenCommand {
                files: vec![PathBuf::from(".vscode/tasks.json")],
                command,
                cwd,
            },
            None => Payload::MissingCommand,
        },
        _ if tool == "run_in_terminal" || is_shell_tool(tool) => match command {
            Some(command) => Payload::Command { command, cwd },
            None => Payload::MissingCommand,
        },
        "create_file"
        | "replace_string_in_file"
        | "insert_edit_into_file"
        | "edit_notebook_file" => edit(path("filePath").into_iter().collect(), cwd),
        "multi_replace_string_in_file" => edit(replaced_files(input), cwd),
        "create_directory" => edit(path("dirPath").into_iter().collect(), cwd),
        "apply_patch" => match text("input") {
            Some(patch) => Payload::Patch {
                patch: patch.to_string(),
                cwd,
            },
            None => edit(Vec::new(), cwd),
        },
        _ if changes_nothing(tool) => Payload::Allow,
        _ => unclear(command.unwrap_or_default(), cwd),
    }
}

/// Tools that read, or that write only VS Code's own state.
fn changes_nothing(tool: &str) -> bool {
    matches!(
        tool,
        "read_file"
            | "view_image"
            | "list_dir"
            | "file_search"
            | "grep_search"
            | "semantic_search"
            | "search_workspace_symbols"
            | "vscode_listCodeUsages"
            | "get_errors"
            | "get_changed_files"
            | "read_project_structure"
            | "get_vscode_api"
            | "copilot_getNotebookSummary"
            | "read_notebook_cell_output"
            | "fetch_webpage"
            | "github_repo"
            | "github_text_search"
            | "test_search"
            | "testFailure"
            | "get_terminal_output"
            | "kill_terminal"
            | "terminal_selection"
            | "terminal_last_command"
            | "get_task_output"
            | "manage_todo_list"
            | "task_complete"
            | "memory"
            | "resolve_memory_file_uri"
            | "tool_search"
            | "vscode_askQuestions"
    )
}

fn replaced_files(input: &Value) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = input
        .get("replacements")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|replacement| replacement.get("filePath")?.as_str())
        .map(PathBuf::from)
        .collect();
    files.dedup();
    files
}

/// A task's command and arguments as one shell line.
fn task_line(task: &Value) -> Option<String> {
    let command = task.get("command")?.as_str()?;
    let args = task
        .get("args")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(quoted);
    Some(
        std::iter::once(command.to_string())
            .chain(args)
            .collect::<Vec<_>>()
            .join(" "),
    )
}

fn quoted(arg: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "-_./=:,+@".contains(c);
    if !arg.is_empty() && arg.chars().all(plain) {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}
