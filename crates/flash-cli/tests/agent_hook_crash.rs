#![forbid(unsafe_code)]

//! Most agents run the call when their hook dies, so a `flash hook` that
//! crashes still has to answer with a refusal.

use std::io::Write;
use std::process::{Child, Command, Output, Stdio};
use std::thread;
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

fn spawn_hook(machine: &common::Machine, agent: &str, crash: Option<&str>) -> Child {
    hook_command(machine, agent, crash)
        .spawn()
        .expect("spawn flash hook")
}

fn hook_command(machine: &common::Machine, agent: &str, crash: Option<&str>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
    command
        .current_dir(&machine.workspace)
        .env_clear()
        .env("HOME", machine.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_TRUST_DIR", &machine.home)
        .args(["hook", "--agent", agent])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(crash) = crash {
        command.env("FLASH_TEST_HOOK_CRASH", crash);
    }
    command
}

fn payload(machine: &common::Machine, line: &str) -> String {
    json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "cwd": machine.workspace,
        "tool_input": { "command": line }
    })
    .to_string()
}

fn send(child: &mut Child, input: &str) {
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write hook input");
}

fn hook(machine: &common::Machine, agent: &str, line: &str, crash: Option<&str>) -> Output {
    let mut child = spawn_hook(machine, agent, crash);
    send(&mut child, &payload(machine, line));
    child.wait_with_output().expect("wait for flash hook")
}

/// The refusal, in whichever form the agent reads, and nothing but it.
fn assert_refused(agent: &str, output: &Output) {
    assert_refused_as(agent, output, "Flash crashed");
}

fn assert_refused_as(agent: &str, output: &Output, said: &str) {
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(text.contains(said), "{agent}: {text}");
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
        let answer: Value = serde_json::from_slice(&output.stdout).expect("one JSON answer");
        assert_eq!(
            answer.pointer(pointer).and_then(Value::as_str),
            Some(expected),
            "{agent}: {text}"
        );
    } else {
        assert!(output.stdout.is_empty(), "{agent}: {text}");
    }
}

#[test]
fn a_crash_is_a_refusal_for_every_agent() {
    let machine = common::machine();
    for agent in AGENTS {
        for crash in ["abort", "panic", "kill"] {
            let output = hook(&machine, agent, "rm tracked.txt", Some(crash));
            assert_refused(agent, &output);
        }
    }
}

#[test]
fn an_allow_printed_before_a_crash_is_dropped() {
    let machine = common::machine();
    for agent in ["cursor", "antigravity", "codex"] {
        let output = hook(&machine, agent, "rm tracked.txt", Some("answer-then-abort"));
        assert_refused(agent, &output);
    }
}

/// A debug build ran out of stack on this and aborted.
#[test]
fn a_very_long_wrapper_chain_is_saved_first() {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    let line = format!("{}rm tracked.txt", "xargs ".repeat(100_000));
    let output = hook(&machine, "codex", &line, None);
    common::assert_success(&output);
    assert_eq!(common::snapshot_count(&machine), before + 1);
}

fn run(program: &str, args: &[&str]) -> String {
    let output = Command::new(program).args(args).output().expect(program);
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn wait_for<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "no {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

/// An agent or plugin that gives up kills the process it started. No part of
/// Flash may go on saving while the call then runs.
#[test]
fn a_killed_hook_takes_its_worker_with_it() {
    let machine = common::machine();
    let vault =
        flash_cli::project::vault_path(&machine.home, &machine.workspace).expect("vault path");
    let vault = Vault::open(&vault).expect("open vault");
    let _lock = vault.lock().expect("hold the vault");
    let mut child = spawn_hook(&machine, "codex", None);
    send(&mut child, &payload(&machine, "rm tracked.txt"));
    let parent = child.id().to_string();
    let worker = wait_for("worker", || {
        let found = run("pgrep", &["-P", &parent]);
        found.lines().next().map(str::to_string)
    });
    child.kill().expect("kill the hook");
    child.wait().expect("reap");
    wait_for("exit of the worker", || {
        let state = run("ps", &["-o", "stat=", "-p", &worker]);
        (state.is_empty() || state.starts_with('Z')).then_some(())
    });
}

/// A stopped or stuck worker never reaches its own deadline, so the process the
/// agent waits on has to end it.
#[test]
fn a_frozen_worker_is_ended_and_refused_for_every_agent() {
    let machine = common::machine();
    let started = Instant::now();
    let hooks: Vec<_> = AGENTS
        .iter()
        .map(|agent| {
            let mut command = hook_command(&machine, agent, Some("freeze"));
            command.env("FLASH_HOOK_DEADLINE_MS", "1000");
            let mut child = command.spawn().expect("spawn flash hook");
            send(&mut child, &payload(&machine, "rm tracked.txt"));
            let parent = child.id().to_string();
            let worker = wait_for("worker", || {
                let found = run("pgrep", &["-P", &parent]);
                found.lines().next().map(str::to_string)
            });
            (agent, child, worker)
        })
        .collect();
    for (agent, child, worker) in hooks {
        let output = child.wait_with_output().expect("wait for flash hook");
        assert_refused_as(agent, &output, "Flash stopped answering");
        wait_for("exit of the frozen worker", || {
            let state = run("ps", &["-o", "stat=", "-p", &worker]);
            (state.is_empty() || state.starts_with('Z')).then_some(())
        });
    }
    assert!(started.elapsed() < Duration::from_secs(60));
}
