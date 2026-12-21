#![forbid(unsafe_code)]

//! Factory Droid pre-command hook.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

fn droid_payload(cwd: &Path, command: &str) -> String {
    json!({
        "session_id": "droid-session-1",
        "transcript_path": "/home/user/.factory/projects/session.jsonl",
        "cwd": cwd,
        "hook_event_name": "PreToolUse",
        "tool_name": "Execute",
        "tool_input": { "command": command }
    })
    .to_string()
}

#[test]
fn setup_merges_factory_hooks_and_uninstall_removes_only_ours() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".factory")).expect("factory dir");
    fs::write(
        home.join(".factory/hooks.json"),
        r#"{"PreToolUse":[{"matcher":"Read","hooks":[{"type":"command","command":"echo user"}]}],"PostToolUse":[{"matcher":"Execute","hooks":[{"type":"command","command":"echo post"}]}]}"#,
    )
    .expect("write factory hooks");
    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    let hooks: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".factory/hooks.json")).expect("hooks"))
            .expect("json");
    let groups = hooks["PreToolUse"].as_array().expect("array");
    let ours = groups
        .iter()
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .find(|hook| {
            hook["command"]
                .as_str()
                .is_some_and(|c| c.contains("hook --agent factory"))
        })
        .expect("factory hook");
    assert_eq!(ours["timeout"], 60);
    assert_eq!(ours["onFailure"], "block");
    assert!(groups.iter().any(|group| {
        group["hooks"].as_array().is_some_and(|hooks| {
            hooks.iter().any(|hook| {
                hook["command"]
                    .as_str()
                    .is_some_and(|c| c.contains("echo user"))
            })
        })
    }));
    assert!(hooks["PostToolUse"].as_array().is_some_and(|groups| {
        groups.iter().any(|group| {
            group["hooks"].as_array().is_some_and(|hooks| {
                hooks.iter().any(|hook| {
                    hook["command"]
                        .as_str()
                        .is_some_and(|c| c.contains("echo post"))
                })
            })
        })
    }));

    let setup_again = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup_again);
    let hooks: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".factory/hooks.json")).expect("hooks"))
            .expect("json");
    let count = hooks["PreToolUse"]
        .as_array()
        .expect("array")
        .iter()
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .filter(|hook| {
            hook["command"]
                .as_str()
                .is_some_and(|c| c.contains("hook --agent factory"))
        })
        .count();
    assert_eq!(count, 1);

    let uninstall =
        agent_hook_util::run_flash(&home, &flash_home, &trust_dir, "y\n", &["uninstall"]);
    common::assert_success(&uninstall);
    let hooks: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".factory/hooks.json")).expect("hooks"))
            .expect("json");
    assert!(
        hooks["PreToolUse"]
            .as_array()
            .expect("array")
            .iter()
            .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
            .all(|hook| {
                !hook["command"]
                    .as_str()
                    .is_some_and(|c| c.contains("hook --agent factory"))
            })
    );
}

#[test]
fn factory_invalid_json_is_never_rewritten() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".factory")).expect("factory dir");
    let path = home.join(".factory/hooks.json");
    fs::write(&path, "{bad").expect("write invalid");
    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    assert!(!setup.status.success());
    assert_eq!(fs::read_to_string(&path).expect("invalid"), "{bad");
}

#[test]
fn factory_payload_checkpoints_and_denies_with_json() {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    let output = common::hook_with_stdin(
        &machine,
        "factory",
        &droid_payload(&machine.workspace, "/usr/bin/git reset --hard HEAD"),
    );
    common::assert_success(&output);
    assert_eq!(common::snapshot_count(&machine), before + 1);
    let safe = common::hook_with_stdin(
        &machine,
        "factory",
        &droid_payload(&machine.workspace, "git status --short"),
    );
    common::assert_success(&safe);
    assert_eq!(common::snapshot_count(&machine), before + 1);

    let fifo = machine.workspace.join("pipe");
    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(status.success());
    let blocked = common::hook_with_stdin(
        &machine,
        "factory",
        &droid_payload(&machine.workspace, "git reset --hard"),
    );
    assert_eq!(blocked.status.code(), Some(0));
    let decision: Value = serde_json::from_slice(&blocked.stdout).expect("factory deny JSON");
    assert_eq!(
        decision["hookSpecificOutput"]["hookEventName"],
        "PreToolUse"
    );
    assert_eq!(decision["hookSpecificOutput"]["permissionDecision"], "deny");
    assert!(
        decision["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .is_some_and(|r| r.contains("FIFO")),
        "{decision}"
    );
    assert_eq!(common::snapshot_count(&machine), before + 1);

    let malformed = common::hook_with_stdin(&machine, "factory", "{\"hook_event_name\":");
    assert_eq!(malformed.status.code(), Some(0));
    let decision: Value = serde_json::from_slice(&malformed.stdout).expect("factory deny JSON");
    assert_eq!(decision["hookSpecificOutput"]["permissionDecision"], "deny");
}

#[test]
fn factory_doctor_reports_missing_and_disabled_hooks() {
    let temp = tempfile::tempdir().expect("temp dir");
    let home = temp.path();
    fs::create_dir_all(home.join(".factory")).expect("factory dir");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("Factory"), "{problems:?}");

    let flash_home = home.join("flash-home");
    let trust_dir = home.join("trust");
    fs::create_dir_all(&flash_home).expect("flash home");
    fs::create_dir_all(&trust_dir).expect("trust dir");
    let setup = agent_hook_util::run_flash(
        home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    assert!(flash_cli::agent_hooks::doctor_problems(home, exe).is_empty());

    let path = home.join(".factory/hooks.json");
    let mut hooks: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("hooks")).expect("json");
    hooks["hooksDisabled"] = Value::Bool(true);
    fs::write(&path, hooks.to_string()).expect("write hooks");
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert!(
        problems.iter().any(|p| p.contains("disabled")),
        "{problems:?}"
    );
}
