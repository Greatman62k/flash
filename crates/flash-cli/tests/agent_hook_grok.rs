#![forbid(unsafe_code)]

//! Grok Build pre-command hook.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

fn grok_payload(cwd: &Path, command: &str) -> String {
    json!({
        "hookEventName": "PreToolUse",
        "sessionId": "grok-session-1",
        "cwd": cwd,
        "workspaceRoot": cwd,
        "toolName": "Bash",
        "toolInput": { "command": command }
    })
    .to_string()
}

#[test]
fn setup_installs_grok_hook_file_and_uninstall_removes_only_ours() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".grok/hooks")).expect("grok hooks dir");
    fs::write(
        home.join(".grok/hooks/user.json"),
        r#"{"hooks":{"PreToolUse":[{"matcher":"Read","hooks":[{"type":"command","command":"echo user"}]}]}}"#,
    )
    .expect("write user hook");
    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    let path = home.join(".grok/hooks/flash-guard.json");
    let hooks: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("grok hook")).expect("json");
    let groups = hooks["hooks"]["PreToolUse"].as_array().expect("array");
    let ours = groups
        .iter()
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .find(|hook| {
            hook["command"]
                .as_str()
                .is_some_and(|c| c.contains("hook --agent grok"))
        })
        .expect("grok hook");
    assert_eq!(ours["timeout"], 600);
    assert_eq!(ours["failClosed"], true);
    let user = fs::read_to_string(home.join(".grok/hooks/user.json")).expect("user hook");
    assert!(user.contains("echo user"), "{user}");

    let setup_again = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup_again);
    let hooks: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("grok hook")).expect("json");
    let count = hooks["hooks"]["PreToolUse"]
        .as_array()
        .expect("array")
        .iter()
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .filter(|hook| {
            hook["command"]
                .as_str()
                .is_some_and(|c| c.contains("hook --agent grok"))
        })
        .count();
    assert_eq!(count, 1);

    let uninstall =
        agent_hook_util::run_flash(&home, &flash_home, &trust_dir, "y\n", &["uninstall"]);
    common::assert_success(&uninstall);
    assert!(!path.exists());
    assert!(home.join(".grok/hooks/user.json").is_file());
}

#[test]
fn grok_foreign_or_invalid_file_is_never_rewritten() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".grok/hooks")).expect("grok hooks dir");
    let path = home.join(".grok/hooks/flash-guard.json");
    fs::write(&path, r#"{"hooks":{}}"#).expect("write foreign");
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
        r#"{"hooks":{}}"#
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
fn grok_payload_checkpoints_and_denies_with_json() {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    let output = common::hook_with_stdin(
        &machine,
        "grok",
        &grok_payload(&machine.workspace, "/usr/bin/git reset --hard HEAD"),
    );
    common::assert_success(&output);
    assert_eq!(common::snapshot_count(&machine), before + 1);
    let safe = common::hook_with_stdin(
        &machine,
        "grok",
        &grok_payload(&machine.workspace, "git status --short"),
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
        "grok",
        &grok_payload(&machine.workspace, "git reset --hard"),
    );
    assert_eq!(blocked.status.code(), Some(0));
    let decision: Value = serde_json::from_slice(&blocked.stdout).expect("grok deny JSON");
    assert_eq!(decision["decision"], "deny");
    assert!(
        decision["reason"]
            .as_str()
            .is_some_and(|r| r.contains("FIFO")),
        "{decision}"
    );
    assert_eq!(common::snapshot_count(&machine), before + 1);

    let malformed = common::hook_with_stdin(&machine, "grok", "{\"hookEventName\":");
    assert_eq!(malformed.status.code(), Some(0));
    let decision: Value = serde_json::from_slice(&malformed.stdout).expect("grok deny JSON");
    assert_eq!(decision["decision"], "deny");
}

#[test]
fn grok_doctor_reports_missing_and_not_fail_closed() {
    let temp = tempfile::tempdir().expect("temp dir");
    let home = temp.path();
    fs::create_dir_all(home.join(".grok")).expect("grok dir");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("Grok"), "{problems:?}");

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

    let path = home.join(".grok/hooks/flash-guard.json");
    let mut hooks: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("grok hook")).expect("json");
    hooks["hooks"]["PreToolUse"][0]["hooks"][0]["failClosed"] = Value::Bool(false);
    fs::write(&path, hooks.to_string()).expect("write hook");
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert!(
        problems.iter().any(|p| p.contains("fail-closed")),
        "{problems:?}"
    );
}
