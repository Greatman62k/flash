#![forbid(unsafe_code)]

//! A call that may change something in the home folder that no snapshot holds
//! says so, for every agent.

use std::fs;

use serde_json::json;

#[allow(dead_code)] // Only part of the shared fixture is used here.
mod agent_hook_machine;
mod agent_hook_util;
mod common;

use agent_hook_machine::{Machine, machine};

/// In both messages: what was copied first, and what no snapshot covers.
const SAID: &str = "in your home folder";

/// A loose file in the home folder and one in a plain folder under it.
fn loose() -> Machine {
    let machine = machine();
    fs::create_dir_all(machine.home.join("Documents")).expect("dir");
    fs::write(machine.home.join("Documents/notes.txt"), "plan").expect("write");
    fs::write(machine.home.join("notes.txt"), "plan").expect("write");
    fs::write(machine.project.join("here.txt"), "code").expect("write");
    machine
}

/// What Claude Code is told about `line`, run from `cwd`.
fn told(machine: &Machine, cwd: &str, line: &str) -> String {
    let cwd = machine.home.join(cwd);
    let payload = json!({
        "tool_name": "Bash",
        "cwd": cwd,
        "tool_input": { "command": machine.line(line) }
    });
    let output = machine.hook("claude", &cwd, &payload);
    common::assert_success(&output);
    common::stdout(&output)
}

#[test]
fn a_change_in_a_plain_folder_of_the_home_folder_is_said() {
    let machine = loose();
    for (cwd, line) in [
        ("", "cd Documents && rm notes.txt"),
        ("Documents", "rm notes.txt"),
        ("project", "rm ~/notes.txt"),
        ("project", "rm $HOME/Documents/notes.txt"),
        ("project", "rm {home}/Documents/*.txt"),
        ("project", "rm ../notes.txt"),
        ("project", "echo x >> ~/notes.txt"),
        ("project", "mv here.txt ~/Documents/"),
        ("project", "find ~/Documents -name '*.txt' | xargs rm"),
        ("project", "bash -c 'rm ~/notes.txt'"),
    ] {
        let said = told(&machine, cwd, line);
        assert!(said.contains(SAID), "{cwd}: {line}\n{said}");
        assert!(said.contains("flash home restore"), "{cwd}: {line}\n{said}");
    }
}

#[test]
fn what_is_saved_only_read_or_not_there_is_not_warned_about() {
    let machine = loose();
    let other = machine.home.join("other");
    fs::create_dir_all(&other).expect("dir");
    common::new_repo(&other);
    fs::write(other.join("lib.rs"), "code").expect("write");
    for (cwd, line) in [
        ("", "ls Documents"),
        ("project", "cat ~/notes.txt"),
        ("project", "rm here.txt"),
        ("project", "rm ~/missing.txt"),
        ("project", "rm ~/other/lib.rs"),
        ("project", "echo x > /dev/null"),
        ("", "cd project && rm here.txt"),
        (
            "project",
            "export PATH=\"$HOME/Documents:$PATH\" && touch here.txt",
        ),
    ] {
        let said = told(&machine, cwd, line);
        assert!(!said.contains(SAID), "{cwd}: {line}\n{said}");
    }
}

#[test]
fn an_edit_of_an_unsaved_file_is_said() {
    let machine = loose();
    let edit = |path: std::path::PathBuf| {
        let input = json!({ "file_path": path, "content": "new" });
        let output = machine.claude("Write", &input);
        common::assert_success(&output);
        common::stdout(&output)
    };
    assert!(edit(machine.home.join("notes.txt")).contains(SAID));
    assert!(edit(machine.home.join("Documents/notes.txt")).contains(SAID));
    assert!(!edit(machine.project.join("here.txt")).contains(SAID));
    // A new file has nothing to lose.
    assert!(!edit(machine.home.join("new.txt")).contains(SAID));
}

#[test]
fn an_agent_without_messages_gets_it_on_stderr() {
    let machine = loose();
    let payload = json!({
        "tool_name": "run_shell_command",
        "cwd": machine.project,
        "tool_input": { "command": "rm ~/notes.txt" }
    });
    let output = machine.hook("gemini", &machine.project, &payload);
    common::assert_success(&output);
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains(SAID), "{said}");
}

#[test]
fn a_shell_left_in_a_plain_folder_is_remembered() {
    let machine = loose();
    let run = |command: &str| {
        let payload = json!({
            "hook_event_name": "PreToolUse",
            "session_id": "a",
            "tool_name": "run_in_terminal",
            "tool_input": { "command": command },
            "cwd": machine.project,
        });
        let output = machine.hook("copilot", &machine.project, &payload);
        common::assert_success(&output);
        common::stdout(&output)
    };
    assert!(!run("rm here.txt").contains(SAID));
    run("cd ../Documents");
    assert!(run("rm notes.txt").contains(SAID));
}
