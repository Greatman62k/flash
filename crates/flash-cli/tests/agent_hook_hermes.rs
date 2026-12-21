#![forbid(unsafe_code)]

//! Hermes shell hook (YAML config under ~/.hermes/config.yaml).

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

fn hermes_payload(cwd: &Path, command: &str) -> String {
    json!({
        "hook_event_name": "pre_tool_call",
        "tool_name": "terminal",
        "tool_input": { "command": command },
        "session_id": "sess_abc123",
        "cwd": cwd,
        "profile": "default",
        "extra": { "task_id": "task-1", "tool_call_id": "call-1" }
    })
    .to_string()
}

#[test]
fn setup_merges_hermes_yaml_and_uninstall_removes_only_ours() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".hermes")).expect("hermes dir");
    let config = home.join(".hermes/config.yaml");
    fs::write(
        &config,
        "model: gpt-5\nhooks:\n  pre_llm_call:\n    - command: \"echo user\"\n",
    )
    .expect("write config");
    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    let text = fs::read_to_string(&config).expect("config");
    assert!(text.contains("model: gpt-5"), "{text}");
    assert!(text.contains("echo user"), "{text}");
    assert!(text.contains("# flash-agent-hook hermes"), "{text}");
    assert!(text.contains("pre_tool_call:"), "{text}");
    assert!(text.contains("matcher: \"terminal\""), "{text}");
    assert!(text.contains("hook --agent hermes"), "{text}");
    assert!(text.contains("timeout: 30"), "{text}");
    assert!(text.contains("fail_closed: true"), "{text}");

    let setup_again = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup_again);
    let text = fs::read_to_string(&config).expect("config");
    assert_eq!(text.matches("# flash-agent-hook hermes").count(), 1);
    assert_eq!(text.matches("hook --agent hermes").count(), 1);

    let uninstall =
        agent_hook_util::run_flash(&home, &flash_home, &trust_dir, "y\n", &["uninstall"]);
    common::assert_success(&uninstall);
    let text = fs::read_to_string(&config).expect("config");
    assert!(!text.contains("flash-agent-hook hermes"), "{text}");
    assert!(!text.contains("hook --agent hermes"), "{text}");
    assert!(text.contains("model: gpt-5"), "{text}");
    assert!(text.contains("echo user"), "{text}");
}

#[test]
fn hermes_invalid_yaml_is_never_rewritten() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".hermes")).expect("hermes dir");
    let config = home.join(".hermes/config.yaml");
    fs::write(&config, "hooks: [unclosed\n").expect("write invalid");
    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    assert!(!setup.status.success());
    assert_eq!(
        fs::read_to_string(&config).expect("invalid"),
        "hooks: [unclosed\n"
    );
}

#[test]
fn hermes_payload_checkpoints_and_denies_with_block_json() {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    let output = common::hook_with_stdin(
        &machine,
        "hermes",
        &hermes_payload(&machine.workspace, "/usr/bin/git reset --hard HEAD"),
    );
    common::assert_success(&output);
    let allowed: Value = serde_json::from_slice(&output.stdout).expect("hermes allow JSON");
    assert_eq!(allowed, json!({}));
    assert_eq!(common::snapshot_count(&machine), before + 1);
    let safe = common::hook_with_stdin(
        &machine,
        "hermes",
        &hermes_payload(&machine.workspace, "git status --short"),
    );
    common::assert_success(&safe);
    assert_eq!(common::snapshot_count(&machine), before + 1);

    let non_shell = json!({
        "hook_event_name": "pre_tool_call",
        "tool_name": "web_search",
        "tool_input": { "query": "git reset --hard" },
        "cwd": machine.workspace
    })
    .to_string();
    let allowed = common::hook_with_stdin(&machine, "hermes", &non_shell);
    common::assert_success(&allowed);
    assert_eq!(common::snapshot_count(&machine), before + 1);

    let fifo = machine.workspace.join("pipe");
    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(status.success());
    let blocked = common::hook_with_stdin(
        &machine,
        "hermes",
        &hermes_payload(&machine.workspace, "git reset --hard"),
    );
    assert_eq!(blocked.status.code(), Some(0));
    let decision: Value = serde_json::from_slice(&blocked.stdout).expect("hermes block JSON");
    assert_eq!(decision["decision"], "block");
    assert!(
        decision["reason"]
            .as_str()
            .is_some_and(|r| r.contains("FIFO")),
        "{decision}"
    );
    assert_eq!(common::snapshot_count(&machine), before + 1);

    let malformed = common::hook_with_stdin(&machine, "hermes", "{\"hook_event_name\":");
    assert_eq!(malformed.status.code(), Some(0));
    let decision: Value = serde_json::from_slice(&malformed.stdout).expect("hermes block JSON");
    assert_eq!(decision["decision"], "block");
}

fn configured_command(config: &Path) -> String {
    let text = fs::read_to_string(config).expect("config");
    let line = text
        .lines()
        .find(|line| line.trim_start().starts_with("command:"))
        .expect("command line");
    let value = line.split_once("command:").expect("command value").1.trim();
    serde_json::from_str(value).expect("quoted command")
}

#[test]
fn hermes_doctor_reports_missing_untrusted_and_disabled_hooks() {
    let temp = tempfile::tempdir().expect("temp dir");
    let home = temp.path();
    fs::create_dir_all(home.join(".hermes")).expect("hermes dir");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("Hermes"), "{problems:?}");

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
    let config = home.join(".hermes/config.yaml");
    let command = configured_command(&config);
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert!(
        problems.iter().any(|p| p.contains("not approved")),
        "{problems:?}"
    );

    let allowlist = home.join(".hermes/shell-hooks-allowlist.json");
    fs::write(
        &allowlist,
        json!({
            "approvals": [{ "event": "pre_tool_call", "command": command }]
        })
        .to_string(),
    )
    .expect("write allowlist");
    assert!(flash_cli::agent_hooks::doctor_problems(home, exe).is_empty());

    let mut text = fs::read_to_string(&config).expect("config");
    text = text.replace("fail_closed: true", "fail_closed: false");
    fs::write(&config, text).expect("write config");
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert!(
        problems.iter().any(|p| p.contains("fail-closed")),
        "{problems:?}"
    );
}
