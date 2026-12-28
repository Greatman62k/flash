#![forbid(unsafe_code)]

//! What an agent actually receives from `flash hook`, and whether its own
//! settings stop the command when the hook fails.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

fn hook(machine: &common::Machine, agent: &str, tool: &str, command: &str) -> Output {
    let input = json!({
        "hook_event_name": "PreToolUse",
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
    child.wait_with_output().expect("wait for flash hook")
}

/// A machine where `flash setup` has run, so the first command protects a project.
fn set_up_machine() -> common::Machine {
    let machine = common::machine();
    fs::write(machine.home.join("SETUP"), b"flash setup ran here\n").expect("setup marker");
    machine
}

fn context(output: &Output) -> String {
    common::assert_success(output);
    let reply: Value = serde_json::from_slice(&output.stdout).expect("one JSON object");
    assert_eq!(reply["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    assert!(
        reply["hookSpecificOutput"]
            .get("permissionDecision")
            .is_none(),
        "a warning must not approve or deny"
    );
    let shown = reply["systemMessage"].as_str().expect("systemMessage");
    let told = reply["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .expect("additionalContext");
    assert_eq!(shown, told, "the user and the model are told the same");
    told.to_string()
}

fn switch_off(machine: &common::Machine) {
    common::assert_success(&machine.flash("y\n", &["off"]));
}

#[test]
fn protection_off_reaches_the_model_before_a_guarded_command() {
    for agent in ["claude", "codex"] {
        let machine = common::machine();
        switch_off(&machine);

        let told = context(&hook(&machine, agent, "Bash", "git reset --hard"));

        assert!(told.contains("protection is OFF"), "{agent}: {told}");
        assert!(told.contains("flash on"), "{agent}: {told}");
    }
}

#[test]
fn protection_off_is_not_announced_for_a_safe_command() {
    let machine = common::machine();
    switch_off(&machine);

    let output = hook(&machine, "claude", "Bash", "git status");

    common::assert_success(&output);
    assert_eq!(common::stdout(&output), "");
}

#[test]
fn a_project_that_could_not_be_protected_is_reported_to_the_model() {
    let machine = set_up_machine();
    // The enrolment record stays, so Flash will not quietly start over.
    fs::remove_dir_all(machine.vault_root()).expect("remove vault");

    let told = context(&hook(&machine, "claude", "Bash", "ls"));

    assert!(told.contains("not protected yet"), "{told}");
}

fn patch(line: &str, target: &str) -> String {
    format!("*** Begin Patch\n*** Add File: {target}\n+{line}\n*** End Patch")
}

#[test]
fn a_codex_patch_is_not_read_as_a_shell_command() {
    let machine = set_up_machine();
    let state = machine.home.join("projects");
    for line in [
        "flash off".to_string(),
        "flash uninstall".to_string(),
        format!("history lives in {}", state.display()),
        "git reset --hard".to_string(),
    ] {
        let before = machine.snapshots().len();

        let output = hook(&machine, "codex", "apply_patch", &patch(&line, "doc.md"));

        common::assert_success(&output);
        // The project is saved as for any edit; no line is taken for a Git command.
        assert!(machine.snapshots().len() > before, "{line}");
        for entry in machine.snapshots() {
            let label = entry.snapshot.label.unwrap_or_default();
            assert!(!label.starts_with("guard: "), "{line}: {label}");
        }
    }
}

#[test]
fn a_codex_patch_still_saves_the_first_snapshot() {
    let machine = set_up_machine();
    assert!(machine.snapshots().is_empty());

    let output = hook(&machine, "codex", "apply_patch", &patch("hello", "doc.md"));

    common::assert_success(&output);
    // The baseline, then the save before this edit.
    let snapshots = machine.snapshots();
    assert_eq!(snapshots.len(), 2);
    assert_eq!(
        snapshots[0].snapshot.label.as_deref(),
        Some("agent: edit doc.md")
    );
}

#[test]
fn a_codex_patch_may_not_write_flash_state() {
    let machine = common::machine();
    let marker = machine.vault_root().join("DISABLED");
    let relative = format!(
        "../{}",
        marker
            .strip_prefix(machine.workspace.parent().expect("parent"))
            .expect("same base")
            .display()
    );
    let link = machine.workspace.join("link");
    std::os::unix::fs::symlink(&machine.home, &link).expect("symlink");
    let through_link = format!(
        "link/{}",
        marker
            .strip_prefix(&machine.home)
            .expect("under home")
            .display()
    );
    let enrolled = machine.home.join("enrolled/record");
    for target in [
        marker.display().to_string(),
        relative,
        through_link,
        enrolled.display().to_string(),
    ] {
        for text in [
            patch("disabled", &target),
            format!("*** Begin Patch\n*** Delete File: {target}\n*** End Patch"),
            format!("*** Begin Patch\n*** Update File: a\n*** Move to: {target}\n*** End Patch"),
        ] {
            let output = hook(&machine, "codex", "apply_patch", &text);

            assert_eq!(output.status.code(), Some(2), "{text}");
            assert!(
                common::stderr(&output).contains("only a person"),
                "{}",
                common::stderr(&output)
            );
        }
    }
}

fn setup(home: &Path, flash_home: &Path, trust_dir: &Path, args: &[&str]) -> Output {
    agent_hook_util::run_flash(home, flash_home, trust_dir, "n\n", args)
}

fn flash_hook(path: &Path, agent: &str) -> Value {
    let settings: Value =
        serde_json::from_str(&fs::read_to_string(path).expect("settings")).expect("json");
    let marker = format!("hook --agent {agent}");
    settings["hooks"]
        .as_object()
        .expect("hooks")
        .values()
        .flat_map(|groups| groups.as_array().into_iter().flatten())
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .find(|hook| {
            hook["command"]
                .as_str()
                .is_some_and(|c| c.contains(&marker))
        })
        .expect("Flash hook")
        .clone()
}

#[test]
fn claude_code_blocks_when_the_hook_fails_and_doctor_reports_an_old_entry() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".claude")).expect("claude dir");
    common::assert_success(&setup(
        &home,
        &flash_home,
        &trust_dir,
        &["setup", "--no-service"],
    ));
    let path = home.join(".claude/settings.json");
    let ours = flash_hook(&path, "claude");
    assert_eq!(ours["onFailure"], "block");
    assert_eq!(ours["timeout"], 600);

    // Rows go to stdout and the problems behind them to stderr.
    let doctor = || {
        let output = setup(&home, &flash_home, &trust_dir, &["doctor"]);
        common::stdout(&output) + &common::stderr(&output)
    };
    let fresh = doctor();
    assert!(fresh.contains("Agent hooks"), "{fresh}");
    assert!(!fresh.contains("out of date"), "{fresh}");

    // What an earlier Flash wrote.
    let mut settings: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("settings")).expect("json");
    let hook = &mut settings["hooks"]["PreToolUse"][0]["hooks"][0];
    hook.as_object_mut().expect("hook").remove("onFailure");
    hook["timeout"] = json!(300);
    fs::write(&path, settings.to_string()).expect("write old settings");

    let report = doctor();
    assert!(
        report.contains("Claude Code hook is out of date"),
        "{report}"
    );
}

