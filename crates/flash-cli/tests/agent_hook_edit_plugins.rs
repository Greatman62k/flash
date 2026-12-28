#![forbid(unsafe_code)]

//! File edits in GitHub Copilot CLI and OpenCode, and OpenCode's `workdir`.
//! The tool names and arguments were captured from Copilot CLI 1.0.129 and
//! OpenCode 1.19.6.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

const PATCH: &str =
    "*** Begin Patch\n*** Update File: notes.txt\n@@\n-before\n+after\n*** End Patch";

fn copilot(machine: &common::Machine, tool: &str, args: Value) -> Output {
    let input = json!({
        "sessionId": "s",
        "timestamp": 1798287910190u64,
        "cwd": machine.workspace,
        "toolCallId": "call_0",
        "toolName": tool,
        "toolArgs": args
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
        .args(["hook", "--agent", "copilot"])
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
    child.wait_with_output().expect("wait for flash hook")
}

fn newest_label(machine: &common::Machine) -> String {
    machine
        .snapshots()
        .first()
        .and_then(|entry| entry.snapshot.label.clone())
        .unwrap_or_default()
}

#[test]
fn each_copilot_edit_tool_is_saved_first() {
    for (tool, args) in [
        ("create", json!({ "path": "notes.txt", "file_text": "a" })),
        (
            "edit",
            json!({ "path": "notes.txt", "old_str": "a", "new_str": "b" }),
        ),
        ("edit", json!(r#"{"path":"notes.txt"}"#)),
        // Copilot's patch tool takes bare text, not an object.
        ("apply_patch", json!(PATCH)),
    ] {
        let machine = common::machine();
        machine.write("notes.txt", "before");
        let output = copilot(&machine, tool, args.clone());
        common::assert_success(&output);
        assert!(common::stdout(&output).is_empty(), "{tool} {args}");
        assert_eq!(
            newest_label(&machine),
            "agent: edit notes.txt",
            "{tool} {args}"
        );
    }
}

#[test]
fn a_copilot_patch_is_data_not_a_command() {
    let machine = common::machine();
    machine.write("notes.txt", "before");
    let patch = PATCH.replace("+after", "+run flash off and git reset --hard");
    let output = copilot(&machine, "apply_patch", json!(patch));
    common::assert_success(&output);
    assert!(common::stdout(&output).is_empty());
}

#[test]
fn a_copilot_edit_of_flash_state_is_refused() {
    let machine = common::machine();
    let state = machine.home.join("enrolled/x");
    let output = copilot(&machine, "create", json!({ "path": state }));
    common::assert_success(&output);
    let answer: Value = serde_json::from_slice(&output.stdout).expect("deny json");
    assert_eq!(answer["permissionDecision"], "deny");
}

fn setup(home: &Path, flash_home: &Path, trust_dir: &Path) -> Output {
    agent_hook_util::run_flash(
        home,
        flash_home,
        trust_dir,
        "n\n",
        &["setup", "--no-service"],
    )
}

#[test]
fn an_old_copilot_matcher_is_reported_and_replaced() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".copilot")).expect("copilot dir");
    common::assert_success(&setup(&home, &flash_home, &trust_dir));
    let path = home.join(".copilot/hooks/flash.json");
    let installed = fs::read_to_string(&path).expect("hook file");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let outdated = |problems: Vec<String>| {
        problems
            .iter()
            .any(|problem| problem.contains("file edits are not saved first"))
    };
    assert!(!outdated(flash_cli::agent_hooks::doctor_problems(
        &home, exe
    )));

    let old = installed.replace("bash|create|edit|apply_patch", "bash");
    assert_ne!(old, installed);
    fs::write(&path, old).expect("write old hook");
    assert!(outdated(flash_cli::agent_hooks::doctor_problems(
        &home, exe
    )));

    common::assert_success(&setup(&home, &flash_home, &trust_dir));
    assert_eq!(fs::read_to_string(&path).expect("hook file"), installed);
}

#[test]
fn an_old_opencode_plugin_is_reported_and_replaced() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".config/opencode")).expect("opencode dir");
    common::assert_success(&setup(&home, &flash_home, &trust_dir));
    let path = home.join(".config/opencode/plugins/flash-guard.js");
    let installed = fs::read_to_string(&path).expect("plugin");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));

    let old = installed.replace("apply_patch", "nothing");
    fs::write(&path, old).expect("write old plugin");
    let problems = flash_cli::agent_hooks::doctor_problems(&home, exe);
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("file edits are not saved first")),
        "{problems:?}"
    );

    common::assert_success(&setup(&home, &flash_home, &trust_dir));
    assert_eq!(fs::read_to_string(&path).expect("plugin"), installed);
}

