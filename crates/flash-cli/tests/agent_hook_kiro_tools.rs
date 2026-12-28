#![forbid(unsafe_code)]

//! Kiro beyond plain shell commands: file edits, a command's own `cwd`, tools
//! Flash does not know, and the hook entry's time limit.
//!
//! Tool and argument names are the Kiro V3 ones: the IDs are on
//! <https://kiro.dev/docs/cli/v3/migration-guide/>, and the argument names are
//! those third parties report from the V3 engine. None was captured here.

use std::fs;
use std::path::Path;
use std::process::Output;

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

fn hook(machine: &common::Machine, tool: &str, input: Value) -> Output {
    let payload = json!({
        "hook_event_name": "PreToolUse",
        "cwd": machine.workspace,
        "session_id": "kiro-session-1",
        "tool_name": tool,
        "tool_input": input
    })
    .to_string();
    common::hook_with_stdin(machine, "kiro", &payload)
}

fn allow(machine: &common::Machine, tool: &str, input: Value) {
    let output = hook(machine, tool, input);
    common::assert_success(&output);
    assert_eq!(common::stdout(&output), "", "{tool}");
}

fn deny(machine: &common::Machine, tool: &str, input: Value) -> String {
    let output = hook(machine, tool, input.clone());
    assert_eq!(output.status.code(), Some(2), "{tool} {input}");
    common::stderr(&output)
}

#[test]
fn every_tool_that_can_change_files_is_saved_first() {
    for (tool, input) in [
        ("fs_write", json!({"path": "f.txt", "text": "x"})),
        ("fs_append", json!({"path": "f.txt", "text": "x"})),
        (
            "str_replace",
            json!({"path": "f.txt", "oldStr": "a", "newStr": "b"}),
        ),
        ("delete_file", json!({"targetFile": "f.txt"})),
        ("code", json!({})),
        ("invoke_subagent", json!({})),
        (
            "control_bash_process",
            json!({"action": "start", "command": "rm f.txt"}),
        ),
        ("execute_pwsh", json!({"command": "rm f.txt"})),
        ("mcp_files_delete", json!({})),
        ("a_tool_added_next_year", json!({})),
    ] {
        let machine = common::machine();
        machine.write("f.txt", "unsaved work\n");
        let before = machine.snapshots().len();
        allow(&machine, tool, input.clone());
        assert!(
            machine.snapshots().len() > before,
            "no save for {tool} {input}"
        );
    }
}

#[test]
fn tools_that_change_nothing_save_nothing() {
    let machine = common::machine();
    machine.write("f.txt", "unsaved work\n");
    let before = machine.snapshots().len();
    for tool in [
        "read_file",
        "read_files",
        "list_directory",
        "file_search",
        "grep_search",
        "web_fetch",
        "remote_web_search",
        "introspect",
        "todo_list",
        "get_process_output",
        "list_processes",
    ] {
        allow(&machine, tool, json!({"path": "f.txt"}));
    }
    allow(&machine, "control_bash_process", json!({"action": "stop"}));
    assert_eq!(machine.snapshots().len(), before);
}

#[test]
fn an_edit_in_another_project_saves_that_project() {
    for (tool, key) in [("fs_write", "path"), ("delete_file", "targetFile")] {
        let machine = common::machine();
        let other = machine.other_project();
        fs::write(other.join("o.txt"), "unsaved work\n").expect("write");
        let before = machine.saves_in(&other);
        allow(&machine, tool, json!({ key: other.join("o.txt") }));
        assert_eq!(machine.saves_in(&other), before + 1, "{tool}");
    }
}

#[test]
fn a_command_is_saved_where_its_cwd_says_it_runs() {
    let machine = common::machine();
    let other = machine.other_project();
    for cwd in [json!(other), json!("../other")] {
        fs::write(other.join("o.txt"), format!("work for {cwd}\n")).expect("write");
        let before = machine.saves_in(&other);
        allow(
            &machine,
            "execute_bash",
            json!({"command": "rm o.txt", "cwd": cwd}),
        );
        assert_eq!(machine.saves_in(&other), before + 1, "{cwd}");
    }
}

#[test]
fn a_failed_save_blocks_the_edit() {
    let machine = common::machine();
    common::make_fifo(&machine.path("pipe"));
    let reason = deny(&machine, "fs_write", json!({"path": "f.txt"}));
    assert!(reason.contains("FIFO"), "{reason}");
}

#[test]
fn switching_flash_off_is_refused_by_every_route() {
    let machine = common::machine();
    let hooks = machine.temp.path().join(".kiro/hooks/flash-guard.json");
    fs::create_dir_all(hooks.parent().expect("parent")).expect("hooks dir");
    // Only a file that holds Flash's hook is protected.
    fs::write(&hooks, "flash hook --agent kiro").expect("write hooks");
    for (tool, input) in [
        ("delete_file", json!({"targetFile": hooks})),
        ("fs_write", json!({"path": hooks, "text": "{}"})),
        ("fs_append", json!({"path": hooks, "text": "x"})),
        ("str_replace", json!({"path": hooks, "oldStr": "a"})),
        ("execute_bash", json!({"command": "flash off"})),
    ] {
        let reason = deny(&machine, tool, input);
        assert!(reason.contains("only a person"), "{reason}");
    }
}

#[test]
fn setup_hooks_every_tool_with_a_time_limit_kiro_reads() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".kiro")).expect("kiro dir");
    // This is about the V3 hook file; V2 is in `agent_hook_kiro_default.rs`.
    fs::create_dir_all(home.join(".kiro/settings")).expect("settings dir");
    fs::write(
        home.join(".kiro/settings/cli.json"),
        r#"{"chat.agentEngine":"v3"}"#,
    )
    .expect("write settings");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let setup = || {
        let output = agent_hook_util::run_flash(
            &home,
            &flash_home,
            &trust_dir,
            "n\n",
            &["setup", "--no-service"],
        );
        common::assert_success(&output);
    };
    setup();
    let path = home.join(".kiro/hooks/flash-guard.json");
    let read = || -> Value {
        serde_json::from_str(&fs::read_to_string(&path).expect("hooks")).expect("json")
    };
    let check = |installed: Value| {
        let entry = &installed["hooks"][0];
        assert_eq!(entry["matcher"], "*", "{entry}");
        assert_eq!(entry["timeout"], 600, "{entry}");
        assert!(entry["action"].get("timeout").is_none(), "{entry}");
    };
    check(read());

    // What earlier Flash versions wrote.
    for (matcher, timeout) in [("shell", json!(600)), ("*", Value::Null)] {
        let mut old = read();
        old["hooks"][0]["matcher"] = json!(matcher);
        old["hooks"][0]["timeout"] = timeout;
        fs::write(&path, old.to_string()).expect("write hooks");
        let problems = flash_cli::agent_hooks::doctor_problems(&home, exe);
        assert!(
            problems
                .iter()
                .any(|p| p.contains("Kiro") && p.contains("flash setup")),
            "{matcher}: {problems:?}"
        );
        setup();
        check(read());
        assert!(flash_cli::agent_hooks::doctor_problems(&home, exe).is_empty());
    }
}
