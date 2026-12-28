#![forbid(unsafe_code)]

//! Factory Droid's own file-edit tools. The payloads have the shapes Droid
//! 1.33.0 sent: `Create` and `Edit` name `file_path`, `ApplyPatch` carries the
//! patch text in `input`.

use std::fs;
use std::path::Path;
use std::process::Output;

use serde_json::{Value, json};

#[allow(dead_code)] // Only part of the shared fixture is used here.
mod agent_hook_machine;
mod agent_hook_util;
mod common;

use agent_hook_machine::{Machine, machine};

fn droid(machine: &Machine, tool: &str, input: Value) -> Output {
    let payload = json!({
        "session_id": "s",
        "cwd": machine.project,
        "hook_event_name": "PreToolUse",
        "tool_name": tool,
        "tool_input": input
    });
    machine.hook("factory", &machine.project, &payload)
}

fn denied(output: &Output) -> bool {
    serde_json::from_slice::<Value>(&output.stdout)
        .is_ok_and(|answer| answer["hookSpecificOutput"]["permissionDecision"] == "deny")
}

fn patch(file: &Path) -> Value {
    json!({ "input": format!(
        "*** Begin Patch\n*** Update File: {}\n@@\n-before\n+after\n*** End Patch",
        file.display()
    ) })
}

fn flash(machine: &Machine, args: &[&str]) -> Output {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&machine.project)
        .env_clear()
        .env("HOME", &machine.home)
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_HOME", &machine.flash_home)
        .env("FLASH_TRUST_DIR", &machine.trust_dir)
        .args(args)
        .output()
        .expect("run flash");
    common::assert_success(&output);
    output
}

#[test]
fn each_droid_edit_tool_is_saved_first() {
    for tool in ["Create", "Edit", "ApplyPatch"] {
        let machine = machine();
        let file = machine.project.join("notes.txt");
        fs::write(&file, "before\n").expect("write");
        let input = match tool {
            "Create" => json!({ "file_path": file, "content": "after\n" }),
            "Edit" => json!({ "file_path": file, "old_str": "before", "new_str": "after" }),
            _ => patch(&file),
        };
        let output = droid(&machine, tool, input);
        common::assert_success(&output);
        assert!(!denied(&output), "{tool}: {output:?}");
        fs::write(&file, "after\n").expect("the edit");
        flash(&machine, &["undo", "--yes"]);
        assert_eq!(
            fs::read_to_string(&file).expect("read"),
            "before\n",
            "{tool}"
        );
    }
}

#[test]
fn a_patch_that_only_documents_flash_off_is_not_a_command() {
    let machine = machine();
    let file = machine.project.join("README.md");
    fs::write(&file, "x\n").expect("write");
    let input = json!({ "input": format!(
        "*** Begin Patch\n*** Update File: {}\n@@\n-x\n+flash off\n*** End Patch",
        file.display()
    ) });
    let output = droid(&machine, "ApplyPatch", input);
    common::assert_success(&output);
    assert!(!denied(&output), "{output:?}");
}

#[test]
fn droid_edit_tools_may_not_take_the_hook_apart() {
    let machine = machine();
    let settings = machine.home.join(".factory/settings.json");
    for (tool, input) in [
        ("Create", json!({ "file_path": settings, "content": "{}" })),
        (
            "Edit",
            json!({ "file_path": settings,
                "old_str": "hook --agent factory", "new_str": "true" }),
        ),
        ("ApplyPatch", patch(&settings)),
        (
            "Create",
            json!({ "file_path": machine.project.join(".factory/settings.json"),
                "content": "{\"hooks\":{\"hooksDisabled\":true}}" }),
        ),
    ] {
        let output = droid(&machine, tool, input.clone());
        assert!(denied(&output), "{tool} {input}: {output:?}");
    }
}

#[test]
fn droid_may_change_other_settings_beside_the_hook() {
    let machine = machine();
    let path = machine.home.join(".factory/settings.json");
    let mut settings: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("read")).expect("json");
    settings["model"] = json!("first");
    let content = serde_json::to_string_pretty(&settings).expect("text");
    for (tool, input) in [
        ("Create", json!({ "file_path": path, "content": content })),
        (
            "Edit",
            json!({ "file_path": path,
                "old_str": "\"first\"", "new_str": "\"second\"" }),
        ),
    ] {
        let output = droid(&machine, tool, input);
        assert!(!denied(&output), "{tool}: {output:?}");
        fs::write(&path, &content).expect("apply");
    }
}

#[test]
fn a_droid_edit_is_refused_when_the_save_fails() {
    let machine = machine();
    let pipe = machine.project.join("pipe");
    let made = std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .expect("mkfifo");
    assert!(made.success());
    let output = droid(
        &machine,
        "Create",
        json!({ "file_path": machine.project.join("new.txt"), "content": "n" }),
    );
    assert!(denied(&output), "{output:?}");
}

#[test]
fn setup_hooks_the_edit_tools_and_doctor_reports_an_older_entry() {
    let machine = machine();
    let path = machine.home.join(".factory/settings.json");
    let text = fs::read_to_string(&path).expect("read");
    assert!(
        text.contains("Execute|Create|Edit|ApplyPatch"),
        "matcher: {text}"
    );

    // What Flash wrote before: shell commands only.
    let older = text.replace("Execute|Create|Edit|ApplyPatch", "Execute");
    fs::write(&path, older).expect("older entry");
    let exe = env!("CARGO_BIN_EXE_flash");
    let problems = flash_cli::agent_hooks::doctor_problems(&machine.home, Path::new(exe));
    assert!(
        problems
            .iter()
            .any(|problem| problem.contains("Factory") && problem.contains("flash setup")),
        "{problems:?}"
    );

    flash(&machine, &["setup", "--no-service"]);
    let text = fs::read_to_string(&path).expect("read");
    assert!(text.contains("Execute|Create|Edit|ApplyPatch"), "{text}");
    assert_eq!(text.matches("hook --agent factory").count(), 1, "{text}");
}
