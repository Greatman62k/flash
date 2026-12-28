#![forbid(unsafe_code)]

//! Kiro agent hook (standalone hook file under ~/.kiro/hooks).

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

fn kiro_payload(cwd: &Path, command: &str) -> String {
    json!({
        "hook_event_name": "PreToolUse",
        "cwd": cwd,
        "session_id": "kiro-session-1",
        "tool_name": "execute_bash",
        "tool_input": { "command": command }
    })
    .to_string()
}

#[test]
fn setup_installs_kiro_hook_file_and_preserves_user_hooks() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".kiro/hooks")).expect("kiro hooks dir");
    fs::write(
        home.join(".kiro/hooks/user.json"),
        r#"{"version":"v1","hooks":[{"name":"user","trigger":"PreToolUse","action":{"type":"command","command":"echo user"}}]}"#,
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
    let path = home.join(".kiro/hooks/flash-guard.json");
    let installed: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("kiro hook")).expect("json");
    assert_eq!(installed["version"], "v1");
    let hooks = installed["hooks"].as_array().expect("array");
    assert_eq!(hooks.len(), 1);
    assert_eq!(hooks[0]["trigger"], "PreToolUse");
    assert_eq!(hooks[0]["matcher"], "*");
    assert_eq!(hooks[0]["enabled"], true);
    assert_eq!(hooks[0]["action"]["type"], "command");
    assert_eq!(hooks[0]["timeout"], 600);
    assert!(
        hooks[0]["action"]["command"]
            .as_str()
            .is_some_and(|c| c.contains("hook --agent kiro"))
    );
    let user = fs::read_to_string(home.join(".kiro/hooks/user.json")).expect("user hook");
    assert!(user.contains("echo user"), "{user}");

    let setup_again = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup_again);
    let installed: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("kiro hook")).expect("json");
    assert_eq!(installed["hooks"].as_array().expect("array").len(), 1);

    let uninstall =
        agent_hook_util::run_flash(&home, &flash_home, &trust_dir, "y\n", &["uninstall"]);
    common::assert_success(&uninstall);
    assert!(!path.exists());
    assert!(home.join(".kiro/hooks/user.json").is_file());
}

#[test]
fn kiro_foreign_or_invalid_file_is_never_rewritten() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".kiro/hooks")).expect("kiro hooks dir");
    let path = home.join(".kiro/hooks/flash-guard.json");
    fs::write(&path, r#"{"version":"v1","hooks":[]}"#).expect("write foreign");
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
        r#"{"version":"v1","hooks":[]}"#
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
fn kiro_pre_tool_use_payload_checkpoints_and_malformed_blocks() {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    let output = common::hook_with_stdin(
        &machine,
        "kiro",
        &kiro_payload(&machine.workspace, "/usr/bin/git reset --hard HEAD"),
    );
    common::assert_success(&output);
    assert_eq!(common::snapshot_count(&machine), before + 1);
    let safe = common::hook_with_stdin(
        &machine,
        "kiro",
        &kiro_payload(&machine.workspace, "git status --short"),
    );
    common::assert_success(&safe);
    assert_eq!(common::snapshot_count(&machine), before + 1);

    let malformed = common::hook_with_stdin(&machine, "kiro", "{\"hook_event_name\":");
    assert_eq!(malformed.status.code(), Some(2));
    assert!(
        common::stderr(&malformed).contains("invalid hook JSON"),
        "{}",
        common::stderr(&malformed)
    );
}

#[test]
fn kiro_doctor_reports_missing_and_disabled_hooks() {
    let temp = tempfile::tempdir().expect("temp dir");
    let home = temp.path();
    fs::create_dir_all(home.join(".kiro/settings")).expect("kiro dir");
    // This is about the V3 hook file; V2 is in `agent_hook_kiro_default.rs`.
    fs::write(
        home.join(".kiro/settings/cli.json"),
        r#"{"chat.agentEngine":"v3"}"#,
    )
    .expect("write settings");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("Kiro"), "{problems:?}");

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

    let path = home.join(".kiro/hooks/flash-guard.json");
    let mut installed: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("kiro hook")).expect("json");
    installed["hooks"][0]["enabled"] = Value::Bool(false);
    fs::write(&path, installed.to_string()).expect("write hook");
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert!(
        problems.iter().any(|p| p.contains("disabled")),
        "{problems:?}"
    );
}
