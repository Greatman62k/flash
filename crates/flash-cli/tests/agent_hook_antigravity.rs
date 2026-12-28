#![forbid(unsafe_code)]

//! Google Antigravity hooks.json pre-command hook.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

fn antigravity_payload(cwd: &Path, command: &str) -> String {
    json!({
        "toolCall": {
            "id": "toolu_01",
            "name": "run_command",
            "args": { "CommandLine": command, "WaitMsBeforeAsync": 5000 }
        },
        "stepIdx": 19,
        "hookEventName": "PreToolUse",
        "cwd": cwd,
        "conversationId": "ec33ebf9-0cba-4100-8142-c61503f6c587",
        "workspacePaths": [cwd],
        "modelName": "gemini-3.6-flash-medium"
    })
    .to_string()
}

#[test]
fn setup_merges_antigravity_groups_and_uninstall_removes_only_ours() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".gemini/config")).expect("antigravity dir");
    fs::write(
        home.join(".gemini/config/hooks.json"),
        r#"{"user-linter":{"PostToolUse":[{"matcher":"run_command","hooks":[{"type":"command","command":"./lint.sh"}]}]}}"#,
    )
    .expect("write hooks");
    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    assert!(
        !home.join(".gemini/settings.json").exists(),
        "Antigravity-only home must not get a Gemini CLI hook"
    );
    let hooks: Value = serde_json::from_str(
        &fs::read_to_string(home.join(".gemini/config/hooks.json")).expect("hooks"),
    )
    .expect("json");
    assert!(hooks["user-linter"].is_object(), "{hooks}");
    let groups = hooks["flash-guard"]["PreToolUse"]
        .as_array()
        .expect("array");
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0]["matcher"], "*");
    let entry = &groups[0]["hooks"][0];
    assert_eq!(entry["type"], "command");
    assert_eq!(entry["timeout"], 600);
    assert!(
        entry["command"]
            .as_str()
            .is_some_and(|c| c.contains("hook --agent antigravity"))
    );

    let setup_again = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup_again);
    let hooks: Value = serde_json::from_str(
        &fs::read_to_string(home.join(".gemini/config/hooks.json")).expect("hooks"),
    )
    .expect("json");
    assert_eq!(
        hooks["flash-guard"]["PreToolUse"]
            .as_array()
            .expect("array")
            .len(),
        1
    );

    let uninstall =
        agent_hook_util::run_flash(&home, &flash_home, &trust_dir, "y\n", &["uninstall"]);
    common::assert_success(&uninstall);
    let hooks: Value = serde_json::from_str(
        &fs::read_to_string(home.join(".gemini/config/hooks.json")).expect("hooks"),
    )
    .expect("json");
    assert!(hooks.get("flash-guard").is_none(), "{hooks}");
    assert!(hooks["user-linter"].is_object(), "{hooks}");
}

#[test]
fn antigravity_foreign_group_or_invalid_json_is_never_rewritten() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".gemini/config")).expect("antigravity dir");
    let path = home.join(".gemini/config/hooks.json");
    fs::write(&path, r#"{"flash-guard":{"PreToolUse":[]}}"#).expect("write foreign");
    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    assert!(!setup.status.success());
    assert_eq!(
        fs::read_to_string(&path).expect("foreign"),
        r#"{"flash-guard":{"PreToolUse":[]}}"#
    );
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
fn antigravity_payload_checkpoints_and_denies_with_exit_zero_json() {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    let output = common::hook_with_stdin(
        &machine,
        "antigravity",
        &antigravity_payload(&machine.workspace, "/usr/bin/git reset --hard HEAD"),
    );
    common::assert_success(&output);
    assert_eq!(common::snapshot_count(&machine), before + 1);
    let safe = common::hook_with_stdin(
        &machine,
        "antigravity",
        &antigravity_payload(&machine.workspace, "git status --short"),
    );
    common::assert_success(&safe);
    assert_eq!(common::stdout(&safe).trim(), r#"{"decision":"allow"}"#);
    assert_eq_snapshots(&machine, before + 1);

    // An empty payload is allowed too, and still needs a decision.
    let empty = common::hook_with_stdin(&machine, "antigravity", "");
    common::assert_success(&empty);
    assert_eq!(common::stdout(&empty).trim(), r#"{"decision":"allow"}"#);

    let fifo = machine.workspace.join("pipe");
    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(status.success());
    let blocked = common::hook_with_stdin(
        &machine,
        "antigravity",
        &antigravity_payload(&machine.workspace, "git reset --hard"),
    );
    assert_eq!(blocked.status.code(), Some(0));
    let decision: Value = serde_json::from_slice(&blocked.stdout).expect("antigravity deny JSON");
    assert_eq!(decision["decision"], "deny");
    assert!(
        decision["reason"]
            .as_str()
            .is_some_and(|r| r.contains("FIFO")),
        "{decision}"
    );
    assert_eq!(common::snapshot_count(&machine), before + 1);

    let malformed = common::hook_with_stdin(&machine, "antigravity", "{\"toolCall\":");
    assert_eq!(malformed.status.code(), Some(0));
    let decision: Value = serde_json::from_slice(&malformed.stdout).expect("antigravity deny JSON");
    assert_eq!(decision["decision"], "deny");
    assert!(
        decision["reason"]
            .as_str()
            .is_some_and(|r| r.contains("invalid hook JSON")),
        "{decision}"
    );
}

fn assert_eq_snapshots(machine: &common::Machine, expected: usize) {
    assert_eq!(common::snapshot_count(machine), expected);
}

#[test]
fn antigravity_doctor_reports_missing_and_disabled_hooks() {
    let temp = tempfile::tempdir().expect("temp dir");
    let home = temp.path();
    fs::create_dir_all(home.join(".gemini/config")).expect("antigravity dir");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("Antigravity"), "{problems:?}");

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

    let path = home.join(".gemini/config/hooks.json");
    let mut hooks: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("hooks")).expect("json");
    hooks["flash-guard"]["enabled"] = Value::Bool(false);
    fs::write(&path, hooks.to_string()).expect("write hooks");
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert!(
        problems.iter().any(|p| p.contains("disabled")),
        "{problems:?}"
    );
}
