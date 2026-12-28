#![forbid(unsafe_code)]

//! GitHub Copilot CLI / VS Code Copilot Chat pre-command hook.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

fn copilot_payload(cwd: &Path, tool_args: Value) -> String {
    json!({
        "sessionId": "copilot-session-1",
        "timestamp": 1766300000000u64,
        "cwd": cwd,
        "toolName": "bash",
        "toolArgs": tool_args
    })
    .to_string()
}

#[test]
fn setup_installs_copilot_hook_file_and_preserves_other_files() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".copilot/hooks")).expect("copilot hooks dir");
    fs::write(
        home.join(".copilot/settings.json"),
        r#"{"model":"gpt-5","hooks":{"preToolUse":[{"type":"command","command":"echo user-hook"}]}}"#,
    )
    .expect("write copilot settings");
    fs::write(
        home.join(".copilot/hooks/user.json"),
        r#"{"version":1,"hooks":{"preToolUse":[{"type":"command","command":"echo user-file"}]}}"#,
    )
    .expect("write user hooks");

    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    let settings = fs::read_to_string(home.join(".copilot/settings.json")).expect("settings");
    assert!(settings.contains("echo user-hook"), "{settings}");
    let user_hooks = fs::read_to_string(home.join(".copilot/hooks/user.json")).expect("user hooks");
    assert!(user_hooks.contains("echo user-file"), "{user_hooks}");

    let path = home.join(".copilot/hooks/flash.json");
    let installed: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("flash hook")).expect("json");
    assert_eq!(installed["version"], 1);
    let hooks = installed["hooks"]["preToolUse"].as_array().expect("array");
    assert_eq!(hooks.len(), 1);
    assert_eq!(hooks[0]["type"], "command");
    assert_eq!(hooks[0]["matcher"], "bash|create|edit|apply_patch");
    assert_eq!(hooks[0]["timeoutSec"], 600);
    assert!(
        hooks[0]["command"]
            .as_str()
            .is_some_and(|c| c.contains("hook --agent copilot"))
    );

    let setup_again = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup_again);
    let installed: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("flash hook")).expect("json");
    assert_eq!(
        installed["hooks"]["preToolUse"]
            .as_array()
            .expect("array")
            .len(),
        1
    );

    let uninstall =
        agent_hook_util::run_flash(&home, &flash_home, &trust_dir, "y\n", &["uninstall"]);
    common::assert_success(&uninstall);
    assert!(!path.exists());
    assert!(home.join(".copilot/hooks/user.json").is_file());
    let settings = fs::read_to_string(home.join(".copilot/settings.json")).expect("settings");
    assert!(settings.contains("echo user-hook"), "{settings}");
}

#[test]
fn setup_refuses_to_overwrite_a_foreign_flash_json() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".copilot/hooks")).expect("copilot hooks dir");
    let path = home.join(".copilot/hooks/flash.json");
    fs::write(&path, r#"{"version":1,"hooks":{"preToolUse":[]}}"#).expect("write foreign");
    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    assert!(!setup.status.success());
    let text = fs::read_to_string(&path).expect("foreign file");
    assert_eq!(text, r#"{"version":1,"hooks":{"preToolUse":[]}}"#);
}

#[test]
fn copilot_payload_accepts_tool_args_object_and_string_and_denies_with_json() {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    let output = common::hook_with_stdin(
        &machine,
        "copilot",
        &copilot_payload(
            &machine.workspace,
            json!({ "command": "/usr/bin/git reset --hard HEAD" }),
        ),
    );
    common::assert_success(&output);
    assert_eq_snapshots(&machine, before + 1);

    let string_args = common::hook_with_stdin(
        &machine,
        "copilot",
        &copilot_payload(
            &machine.workspace,
            Value::String(json!({ "command": "git clean -fdx" }).to_string()),
        ),
    );
    common::assert_success(&string_args);
    assert_eq_snapshots(&machine, before + 2);

    let safe = common::hook_with_stdin(
        &machine,
        "copilot",
        &copilot_payload(
            &machine.workspace,
            json!({ "command": "git status --short" }),
        ),
    );
    common::assert_success(&safe);
    assert!(safe.stdout.is_empty(), "{}", common::stdout(&safe));
    assert_eq_snapshots(&machine, before + 2);

    let fifo = machine.workspace.join("pipe");
    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(status.success());
    let blocked = common::hook_with_stdin(
        &machine,
        "copilot",
        &copilot_payload(&machine.workspace, json!({ "command": "git reset --hard" })),
    );
    assert_eq!(blocked.status.code(), Some(0));
    let decision: Value =
        serde_json::from_slice(&blocked.stdout).expect("copilot deny JSON on stdout");
    assert_eq!(decision["permissionDecision"], "deny");
    assert!(
        decision["permissionDecisionReason"]
            .as_str()
            .is_some_and(|reason| reason.contains("FIFO")),
        "{decision}"
    );
    assert_eq_snapshots(&machine, before + 2);
}

fn assert_eq_snapshots(machine: &common::Machine, expected: usize) {
    assert_eq!(common::snapshot_count(machine), expected);
}

#[test]
fn copilot_malformed_input_denies_with_json() {
    let machine = common::machine();
    let malformed = common::hook_with_stdin(&machine, "copilot", "{\"toolName\":");
    assert_eq!(malformed.status.code(), Some(0));
    let decision: Value =
        serde_json::from_slice(&malformed.stdout).expect("copilot deny JSON on stdout");
    assert_eq!(decision["permissionDecision"], "deny");
    assert!(
        decision["permissionDecisionReason"]
            .as_str()
            .is_some_and(|reason| reason.contains("invalid hook JSON")),
        "{decision}"
    );
}

#[test]
fn copilot_doctor_reports_missing_and_disable_all_hooks() {
    let temp = tempfile::tempdir().expect("temp dir");
    let home = temp.path();
    fs::create_dir_all(home.join(".copilot")).expect("copilot dir");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("GitHub Copilot"), "{problems:?}");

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

    fs::write(
        home.join(".copilot/settings.json"),
        r#"{"disableAllHooks":true}"#,
    )
    .expect("write settings");
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert!(
        problems.iter().any(|p| p.contains("disabled")),
        "{problems:?}"
    );
}
