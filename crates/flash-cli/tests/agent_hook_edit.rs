#![forbid(unsafe_code)]

//! An agent's own file-edit tools: the project is saved before they write.

use std::io::Write;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

mod common;

fn hook(machine: &common::Machine, agent: &str, tool: &str, tool_input: Value) -> Output {
    let event = if agent == "gemini" {
        "BeforeTool"
    } else {
        "PreToolUse"
    };
    let input = json!({
        "hook_event_name": event,
        "tool_name": tool,
        "cwd": machine.workspace,
        "tool_input": tool_input
    })
    .to_string();
    let mut child = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&machine.workspace)
        .env_clear()
        .env("HOME", machine.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_TRUST_DIR", &machine.home)
        .args(["hook", "--agent", agent])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn flash hook");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write hook input");
    child.wait_with_output().expect("wait for flash hook")
}

fn labels(machine: &common::Machine) -> Vec<String> {
    machine
        .snapshots()
        .iter()
        .filter_map(|entry| entry.snapshot.label.clone())
        .collect()
}

#[test]
fn each_edit_tool_is_saved_first() {
    for (agent, tool, key) in [
        ("claude", "Edit", "file_path"),
        ("claude", "Write", "file_path"),
        ("claude", "MultiEdit", "file_path"),
        ("claude", "NotebookEdit", "notebook_path"),
        ("gemini", "write_file", "file_path"),
        ("gemini", "replace", "file_path"),
        ("qwen", "write_file", "file_path"),
        ("qwen", "edit", "file_path"),
        ("qwen", "notebook_edit", "notebook_path"),
    ] {
        let machine = common::machine();
        machine.write("notes.txt", "before");
        let target = machine.path("notes.txt");
        let output = hook(&machine, agent, tool, json!({ key: target }));
        common::assert_success(&output);
        assert!(
            labels(&machine)
                .first()
                .is_some_and(|label| label.starts_with("agent: edit ")),
            "{agent} {tool}: {:?}",
            labels(&machine)
        );
    }
}

#[test]
fn a_codex_patch_is_saved_first() {
    let machine = common::machine();
    machine.write("notes.txt", "before");
    let patch = "*** Begin Patch\n*** Delete File: notes.txt\n*** End Patch\n";
    let output = hook(
        &machine,
        "codex",
        "apply_patch",
        json!({ "command": patch }),
    );
    common::assert_success(&output);
    assert!(
        labels(&machine)
            .first()
            .is_some_and(|label| label.starts_with("agent: edit ")),
        "{:?}",
        labels(&machine)
    );
}

#[test]
fn an_edit_in_a_folder_that_does_not_exist_yet_is_saved() {
    let machine = common::machine();
    let target = machine.path("new/deeper/file.txt");
    let output = hook(&machine, "claude", "Write", json!({ "file_path": target }));
    common::assert_success(&output);
    assert_eq!(labels(&machine).len(), 1);
}

#[test]
fn reading_a_file_saves_nothing() {
    let machine = common::machine();
    let target = machine.path("notes.txt");
    let output = hook(&machine, "claude", "Read", json!({ "file_path": target }));
    common::assert_success(&output);
    assert!(labels(&machine).is_empty());
}

#[test]
fn an_edit_may_not_write_flash_state() {
    let machine = common::machine();
    let marker = machine.vault_root().join("DISABLED");
    let output = hook(&machine, "claude", "Write", json!({ "file_path": marker }));
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(!marker.exists());
}

#[test]
fn undo_brings_back_what_an_edit_replaced() {
    let machine = common::machine();
    machine.write("notes.txt", "before");
    let target = machine.path("notes.txt");
    common::assert_success(&hook(
        &machine,
        "claude",
        "Write",
        json!({ "file_path": target }),
    ));
    machine.write("notes.txt", "after");
    common::assert_success(&machine.flash("none", &["undo", "--yes"]));
    assert_eq!(machine.read("notes.txt"), "before");
}