#[test]
fn each_agent_gets_a_timeout_in_its_own_unit() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    for dir in [".qwen", ".gemini", ".codex"] {
        fs::create_dir_all(home.join(dir)).expect("agent dir");
    }
    common::assert_success(&setup(
        &home,
        &flash_home,
        &trust_dir,
        &["setup", "--no-service"],
    ));

    // Qwen reads 1000 or more as milliseconds, so this is 600 s old or new.
    let qwen = flash_hook(&home.join(".qwen/settings.json"), "qwen");
    assert_eq!(qwen["timeout"], 600_000);
    let gemini = flash_hook(&home.join(".gemini/settings.json"), "gemini");
    assert_eq!(gemini["timeout"], 600_000);
    // Codex asks the user to trust a changed hook again and skips it until then.
    let codex = flash_hook(&home.join(".codex/hooks.json"), "codex");
    assert_eq!(codex["timeout"], 300);
    assert!(codex.get("onFailure").is_none());
}

#[test]
fn a_checkpointed_command_still_answers_with_clean_json() {
    let machine = set_up_machine();

    // No service is running here, so there is a warning to carry.
    let told = context(&hook(&machine, "claude", "Bash", "git reset --hard"));

    assert!(told.contains("background service"), "{told}");
    assert!(!machine.snapshots().is_empty());
}
