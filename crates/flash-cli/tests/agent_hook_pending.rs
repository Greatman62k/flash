#![forbid(unsafe_code)]

//! While dependencies and build output are still to be copied, the agent is
//! told: they are in no snapshot yet.

use std::fs;
use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

mod common;

const PENDING: &str = "dependencies and build output are not saved yet";

fn hook(machine: &common::Machine, agent: &str, tool: &str, command: &str) -> Output {
    let input = json!({
        "tool_name": tool,
        "cwd": machine.workspace,
        "tool_input": { "command": command }
    })
    .to_string();
    let mut child = Command::new(env!("CARGO_BIN_EXE_flash"))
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
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn flash hook");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write hook input");
    let output = child.wait_with_output().expect("wait for flash hook");
    common::assert_success(&output);
    output
}

/// A heartbeat as a running service writes it, without running one.
fn heartbeat(machine: &common::Machine) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_millis();
    let contents = format!("pid=1\nupdated_ms={now}\nbackfill=1\n");
    fs::write(machine.home.join("DAEMON"), contents).expect("heartbeat");
}

/// A project whose second snapshot step is part way through.
fn copying() -> common::Machine {
    let machine = common::machine();
    let vault = machine.vault_root();
    fs::write(vault.join("BACKFILL"), b"").expect("mark");
    fs::write(vault.join("BACKFILL_COUNT"), "12000 42000").expect("count");
    heartbeat(&machine);
    machine
}

fn model_context(output: &Output) -> String {
    let reply: Value = serde_json::from_slice(&output.stdout).expect("one JSON object");
    reply["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("additionalContext")
        .to_string()
}

#[test]
fn the_model_is_told_about_an_unfinished_copy() {
    for agent in ["claude", "codex"] {
        let machine = copying();

        let told = model_context(&hook(&machine, agent, "Bash", "ls node_modules"));

        assert!(told.contains(PENDING), "{agent}: {told}");
        assert!(told.contains("12,000 of 42,000 files"), "{agent}: {told}");
        assert!(told.contains("cannot be undone"), "{agent}: {told}");
    }
}

/// The save before a patch holds everything, as before a command.
#[test]
fn a_saved_codex_patch_says_nothing_about_the_copy() {
    let machine = copying();
    let patch = "*** Begin Patch\n*** Add File: doc.md\n+hi\n*** End Patch";

    let output = hook(&machine, "codex", "apply_patch", patch);

    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(machine.snapshots().len(), 1);
}

#[test]
fn other_agents_get_it_on_stderr() {
    let machine = copying();

    let output = hook(&machine, "gemini", "run_shell_command", "ls");

    assert!(common::stderr(&output).contains(PENDING));
}

/// The guard's checkpoint holds the ignored folders, although the service has
/// still to finish its own copy and clear the mark.
#[test]
fn a_guarded_command_that_saved_everything_says_nothing_about_it() {
    let machine = copying();
    machine.write(".gitignore", "node_modules/\n");
    fs::create_dir_all(machine.path("node_modules")).expect("dirs");
    machine.write("node_modules/library.js", "library");

    let output = hook(&machine, "claude", "Bash", "git reset --hard");

    assert!(!common::stdout(&output).contains(PENDING));
    let id = machine.snapshots()[0].id.to_hex();
    let out = machine.temp.path().join("restored");
    let to = out.to_str().expect("utf-8 temp path");
    common::assert_success(&machine.flash("none", &["restore", &id, "--to", to]));
    assert!(out.join("node_modules/library.js").is_file());
}

/// The save before a line that may change files holds everything too.
#[test]
fn a_saved_shell_line_says_nothing_about_it() {
    let machine = copying();

    let output = hook(&machine, "claude", "Bash", "rm -rf node_modules");

    assert!(!common::stdout(&output).contains(PENDING));
}

#[test]
fn nothing_is_said_once_the_copy_is_done() {
    let machine = common::machine();
    heartbeat(&machine);

    let output = hook(&machine, "claude", "Bash", "ls");

    assert_eq!(common::stdout(&output), "");
}
