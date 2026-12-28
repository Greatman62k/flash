#![forbid(unsafe_code)]

//! Agent hooks say when the background service is not beating.

use std::fs;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

mod common;

const WARNING: &str = "background service is not responding";

fn hook(machine: &common::Machine, agent: &str, command: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&machine.workspace)
        .env_clear()
        .env("HOME", machine.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_TRUST_DIR", &machine.home)
        .args(["hook", "--agent", agent, "--command", command])
        .output()
        .expect("run flash hook")
}

/// A beat as old as `age_ms`, as the service writes it.
fn beat(machine: &common::Machine, age_ms: u64) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_millis() as u64;
    fs::write(
        machine.home.join("DAEMON"),
        format!("pid=1\nupdated_ms={}\n", now - age_ms),
    )
    .expect("write heartbeat");
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn claude_code_is_warned_through_system_message() {
    let machine = common::machine();
    beat(&machine, 60_000);

    let output = hook(&machine, "claude", "rm notes.txt");

    common::assert_success(&output);
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).expect("one JSON object");
    let message = reply["systemMessage"].as_str().expect("systemMessage");
    assert!(message.contains(WARNING), "{message}");
    assert!(
        reply["hookSpecificOutput"]
            .get("permissionDecision")
            .is_none(),
        "no decision"
    );
}

#[test]
fn other_agents_are_warned_on_stderr() {
    let machine = common::machine();

    let output = hook(&machine, "gemini", "rm notes.txt");

    common::assert_success(&output);
    assert!(
        text(&output.stderr).contains(WARNING),
        "{}",
        text(&output.stderr)
    );
    assert_eq!(
        text(&output.stdout).trim(),
        "{}",
        "the reply format is kept"
    );
}

#[test]
fn a_guarded_git_command_is_not_warned_twice_on_stderr() {
    let machine = common::machine();

    let output = hook(&machine, "gemini", "git reset --hard HEAD");

    common::assert_success(&output);
    let stderr = text(&output.stderr);
    assert_eq!(stderr.matches("flash: warning:").count(), 1, "{stderr}");
}

#[test]
fn a_beating_service_means_no_warning() {
    let machine = common::machine();
    beat(&machine, 0);

    let output = hook(&machine, "claude", "rm notes.txt");

    common::assert_success(&output);
    assert_eq!(text(&output.stdout), "");
    assert!(!text(&output.stderr).contains(WARNING));
}

#[test]
fn a_project_that_is_switched_off_is_not_warned_about() {
    let machine = common::machine();
    fs::write(machine.vault_root().join("DISABLED"), b"off\n").expect("disable");

    let output = hook(&machine, "claude", "rm notes.txt");

    common::assert_success(&output);
    assert!(!text(&output.stdout).contains(WARNING));
}
