#![forbid(unsafe_code)]

//! Antigravity beyond plain shell commands: file edits, a command's own `Cwd`,
//! typed task input, workflow scripts and tools Flash does not know.
//!
//! `write_to_file`, `replace_file_content`, `run_command`, `manage_task` and
//! `run_workflow` argument names are the ones the `google-antigravity` 0.1.24
//! engine sends; `write_file` and `edit_file` with `Path` are the names on
//! <https://antigravity.google/docs/hooks>.

use std::fs;
use std::path::Path;
use std::process::Output;

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

fn hook(machine: &common::Machine, tool: &str, args: Value) -> Output {
    let input = json!({
        "toolCall": { "id": "call_0", "name": tool, "args": args },
        "stepIdx": 3,
        "hookEventName": "PreToolUse",
        "cwd": machine.workspace,
        "workspacePaths": [machine.workspace],
        "conversationId": "ec33ebf9-0cba-4100-8142-c61503f6c587",
        "modelName": "mock"
    })
    .to_string();
    common::hook_with_stdin(machine, "antigravity", &input)
}

fn allow(machine: &common::Machine, tool: &str, args: Value) {
    let output = hook(machine, tool, args.clone());
    common::assert_success(&output);
    // Exactly this: agy refuses `{}`, and other decisions change what it asks.
    assert_eq!(
        common::stdout(&output).trim(),
        r#"{"decision":"allow"}"#,
        "{tool} {args}"
    );
}

fn deny(machine: &common::Machine, tool: &str, args: Value) -> String {
    let output = hook(machine, tool, args.clone());
    common::assert_success(&output);
    let decision: Value = serde_json::from_slice(&output.stdout).expect("deny JSON");
    assert_eq!(decision["decision"], "deny", "{tool} {args}: {decision}");
    decision["reason"].as_str().expect("reason").to_string()
}

#[test]
fn every_tool_that_can_change_files_is_saved_first() {
    for (tool, args) in [
        (
            "write_to_file",
            json!({"TargetFile": "f.txt", "CodeContent": "x", "Overwrite": true}),
        ),
        (
            "replace_file_content",
            json!({"TargetFile": "f.txt", "TargetContent": "a", "ReplacementContent": "b"}),
        ),
        ("multi_replace_file_content", json!({"TargetFile": "f.txt"})),
        ("sed_file", json!({"TargetFile": "f.txt"})),
        ("write_file", json!({"Path": "f.txt", "Content": "x"})),
        (
            "edit_file",
            json!({"Path": "f.txt", "Target": "a", "Replacement": "b"}),
        ),
        ("code_action", json!({})),
        ("notebook_edit", json!({})),
        ("generate_image", json!({"ImageName": "logo"})),
        ("invoke_subagent", json!({"Subagents": []})),
        ("run_workflow", json!({"Script": "print(1)"})),
        (
            "manage_task",
            json!({"Action": "send_input", "TaskId": "1", "Input": "y\n"}),
        ),
        ("call_mcp_tool", json!({"ToolName": "delete"})),
        ("mcp_files_delete", json!({})),
        ("a_tool_added_next_year", json!({})),
    ] {
        let machine = common::machine();
        machine.write("f.txt", "unsaved work\n");
        let before = machine.snapshots().len();
        allow(&machine, tool, args.clone());
        assert!(
            machine.snapshots().len() > before,
            "no save for {tool} {args}"
        );
    }
}

#[test]
fn tools_that_change_nothing_save_nothing() {
    let machine = common::machine();
    machine.write("f.txt", "unsaved work\n");
    let before = machine.snapshots().len();
    for (tool, args) in [
        ("view_file", json!({"AbsolutePath": machine.path("f.txt")})),
        ("read_file", json!({"Path": "f.txt"})),
        ("list_dir", json!({})),
        ("grep_search", json!({})),
        ("find_by_name", json!({})),
        ("search_web", json!({"query": "x"})),
        ("read_url_content", json!({"Url": "http://x"})),
        ("ask_question", json!({})),
        ("list_resources", json!({})),
        ("read_resource", json!({})),
        ("list_skills", json!({})),
        ("manage_task", json!({"Action": "list"})),
        ("manage_task", json!({"Action": "status", "TaskId": "1"})),
        ("manage_task", json!({"Action": "kill", "TaskId": "1"})),
    ] {
        allow(&machine, tool, args);
    }
    assert_eq!(machine.snapshots().len(), before);
}

