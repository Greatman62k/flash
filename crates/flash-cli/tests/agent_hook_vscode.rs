#![forbid(unsafe_code)]

//! VS Code's Local harness. It reads the same `~/.copilot/hooks/flash.json` as
//! Copilot CLI, ignores the matcher, sends `tool_name` and `tool_input`, and
//! reads a decision only from `hookSpecificOutput`.

use std::fs;
use std::path::Path;
use std::process::Output;

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

fn call(machine: &common::Machine, tool: &str, input: Value) -> Output {
    let payload = json!({
        "timestamp": "2026-12-27T10:00:00.000Z",
        "hook_event_name": "PreToolUse",
        "session_id": "s",
        "tool_name": tool,
        "tool_input": input,
        "tool_use_id": "t",
        "cwd": machine.workspace,
    });
    common::hook_with_stdin(machine, "copilot", &payload.to_string())
}

fn denied(output: &Output) -> bool {
    serde_json::from_slice::<Value>(&output.stdout)
        .is_ok_and(|v| v["hookSpecificOutput"]["permissionDecision"] == "deny")
}

fn make_fifo(dir: &Path) {
    let status = std::process::Command::new("mkfifo")
        .arg(dir.join("pipe"))
        .status()
        .expect("run mkfifo");
    assert!(status.success());
}

/// Each call on a fresh machine, so one save cannot stand in for the next.
fn assert_saved(tool: &str, input: impl Fn(&Path) -> Value) {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    let output = call(&machine, tool, input(&machine.workspace));
    common::assert_success(&output);
    assert!(!denied(&output), "{tool}: {}", common::stdout(&output));
    assert!(common::snapshot_count(&machine) > before, "{tool}: no save");
}

#[test]
fn every_vscode_edit_tool_is_saved_first() {
    let file = |w: &Path| w.join("tracked.txt");
    assert_saved(
        "create_file",
        |w| json!({"filePath": file(w), "content": "x"}),
    );
    assert_saved(
        "replace_string_in_file",
        |w| json!({"filePath": file(w), "oldString": "a", "newString": "b"}),
    );
    assert_saved(
        "multi_replace_string_in_file",
        |w| json!({"replacements": [{"filePath": file(w), "oldString": "a", "newString": "b"}]}),
    );
    assert_saved(
        "insert_edit_into_file",
        |w| json!({"filePath": file(w), "code": "x"}),
    );
    assert_saved(
        "edit_notebook_file",
        |w| json!({"filePath": w.join("n.ipynb")}),
    );
    assert_saved("create_directory", |w| json!({"dirPath": w.join("new")}));
    assert_saved("apply_patch", |w| {
        json!({"input": format!(
            "*** Begin Patch\n*** Delete File: {}\n*** End Patch", file(w).display())})
    });
}

#[test]
fn every_vscode_tool_that_can_run_code_is_saved_first() {
    assert_saved("run_in_terminal", |_| json!({"command": "rm tracked.txt"}));
    assert_saved("send_to_terminal", |_| json!({"id": "1", "command": "yes"}));
    assert_saved("send_to_terminal", |_| json!({"id": "1", "command": ""}));
    assert_saved(
        "create_and_run_task",
        |w| json!({"workspaceFolder": w, "task": {"label": "l", "type": "shell", "command": "ls"}}),
    );
    assert_saved(
        "run_task",
        |w| json!({"workspaceFolder": w, "id": "shell: build"}),
    );
    assert_saved(
        "run_notebook_cell",
        |w| json!({"filePath": w.join("n.ipynb"), "cellId": "c"}),
    );
    assert_saved("runTests", |_| json!({}));
    assert_saved("mcp_files_delete", |_| json!({"path": "tracked.txt"}));
    assert_saved("some_new_tool", |_| json!({"command": "view"}));
}

#[test]
fn reading_tools_run_without_a_save() {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    for tool in [
        "read_file",
        "list_dir",
        "grep_search",
        "file_search",
        "get_errors",
        "manage_todo_list",
        "get_terminal_output",
        "memory",
    ] {
        let output = call(
            &machine,
            tool,
            json!({"filePath": "tracked.txt", "command": "view"}),
        );
        common::assert_success(&output);
        assert!(
            output.stdout.is_empty(),
            "{tool}: {}",
            common::stdout(&output)
        );
    }
    assert_eq!(common::snapshot_count(&machine), before);
}

