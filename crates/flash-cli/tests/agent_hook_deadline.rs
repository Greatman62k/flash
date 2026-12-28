#![forbid(unsafe_code)]

//! The hook refuses before the agent's time limit, and reads a payload that
//! starts with a byte order mark.

use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use flash_engine::Vault;
use serde_json::{Value, json};

mod common;

const AGENTS: &[&str] = &[
    "claude",
    "codex",
    "gemini",
    "copilot",
    "cursor",
    "qwen",
    "kiro",
    "crush",
    "antigravity",
    "factory",
    "amp",
    "grok",
    "hermes",
    "opencode",
];

fn spawn_hook(machine: &common::Machine, agent: &str, deadline_ms: &str) -> Child {
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&machine.workspace)
        .env_clear()
        .env("HOME", machine.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_TRUST_DIR", &machine.home)
        .env("FLASH_HOOK_DEADLINE_MS", deadline_ms)
        .args(["hook", "--agent", agent])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn flash hook")
}

fn send(mut child: Child, input: &str) -> Output {
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write hook input");
    child.wait_with_output().expect("wait for flash hook")
}

/// The refusal, in whichever form the agent reads.
fn assert_refused(agent: &str, output: &Output) {
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(text.contains("still working"), "{agent}: {text}");
    let answer: Value = serde_json::from_slice(&output.stdout).unwrap_or(Value::Null);
    let (code, pointer, expected) = match agent {
        "copilot" => (0, "/hookSpecificOutput/permissionDecision", "deny"),
        "cursor" => (0, "/permission", "deny"),
        "antigravity" | "grok" => (0, "/decision", "deny"),
        "hermes" => (0, "/decision", "block"),
        "factory" => (0, "/hookSpecificOutput/permissionDecision", "deny"),
        _ => (2, "", ""),
    };
    assert_eq!(output.status.code(), Some(code), "{agent}: {text}");
    if code == 0 {
        assert_eq!(
            answer.pointer(pointer).and_then(Value::as_str),
            Some(expected),
            "{agent}: {text}"
        );
    }
}

#[test]
fn every_agent_gets_a_refusal_in_its_own_form_at_the_deadline() {
    let machine = common::machine();
    for agent in AGENTS {
        // Stdin stays open, so the hook cannot finish.
        let mut child = spawn_hook(&machine, agent, "200");
        let stdin = child.stdin.take();
        let output = child.wait_with_output().expect("wait for flash hook");
        drop(stdin);
        assert_refused(agent, &output);
    }
}

#[test]
fn a_save_stuck_on_the_vault_lock_is_refused_and_can_be_retried() {
    let machine = common::machine();
    machine.write("notes.txt", "keep");
    let payload = json!({
        "tool_name": "Bash",
        "tool_input": { "command": "rm notes.txt" },
        "cwd": machine.workspace
    })
    .to_string();
    let vault = Vault::open(&machine.vault_root()).expect("vault");
    let lock = vault.lock().expect("lock");
    let started = Instant::now();
    let output = send(spawn_hook(&machine, "claude", "1500"), &payload);
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_refused("claude", &output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BLOCKED rm notes.txt"), "{stderr}");
    assert!(stderr.contains("flash on"), "{stderr}");
    drop(lock);

    let before = common::snapshot_count(&machine);
    let output = send(spawn_hook(&machine, "claude", "60000"), &payload);
    common::assert_success(&output);
    assert_eq!(common::snapshot_count(&machine), before + 1);
}

/// A Git still running after the refusal must not hold the agent's pipes open,
/// or the agent would wait for them until its own limit.
#[test]
fn a_hanging_git_does_not_delay_the_refusal() {
    let machine = common::machine();
    let fake = machine.temp.path().join("slow-git");
    fs::write(
        &fake,
        "#!/bin/sh\n[ \"$1\" = --version ] && { echo 'git version 2.43.0'; exit 0; }\nexec sleep 30\n",
    )
    .expect("write fake git");
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).expect("chmod");
    fs::write(machine.home.join("real-git"), fake.as_os_str().as_bytes()).expect("real-git");
    let payload = json!({
        "tool_name": "Bash",
        "tool_input": { "command": "git reset --hard" },
        "cwd": machine.workspace
    })
    .to_string();
    let started = Instant::now();
    let output = send(spawn_hook(&machine, "claude", "1000"), &payload);
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_refused("claude", &output);
}

#[test]
fn a_payload_that_starts_with_a_byte_order_mark_is_read() {
    let machine = common::machine();
    let payload = json!({
        "command": "git reset --hard",
        "cwd": machine.workspace,
        "sandbox": false
    });
    let before = common::snapshot_count(&machine);
    let output = common::hook_with_stdin(&machine, "cursor", &format!("\u{feff}{payload}"));
    common::assert_success(&output);
    let answer: Value = serde_json::from_slice(&output.stdout).expect("cursor JSON");
    assert_eq!(answer["permission"], "allow", "{answer}");
    assert_eq!(common::snapshot_count(&machine), before + 1);
}
