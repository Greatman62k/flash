#![forbid(unsafe_code)]

//! What Flash saves for each Grok Build tool. Names and arguments were
//! captured from Grok 1.0.116.

use std::fs;

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

fn call(machine: &common::Machine, tool: &str, input: Value) -> Value {
    let payload = json!({
        "hookEventName": "PreToolUse",
        "hook_event_name": "PreToolUse",
        "sessionId": "s",
        "cwd": machine.workspace,
        "workspaceRoot": machine.workspace,
        "toolName": tool,
        "tool_name": tool,
        "toolInput": input,
        "toolInputTruncated": false,
    });
    let output = common::hook_with_stdin(machine, "grok", &payload.to_string());
    common::assert_success(&output);
    if output.stdout.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(&output.stdout).expect("grok answer")
}

fn assert_saved(tool: &str, input: Value, label: &str) {
    let machine = common::machine();
    machine.write("notes.txt", "before");
    let answer = call(&machine, tool, input);
    assert_ne!(answer["decision"], "deny", "{tool}: {answer}");
    let newest = machine
        .snapshots()
        .first()
        .and_then(|entry| entry.snapshot.label.clone())
        .unwrap_or_default();
    assert_eq!(newest, label, "{tool}");
}

#[test]
fn edits_and_monitor_commands_are_saved_first() {
    for tool in ["write", "search_replace", "hashline_edit"] {
        assert_saved(
            tool,
            json!({ "file_path": "notes.txt" }),
            "agent: edit notes.txt",
        );
    }
    // The Cursor-style tools name the file in `path`.
    assert_saved(
        "StrReplace",
        json!({ "path": "notes.txt" }),
        "agent: edit notes.txt",
    );
    assert_saved(
        "monitor",
        json!({ "command": "rm -rf build", "description": "d" }),
        "agent: rm -rf build",
    );
}

#[test]
fn mcp_and_unknown_tools_are_saved_first() {
    for tool in ["files__remove", "use_tool", "workflow", "a_later_tool"] {
        assert_saved(tool, json!({}), &format!("agent: {tool}"));
    }
}

#[test]
fn tools_that_change_nothing_save_nothing() {
    let machine = common::machine();
    for tool in [
        "read_file",
        "list_dir",
        "grep",
        "todo_write",
        "spawn_subagent",
        "get_command_or_subagent_output",
        "kill_command_or_subagent",
        "search_tool",
        "ask_user_question",
        "scheduler_list",
    ] {
        let answer = call(&machine, tool, json!({}));
        assert_ne!(answer["decision"], "deny", "{tool}: {answer}");
    }
    assert_eq!(common::snapshot_count(&machine), 0);
}

#[test]
fn an_edit_of_flash_state_is_refused() {
    let machine = common::machine();
    let state = machine.home.join("enrolled/x");
    let answer = call(&machine, "write", json!({ "file_path": state }));
    assert_eq!(answer["decision"], "deny", "{answer}");
}

#[test]
fn setup_matches_every_tool_and_doctor_reports_the_old_matcher() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".grok")).expect("grok dir");
    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_flash"));
    let setup = || {
        let args = ["setup", "--no-service"];
        let output = agent_hook_util::run_flash(&home, &flash_home, &trust_dir, "n\n", &args);
        common::assert_success(&output);
    };
    setup();
    let path = home.join(".grok/hooks/flash-guard.json");
    let text = fs::read_to_string(&path).expect("grok hook");
    let mut hooks: Value = serde_json::from_str(&text).expect("json");
    let group = &hooks["hooks"]["PreToolUse"][0];
    assert!(group.get("matcher").is_none(), "{group}");

    hooks["hooks"]["PreToolUse"][0]["matcher"] = json!("Bash");
    fs::write(&path, hooks.to_string()).expect("write old hook");
    let problems = flash_cli::agent_hooks::doctor_problems(&home, exe);
    assert!(
        problems.iter().any(|p| p.contains("out of date")),
        "{problems:?}"
    );
    setup();
    assert!(flash_cli::agent_hooks::doctor_problems(&home, exe).is_empty());
}