#[test]
fn a_failed_save_is_denied_in_the_form_vscode_reads() {
    let machine = common::machine();
    make_fifo(&machine.workspace);
    let file = machine.workspace.join("tracked.txt");
    for (tool, input) in [
        ("run_in_terminal", json!({"command": "rm tracked.txt"})),
        ("replace_string_in_file", json!({"filePath": file})),
        (
            "run_task",
            json!({"workspaceFolder": machine.workspace, "id": "x"}),
        ),
        (
            "create_and_run_task",
            json!({"workspaceFolder": machine.workspace,
            "task": {"command": "rm", "args": ["tracked.txt"]}}),
        ),
    ] {
        let output = call(&machine, tool, input);
        assert_eq!(output.status.code(), Some(0), "{tool}");
        assert!(denied(&output), "{tool}: {}", common::stdout(&output));
    }
}

#[test]
fn a_task_cannot_switch_flash_off() {
    let machine = common::machine();
    let output = call(
        &machine,
        "create_and_run_task",
        json!({
        "workspaceFolder": machine.workspace,
        "task": {"command": "flash", "args": ["off"]}}),
    );
    assert!(denied(&output), "{}", common::stdout(&output));
}

#[test]
fn an_edit_cannot_turn_vscode_hooks_off() {
    let machine = common::machine();
    let settings = machine.workspace.join(".vscode/settings.json");
    for (tool, input) in [
        (
            "create_file",
            json!({"filePath": settings, "content": "{\"chat.useHooks\": false}"}),
        ),
        (
            "replace_string_in_file",
            json!({"filePath": settings,
            "oldString": "{", "newString": "{\"chat.hookFilesLocations\": {},"}),
        ),
    ] {
        let output = call(&machine, tool, input);
        assert!(denied(&output), "{tool}: {}", common::stdout(&output));
    }
    let output = call(
        &machine,
        "create_file",
        json!({"filePath": settings, "content": "{\"editor.tabSize\": 2}"}),
    );
    assert!(!denied(&output), "{}", common::stdout(&output));
}

#[test]
fn unreadable_input_is_denied_for_both_harnesses() {
    let machine = common::machine();
    let output = common::hook_with_stdin(&machine, "copilot", "{\"tool_name\":");
    assert_eq!(output.status.code(), Some(0));
    assert!(denied(&output), "{}", common::stdout(&output));
}

#[test]
fn a_warning_reaches_vscode_on_stdout() {
    let machine = common::machine();
    fs::write(machine.vault_root().join("DISABLED"), b"").expect("switch off");
    let output = call(
        &machine,
        "run_in_terminal",
        json!({"command": "rm tracked.txt"}),
    );
    common::assert_success(&output);
    let answer: Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert!(
        answer["systemMessage"]
            .as_str()
            .is_some_and(|t| t.contains("OFF")),
        "{answer}"
    );
    assert!(
        answer["hookSpecificOutput"]["permissionDecision"].is_null(),
        "{answer}"
    );
}

/// Only Copilot Chat's own storage marks a machine where VS Code would use the
/// hook; `flash setup` must find it without a `~/.copilot` folder.
#[test]
fn setup_finds_vscode_and_doctor_reports_what_stops_its_hooks() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    let user = home.join(".config/Code/User");
    fs::create_dir_all(user.join("globalStorage/github.copilot-chat")).expect("vscode");
    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    assert!(home.join(".copilot/hooks/flash.json").is_file());
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let problems = flash_cli::agent_hooks::doctor_problems(&home, exe);
    assert!(problems.is_empty(), "{problems:?}");

    for off in [
        "{\n  // mine\n  \"chat.useHooks\": false,\n}",
        "{\"chat.hookFilesLocations\": {\"~/.copilot/hooks\": false}}",
    ] {
        fs::write(user.join("settings.json"), off).expect("settings");
        let problems = flash_cli::agent_hooks::doctor_problems(&home, exe);
        assert!(
            problems.iter().any(|p| p.contains("VS Code")),
            "{off}: {problems:?}"
        );
    }
    fs::write(
        user.join("settings.json"),
        "{\n // \"chat.useHooks\": false\n}",
    )
    .expect("settings");
    assert!(flash_cli::agent_hooks::doctor_problems(&home, exe).is_empty());
}

#[test]
fn a_save_past_the_deadline_is_refused_in_the_form_vscode_reads() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let machine = common::machine();
    let payload = json!({"tool_name": "run_in_terminal",
        "tool_input": {"command": "rm tracked.txt"}, "cwd": machine.workspace});
    let mut child = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&machine.workspace)
        .env_clear()
        .env("HOME", machine.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_TRUST_DIR", &machine.home)
        .env("FLASH_HOOK_DEADLINE_MS", "0")
        .args(["hook", "--agent", "copilot"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn flash hook");
    // Held open, so the hook cannot finish before its deadline.
    let mut stdin = child.stdin.take().expect("stdin");
    stdin
        .write_all(payload.to_string().as_bytes())
        .expect("write");
    let output = child.wait_with_output().expect("wait");
    assert!(denied(&output), "{}", common::stdout(&output));
    drop(stdin);
}
