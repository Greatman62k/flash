#![forbid(unsafe_code)]

//! Qwen Code pre-command hook.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

fn qwen_payload(cwd: &Path, command: &str) -> String {
    json!({
        "session_id": "qwen-session-1",
        "transcript_path": "/tmp/qwen.jsonl",
        "cwd": cwd,
        "hook_event_name": "PreToolUse",
        "tool_name": "run_shell_command",
        "tool_input": { "command": command }
    })
    .to_string()
}

#[test]
fn setup_merges_qwen_settings_and_uninstall_removes_only_ours() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".qwen")).expect("qwen dir");
    fs::write(
        home.join(".qwen/settings.json"),
        r#"{"theme":"dark","hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","name":"user","command":"echo user-hook"}]}]}}"#,
    )
    .expect("write qwen settings");
    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    let settings: Value = serde_json::from_str(
        &fs::read_to_string(home.join(".qwen/settings.json")).expect("settings"),
    )
    .expect("json");
    assert_eq!(settings["theme"], "dark");
    let groups = settings["hooks"]["PreToolUse"].as_array().expect("array");
    let ours = groups
        .iter()
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .find(|hook| {
            hook["command"]
                .as_str()
                .is_some_and(|c| c.contains("hook --agent qwen"))
        })
        .expect("qwen hook");
    assert_eq!(ours["name"], "flash-guard");
    assert_eq!(ours["timeout"], 600_000);
    assert!(groups.iter().any(|group| {
        group["hooks"].as_array().is_some_and(|hooks| {
            hooks.iter().any(|hook| {
                hook["command"]
                    .as_str()
                    .is_some_and(|c| c.contains("echo user-hook"))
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
    let settings: Value = serde_json::from_str(
        &fs::read_to_string(home.join(".qwen/settings.json")).expect("settings"),
    )
    .expect("json");
    let count = settings["hooks"]["PreToolUse"]
        .as_array()
        .expect("array")
        .iter()
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .filter(|hook| {
            hook["command"]
                .as_str()
                .is_some_and(|c| c.contains("hook --agent qwen"))
        })
        .count();
    assert_eq!(count, 1);

    let uninstall =
        agent_hook_util::run_flash(&home, &flash_home, &trust_dir, "y\n", &["uninstall"]);
    common::assert_success(&uninstall);
    let settings: Value = serde_json::from_str(
        &fs::read_to_string(home.join(".qwen/settings.json")).expect("settings"),
    )
    .expect("json");
    assert!(
        settings["hooks"]["PreToolUse"]
            .as_array()
            .expect("array")
            .iter()
            .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
            .all(|hook| {
                !hook["command"]
                    .as_str()
                    .is_some_and(|c| c.contains("hook --agent qwen"))
            })
    );
}

#[test]
fn qwen_invalid_json_is_never_rewritten() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".qwen")).expect("qwen dir");
    let path = home.join(".qwen/settings.json");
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
fn qwen_pre_tool_use_payload_checkpoints_and_malformed_blocks() {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    let output = common::hook_with_stdin(
        &machine,
        "qwen",
        &qwen_payload(&machine.workspace, "/usr/bin/git reset --hard HEAD"),
    );
    common::assert_success(&output);
    assert_eq!(common::snapshot_count(&machine), before + 1);
    let safe = common::hook_with_stdin(
        &machine,
        "qwen",
        &qwen_payload(&machine.workspace, "git status --short"),
    );
    common::assert_success(&safe);
    assert_eq!(common::snapshot_count(&machine), before + 1);

    let malformed = common::hook_with_stdin(&machine, "qwen", "{\"hook_event_name\":");
    assert_eq!(malformed.status.code(), Some(2));
    assert!(
        common::stderr(&malformed).contains("invalid hook JSON"),
        "{}",
        common::stderr(&malformed)
    );
    let missing = json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "run_shell_command",
        "cwd": machine.workspace,
        "tool_input": {}
    })
    .to_string();
    let blocked = common::hook_with_stdin(&machine, "qwen", &missing);
    assert_eq!(blocked.status.code(), Some(2));
}

#[test]
fn qwen_doctor_reports_missing_and_disabled_hooks() {
    let temp = tempfile::tempdir().expect("temp dir");
    let home = temp.path();
    fs::create_dir_all(home.join(".qwen")).expect("qwen dir");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("Qwen Code"), "{problems:?}");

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

    let path = home.join(".qwen/settings.json");
    let mut settings: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("settings")).expect("json");
    settings["disableAllHooks"] = Value::Bool(true);
    fs::write(&path, settings.to_string()).expect("write settings");
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert!(
        problems.iter().any(|p| p.contains("disabled")),
        "{problems:?}"
    );
}