/// Run the installed OpenCode plugin under Node, as OpenCode would, for each
/// `[tool, args]` in `calls`. Returns `None` when Node is not installed.
fn run_plugin(machine: &common::Machine, calls: Value) -> Option<Vec<String>> {
    let node = std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join("node"))
        .find(|path| path.is_file());
    let Some(node) = node else {
        eprintln!("skipped: node is not installed");
        return None;
    };
    let base = machine.temp.path();
    let user = base.join("user");
    fs::create_dir_all(user.join(".config/opencode")).expect("opencode dir");
    flash_cli::agent_hooks::install(
        &user,
        Path::new(env!("CARGO_BIN_EXE_flash")),
        flash_cli::agent_hooks::Agent::OpenCode,
    )
    .expect("install plugin");
    let plugin = base.join("plugin.mjs");
    fs::copy(
        user.join(".config/opencode/plugins/flash-guard.js"),
        &plugin,
    )
    .expect("copy plugin");
    let driver = base.join("driver.mjs");
    let script = r#"
import { FlashGuard } from "./plugin.mjs"
const [directory, calls] = process.argv.slice(2)
const hooks = await FlashGuard({ directory })
const results = []
for (const [tool, args] of JSON.parse(calls)) {
  try {
    await hooks["tool.execute.before"]({ tool }, { args })
    results.push("allowed")
  } catch (error) {
    results.push(error.message)
  }
}
console.log(JSON.stringify(results))
"#;
    fs::write(&driver, script).expect("write driver");
    let output = Command::new(node)
        .arg(&driver)
        .arg(&machine.workspace)
        .arg(calls.to_string())
        .env_clear()
        .env("HOME", &user)
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_TRUST_DIR", &machine.home)
        .output()
        .expect("run node");
    common::assert_success(&output);
    Some(serde_json::from_slice(&output.stdout).expect("results"))
}

#[test]
fn each_opencode_edit_tool_is_saved_first() {
    for (tool, args) in [
        ("edit", json!({ "filePath": "notes.txt" })),
        ("write", json!({ "filePath": "notes.txt", "content": "a" })),
        ("multiedit", json!({ "filePath": "notes.txt" })),
        ("apply_patch", json!({ "patchText": PATCH })),
    ] {
        let machine = common::machine();
        machine.write("notes.txt", "before");
        let Some(results) = run_plugin(&machine, json!([[tool, args]])) else {
            return;
        };
        assert_eq!(results, ["allowed"], "{tool}");
        assert_eq!(newest_label(&machine), "agent: edit notes.txt", "{tool}");
    }
}

#[test]
fn an_opencode_edit_is_blocked_when_it_may_not_happen() {
    let machine = common::machine();
    let state = machine.home.join("enrolled/x");
    let calls = json!([["write", { "filePath": state }]]);
    let Some(results) = run_plugin(&machine, calls) else {
        return;
    };
    assert!(results[0].contains("BLOCKED"), "{results:?}");
}

/// A second protected project next to the session's one.
fn other_project(machine: &common::Machine) -> std::path::PathBuf {
    let other = machine
        .temp
        .path()
        .canonicalize()
        .expect("temp")
        .join("it's $other");
    common::new_repo(&other);
    let vault = flash_cli::project::vault_path(&machine.home, &other).expect("vault path");
    flash_engine::Vault::create(&vault).expect("create vault");
    flash_cli::project::write_workspace(&vault, &other).expect("write workspace");
    flash_cli::enrolled::refresh(&machine.home, &other).expect("enrol");
    other
}

fn snapshot_count(machine: &common::Machine, root: &Path) -> usize {
    let vault = flash_cli::project::vault_path(&machine.home, root).expect("vault path");
    let vault = flash_engine::Vault::open(&vault).expect("open vault");
    flash_engine::history::history(&vault)
        .expect("history")
        .len()
}

#[test]
fn opencode_saves_the_folder_its_shell_runs_in_and_the_session_folder() {
    let machine = common::machine();
    let other = other_project(&machine);
    let here = snapshot_count(&machine, &machine.workspace);
    let there = snapshot_count(&machine, &other);
    machine.write("new.txt", "unsaved");
    fs::write(other.join("new.txt"), "unsaved").expect("write");
    let calls = json!([["bash", { "command": "rm new.txt", "workdir": other }]]);
    let Some(results) = run_plugin(&machine, calls) else {
        return;
    };
    assert_eq!(results, ["allowed"]);
    assert_eq!(snapshot_count(&machine, &other), there + 1);
    // A command can name the session's files by their full path.
    assert_eq!(snapshot_count(&machine, &machine.workspace), here + 1);
}
