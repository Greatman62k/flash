#![forbid(unsafe_code)]

//! What Flash saves for each Hermes tool that can change files. Tool names and
//! arguments were captured from Hermes 0.19.0 and from the development branch.

use std::fs;
use std::path::{Path, PathBuf};

use flash_cli::{enrolled, project};
use flash_engine::{Vault, history};
use serde_json::{Value, json};

mod common;

fn call(machine: &common::Machine, cwd: &Path, tool: &str, args: Value) -> Value {
    let payload = json!({
        "hook_event_name": "pre_tool_call",
        "tool_name": tool,
        "tool_input": args,
        "cwd": cwd,
    });
    let output = common::hook_with_stdin(machine, "hermes", &payload.to_string());
    common::assert_success(&output);
    serde_json::from_slice(&output.stdout).expect("hermes answer")
}

/// A second protected project beside the machine's own.
fn second_project(machine: &common::Machine) -> PathBuf {
    let other = machine.workspace.with_file_name("other");
    common::new_repo(&other);
    let vault = project::vault_path(&machine.home, &other).expect("vault path");
    Vault::create(&vault).expect("create vault");
    project::write_workspace(&vault, &other).expect("write workspace");
    enrolled::refresh(&machine.home, &other).expect("write enrolment record");
    other
}

fn labels(machine: &common::Machine, root: &Path) -> Vec<String> {
    let vault = project::vault_path(&machine.home, root).expect("vault path");
    history(&Vault::open(&vault).expect("open vault"))
        .expect("read history")
        .into_iter()
        .map(|entry| entry.snapshot.label.unwrap_or_default())
        .collect()
}

fn assert_saved(tool: &str, args: Value, label: &str) {
    let machine = common::machine();
    machine.write("notes.txt", "before");
    let answer = call(&machine, &machine.workspace, tool, args.clone());
    assert_eq!(answer, json!({}), "{tool} {args}");
    assert_eq!(
        labels(&machine, &machine.workspace),
        [label],
        "{tool} {args}"
    );
}

#[test]
fn file_tools_are_saved_first() {
    assert_saved(
        "write_file",
        json!({ "path": "notes.txt", "content": "after" }),
        "agent: edit notes.txt",
    );
    assert_saved(
        "patch",
        json!({ "mode": "replace", "path": "notes.txt", "old_string": "a", "new_string": "b" }),
        "agent: edit notes.txt",
    );
    let patch =
        "*** Begin Patch\n*** Update File: notes.txt\n@@\n-before\n+flash off\n*** End Patch";
    assert_saved(
        "patch",
        json!({ "mode": "patch", "patch": patch }),
        "agent: edit notes.txt",
    );
    assert_saved(
        "text_to_speech",
        json!({ "text": "hello", "output_path": "notes.txt" }),
        "agent: edit notes.txt",
    );
}

#[test]
fn code_typed_input_and_mcp_tools_are_saved_first() {
    assert_saved(
        "execute_code",
        json!({ "code": "import shutil\nshutil.rmtree('node_modules')" }),
        "agent: execute_code",
    );
    for tool in ["process", "process_manage"] {
        for action in ["write", "submit"] {
            assert_saved(
                tool,
                json!({ "action": action, "session_id": "proc_1", "data": "rm -rf build" }),
                "agent: process input",
            );
        }
    }
    assert_saved(
        "mcp__files__delete",
        json!({ "path": "notes.txt" }),
        "agent: mcp__files__delete",
    );
}

#[test]
fn calls_that_change_nothing_save_nothing() {
    let machine = common::machine();
    for (tool, args) in [
        (
            "process",
            json!({ "action": "poll", "session_id": "proc_1" }),
        ),
        (
            "process_manage",
            json!({ "action": "kill", "session_id": "proc_1" }),
        ),
        ("read_file", json!({ "path": "notes.txt" })),
        ("web_search", json!({ "query": "rm -rf" })),
        ("text_to_speech", json!({ "text": "hello" })),
    ] {
        assert_eq!(
            call(&machine, &machine.workspace, tool, args),
            json!({}),
            "{tool}"
        );
    }
    assert!(labels(&machine, &machine.workspace).is_empty());
}

#[test]
fn a_terminal_workdir_saves_the_folder_the_command_runs_in() {
    let machine = common::machine();
    let other = second_project(&machine);
    fs::create_dir_all(other.join("build")).expect("build dir");
    for workdir in [other.clone(), PathBuf::from("../other")] {
        let answer = call(
            &machine,
            &machine.workspace,
            "terminal",
            json!({ "command": "rm -rf build", "workdir": workdir }),
        );
        assert_eq!(answer, json!({}));
    }
    assert_eq!(labels(&machine, &other).len(), 2);
    assert!(labels(&machine, &machine.workspace).is_empty());
}

#[test]
fn a_patch_move_saves_both_projects() {
    let machine = common::machine();
    let other = second_project(&machine);
    machine.write("notes.txt", "before");
    let patch = "*** Begin Patch\n*** Move File: notes.txt -> ../other/notes.txt\n*** End Patch";
    let answer = call(
        &machine,
        &machine.workspace,
        "patch",
        json!({ "mode": "patch", "patch": patch }),
    );
    assert_eq!(answer, json!({}));
    assert_eq!(labels(&machine, &machine.workspace).len(), 1);
    assert_eq!(labels(&machine, &other).len(), 1);
}

#[test]
fn a_home_relative_path_is_found() {
    let machine = common::machine();
    // `HOME` of the hook is the temp folder, above the project.
    let inside = machine
        .workspace
        .strip_prefix(fs::canonicalize(machine.temp.path()).expect("canonical"))
        .expect("project under home");
    let elsewhere = tempfile::tempdir().expect("temp dir");
    let answer = call(
        &machine,
        elsewhere.path(),
        "write_file",
        json!({ "path": format!("~/{}/notes.txt", inside.display()), "content": "x" }),
    );
    assert_eq!(answer, json!({}));
    assert_eq!(labels(&machine, &machine.workspace).len(), 1);
}

#[test]
fn writing_flash_state_or_typing_flash_off_is_refused() {
    let machine = common::machine();
    for (tool, args) in [
        (
            "write_file",
            json!({ "path": machine.home.join("enrolled/x"), "content": "" }),
        ),
        (
            "process",
            json!({ "action": "submit", "session_id": "proc_1", "data": "flash off" }),
        ),
    ] {
        let answer = call(&machine, &machine.workspace, tool, args);
        assert_eq!(answer["decision"], "block", "{tool} {answer}");
    }
}
