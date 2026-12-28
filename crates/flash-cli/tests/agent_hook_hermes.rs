#![forbid(unsafe_code)]

//! What the Hermes hook answers. Setup is in `agent_hook_hermes_setup.rs`.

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
