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
    assert_eq!(ours["timeout"], 600);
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

    let path = home.join(".factory/settings.json");
    let mut settings: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("settings")).expect("json");
    settings["hooks"]["hooksDisabled"] = Value::Bool(true);
    fs::write(&path, settings.to_string()).expect("write settings");
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert!(
        problems.iter().any(|p| p.contains("disabled")),
        "{problems:?}"
    );
}

fn ours(groups: &Value) -> usize {
    groups
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .filter(|hook| {
            hook["command"]
                .as_str()
                .is_some_and(|c| c.contains("hook --agent factory"))
        })
        .count()
}

fn setup(home: &Path, flash_home: &Path, trust_dir: &Path) -> std::process::Output {
    agent_hook_util::run_flash(
        home,
        flash_home,
        trust_dir,
        "n\n",
        &["setup", "--no-service"],
    )
}

#[test]
fn fresh_setup_writes_settings_json_and_keeps_its_other_keys() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".factory")).expect("factory dir");
    fs::write(
        home.join(".factory/settings.json"),
        r#"{"model":"custom","hooks":{"PostToolUse":[{"matcher":"Edit","hooks":[{"type":"command","command":"echo post"}]}]}}"#,
    )
    .expect("write settings");
    common::assert_success(&setup(&home, &flash_home, &trust_dir));
    let settings: Value = serde_json::from_str(
        &fs::read_to_string(home.join(".factory/settings.json")).expect("settings"),
    )
    .expect("json");
    assert_eq!(settings["model"], "custom");
    assert_eq!(
        settings["hooks"]["PostToolUse"][0]["hooks"][0]["command"],
        "echo post"
    );
    assert_eq!(ours(&settings["hooks"]["PreToolUse"]), 1);
    assert_eq!(
        settings["hooks"]["PreToolUse"][0]["matcher"],
        "Execute|Create|Edit|ApplyPatch"
    );
    assert!(!home.join(".factory/hooks.json").exists());

    common::assert_success(&setup(&home, &flash_home, &trust_dir));
    let again: Value = serde_json::from_str(
        &fs::read_to_string(home.join(".factory/settings.json")).expect("settings"),
    )
    .expect("json");
    assert_eq!(ours(&again["hooks"]["PreToolUse"]), 1);
}

#[test]
fn entry_left_in_hooks_json_by_an_earlier_version_moves_to_settings() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".factory")).expect("factory dir");
    fs::write(
        home.join(".factory/hooks.json"),
        r#"{"PreToolUse":[{"matcher":"Execute","hooks":[{"type":"command","command":"/old/flash hook --agent factory","onFailure":"block"}]}],"PostToolUse":[{"matcher":"Edit","hooks":[{"type":"command","command":"echo post"}]}]}"#,
    )
    .expect("write hooks");
    common::assert_success(&setup(&home, &flash_home, &trust_dir));
    let hooks: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".factory/hooks.json")).expect("hooks"))
            .expect("json");
    assert!(hooks.get("PreToolUse").is_none(), "{hooks}");
    assert_eq!(hooks["PostToolUse"][0]["hooks"][0]["command"], "echo post");
    let settings: Value = serde_json::from_str(
        &fs::read_to_string(home.join(".factory/settings.json")).expect("settings"),
    )
    .expect("json");
    assert_eq!(ours(&settings["hooks"]["PreToolUse"]), 1);
}

#[test]
fn uninstall_removes_only_our_entry_from_settings_json() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".factory")).expect("factory dir");
    fs::write(
        home.join(".factory/settings.json"),
        r#"{"hooks":{"PreToolUse":[{"matcher":"Read","hooks":[{"type":"command","command":"echo user"}]}]}}"#,
    )
    .expect("write settings");
    common::assert_success(&setup(&home, &flash_home, &trust_dir));
    let uninstall =
        agent_hook_util::run_flash(&home, &flash_home, &trust_dir, "y\n", &["uninstall"]);
    common::assert_success(&uninstall);
    let settings: Value = serde_json::from_str(
        &fs::read_to_string(home.join(".factory/settings.json")).expect("settings"),
    )
    .expect("json");
    assert_eq!(ours(&settings["hooks"]["PreToolUse"]), 0);
    assert_eq!(
        settings["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
        "echo user"
    );
}

#[test]
fn doctor_reports_a_settings_hook_shadowed_by_hooks_json() {
    let temp = tempfile::tempdir().expect("temp dir");
    let home = temp.path();
    fs::create_dir_all(home.join(".factory")).expect("factory dir");
    let flash_home = home.join("flash-home");
    let trust_dir = home.join("trust");
    fs::create_dir_all(&flash_home).expect("flash home");
    fs::create_dir_all(&trust_dir).expect("trust dir");
    common::assert_success(&setup(home, &flash_home, &trust_dir));
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    assert!(flash_cli::agent_hooks::doctor_problems(home, exe).is_empty());
    fs::write(
        home.join(".factory/hooks.json"),
        r#"{"PreToolUse":[{"matcher":"Read","hooks":[{"type":"command","command":"echo user"}]}]}"#,
    )
    .expect("write hooks");
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert!(
        problems.iter().any(|p| p.contains("hooks.json")),
        "{problems:?}"
    );
}

#[test]
fn factory_settings_invalid_json_is_never_rewritten() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".factory")).expect("factory dir");
    let path = home.join(".factory/settings.json");
    fs::write(&path, "{bad").expect("write invalid");
    assert!(!setup(&home, &flash_home, &trust_dir).status.success());
    assert_eq!(fs::read_to_string(&path).expect("invalid"), "{bad");
    assert!(!home.join(".factory/hooks.json").exists());
}
