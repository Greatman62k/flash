#![forbid(unsafe_code)]

//! VS Code and Copilot keep one shell, and name only the session's folder.

use std::path::Path;
use std::process::Output;

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

fn run(machine: &common::Machine, session: &str, cwd: &Path, command: &str) -> Output {
    let payload = json!({
        "hook_event_name": "PreToolUse",
        "session_id": session,
        "tool_name": "run_in_terminal",
        "tool_input": {"command": command},
        "cwd": cwd,
    });
    let output = common::hook_with_stdin(machine, "copilot", &payload.to_string());
    common::assert_success(&output);
    output
}

fn said(output: &Output) -> String {
    serde_json::from_slice::<Value>(&output.stdout)
        .ok()
        .and_then(|v| v["systemMessage"].as_str().map(ToOwned::to_owned))
        .unwrap_or_default()
}

#[test]
fn a_later_line_saves_the_folder_an_earlier_cd_left_the_shell_in() {
    let machine = common::machine();
    let other = machine.other_project();
    let here = machine.workspace.clone();
    run(&machine, "a", &here, "cd ../other");
    let before = machine.saves_in(&other);

    run(&machine, "b", &here, "rm notes.txt");
    assert_eq!(machine.saves_in(&other), before, "another session's shell");
    run(&machine, "a", &here, "ls");
    assert_eq!(machine.saves_in(&other), before, "a read needs no save");

    let output = run(&machine, "a", &here, "rm notes.txt");
    assert!(machine.saves_in(&other) > before);
    assert!(!said(&output).contains("could not work out"));
}

#[test]
fn a_cd_that_cannot_be_read_is_warned_about() {
    let machine = common::machine();
    let here = machine.workspace.clone();
    run(&machine, "a", &here, "cd \"$SOMEWHERE\"");
    assert!(said(&run(&machine, "a", &here, "rm notes.txt")).contains("could not work out"));
    assert!(!said(&run(&machine, "a", &here, "ls")).contains("could not work out"));
    assert!(!said(&run(&machine, "b", &here, "rm notes.txt")).contains("could not work out"));
    run(&machine, "c", &here, "mkdir new && cd new");
    assert!(!said(&run(&machine, "c", &here, "rm x")).contains("could not work out"));
}

#[test]
fn deleting_in_an_unsaved_home_folder_is_warned_about() {
    let machine = common::machine();
    let home = machine.temp.path().to_path_buf();
    assert!(said(&run(&machine, "a", &home, "rm notes.txt")).contains("home folder"));
    assert!(said(&run(&machine, "b", &home, "echo x > notes.txt")).contains("home folder"));
    assert!(!said(&run(&machine, "c", &home, "ls")).contains("home folder"));
    let here = machine.workspace.clone();
    assert!(!said(&run(&machine, "d", &here, "rm notes.txt")).contains("home folder"));
}