#[test]
fn an_edit_in_another_project_saves_that_project() {
    for (tool, key) in [("write_to_file", "TargetFile"), ("edit_file", "Path")] {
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
    fs::write(other.join("o.txt"), "unsaved work\n").expect("write");
    for cwd in [json!(other), json!("../other")] {
        fs::write(other.join("o.txt"), format!("work for {cwd}\n")).expect("write");
        let before = machine.saves_in(&other);
        allow(
            &machine,
            "run_command",
            json!({"CommandLine": "rm o.txt", "Cwd": cwd}),
        );
        assert_eq!(machine.saves_in(&other), before + 1, "{cwd}");
    }
}

#[test]
fn a_failed_save_denies_the_edit_and_the_unknown_tool() {
    let machine = common::machine();
    common::make_fifo(&machine.path("pipe"));
    for (tool, args) in [
        ("write_to_file", json!({"TargetFile": "f.txt"})),
        ("mcp_files_delete", json!({})),
    ] {
        let reason = deny(&machine, tool, args);
        assert!(reason.contains("FIFO"), "{reason}");
    }
}

#[test]
fn switching_flash_off_is_refused_by_every_route() {
    let machine = common::machine();
    let hooks = machine.temp.path().join(".gemini/config/hooks.json");
    fs::create_dir_all(hooks.parent().expect("parent")).expect("config dir");
    // Only a file that holds Flash's hook is protected.
    fs::write(&hooks, "flash hook --agent antigravity").expect("write hooks");
    for (tool, args) in [
        (
            "manage_task",
            json!({"Action": "send_input", "Input": "flash off\n"}),
        ),
        ("write_to_file", json!({"TargetFile": hooks})),
        (
            "edit_file",
            json!({"Path": machine.home.join("enrolled/x")}),
        ),
        (
            "run_workflow",
            json!({"Script": format!("open({:?}, 'w')", hooks)}),
        ),
    ] {
        let reason = deny(&machine, tool, args);
        assert!(reason.contains("only a person"), "{reason}");
    }
}

#[test]
fn writing_the_agents_own_artifacts_outside_the_project_is_allowed() {
    let machine = common::machine();
    let artifact = machine
        .temp
        .path()
        .join(".gemini/antigravity/brain/abc/plan.md");
    allow(
        &machine,
        "write_to_file",
        json!({"TargetFile": artifact, "CodeContent": "plan"}),
    );
}

#[test]
fn setup_hooks_every_tool_and_doctor_reports_the_old_matcher() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".gemini/config")).expect("antigravity dir");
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
    let path = home.join(".gemini/config/hooks.json");
    let read = || -> Value {
        serde_json::from_str(&fs::read_to_string(&path).expect("hooks")).expect("json")
    };
    assert_eq!(read()["flash-guard"]["PreToolUse"][0]["matcher"], "*");

    // What earlier Flash versions wrote.
    let mut old = read();
    old["flash-guard"]["PreToolUse"][0]["matcher"] = json!("run_command");
    fs::write(&path, old.to_string()).expect("write hooks");
    let problems = flash_cli::agent_hooks::doctor_problems(&home, exe);
    assert!(
        problems
            .iter()
            .any(|p| p.contains("Antigravity") && p.contains("flash setup")),
        "{problems:?}"
    );
    setup();
    assert_eq!(read()["flash-guard"]["PreToolUse"][0]["matcher"], "*");
    assert!(flash_cli::agent_hooks::doctor_problems(&home, exe).is_empty());
}
