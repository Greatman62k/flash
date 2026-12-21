#![forbid(unsafe_code)]

//! Gemini CLI pre-command hook: config merge, payload fixture, doctor.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};
use tempfile::tempdir;

mod common;

fn run_flash(
    home: &Path,
    flash_home: &Path,
    trust_dir: &Path,
    answer: &str,
    args: &[&str],
) -> Output {
    let tty = home.join("answer");
    fs::write(&tty, answer).expect("write answer");
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_HOME", flash_home)
        .env("FLASH_TRUST_DIR", trust_dir)
        .env("FLASH_TEST_TTY", &tty)
        .env("FLASH_TEST_UI_TTY", "none")
        .args(args)
        .output()
        .expect("run flash")
}

fn gemini_payload(cwd: &Path, command: &str) -> String {
    json!({
        "session_id": "sess-1",
        "transcript_path": "/tmp/gemini-transcript.json",
        "cwd": cwd,
        "hook_event_name": "BeforeTool",
        "timestamp": "2026-12-21T10:00:00.000Z",
        "tool_name": "run_shell_command",
        "tool_input": { "command": command }
    })
    .to_string()
}

#[test]
fn setup_installs_gemini_hook_and_uninstall_removes_only_ours() {
    let temp = tempdir().expect("temp dir");
    let home = temp.path().join("home");
    let flash_home = temp.path().join("flash-home");
    let trust_dir = temp.path().join("trust");
    fs::create_dir_all(home.join(".gemini")).expect("gemini dir");
    fs::create_dir_all(&flash_home).expect("flash home");
    fs::create_dir_all(&trust_dir).expect("trust dir");
    fs::write(
        home.join(".gemini/settings.json"),
        r#"{"theme":"dark","hooks":{"BeforeTool":[{"matcher":"write_file","hooks":[{"type":"command","command":"echo user-hook"}]}]}}"#,
    )
    .expect("write gemini settings");

    let setup = run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    let settings: Value = serde_json::from_str(
        &fs::read_to_string(home.join(".gemini/settings.json")).expect("settings"),
    )
    .expect("json");
    assert_eq!(settings["theme"], "dark");
    let groups = settings["hooks"]["BeforeTool"].as_array().expect("array");
    assert!(groups.iter().any(|group| {
        group["hooks"].as_array().is_some_and(|hooks| {
            hooks.iter().any(|hook| {
                hook["command"]
                    .as_str()
                    .is_some_and(|c| c.contains("hook --agent gemini"))
            })
        })
    }));
    assert!(groups.iter().any(|group| {
        group["hooks"].as_array().is_some_and(|hooks| {
            hooks.iter().any(|hook| {
                hook["command"]
                    .as_str()
                    .is_some_and(|c| c.contains("echo user-hook"))
            })
        })
    }));
    let ours = groups
        .iter()
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .find(|hook| {
            hook["command"]
                .as_str()
                .is_some_and(|c| c.contains("hook --agent gemini"))
        })
        .expect("gemini hook");
    assert_eq!(ours["timeout"], 30_000);
    assert_eq!(ours["name"], "flash-guard");

    let setup_again = run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup_again);
    let settings: Value = serde_json::from_str(
        &fs::read_to_string(home.join(".gemini/settings.json")).expect("settings"),
    )
    .expect("json");
    let count = settings["hooks"]["BeforeTool"]
        .as_array()
        .expect("array")
        .iter()
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .filter(|hook| {
            hook["command"]
                .as_str()
                .is_some_and(|c| c.contains("hook --agent gemini"))
        })
        .count();
    assert_eq!(count, 1);

    let uninstall = run_flash(&home, &flash_home, &trust_dir, "y\n", &["uninstall"]);
    common::assert_success(&uninstall);
    let settings: Value = serde_json::from_str(
        &fs::read_to_string(home.join(".gemini/settings.json")).expect("settings"),
    )
    .expect("json");
    let groups = settings["hooks"]["BeforeTool"].as_array().expect("array");
    assert!(groups.iter().all(|group| {
        group["hooks"].as_array().is_none_or(|hooks| {
            hooks.iter().all(|hook| {
                !hook["command"]
                    .as_str()
                    .is_some_and(|c| c.contains("hook --agent gemini"))
            })
        })
    }));
    assert!(groups.iter().any(|group| {
        group["hooks"].as_array().is_some_and(|hooks| {
            hooks.iter().any(|hook| {
                hook["command"]
                    .as_str()
                    .is_some_and(|c| c.contains("echo user-hook"))
            })
        })
    }));
}

#[test]
fn gemini_before_tool_payload_checkpoints_guarded_git() {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    let output = common::hook_with_stdin(
        &machine,
        "gemini",
        &gemini_payload(&machine.workspace, "/usr/bin/git reset --hard HEAD"),
    );
    common::assert_success(&output);
    assert_eq!(common::snapshot_count(&machine), before + 1);
    let safe = common::hook_with_stdin(
        &machine,
        "gemini",
        &gemini_payload(&machine.workspace, "git status --short"),
    );
    common::assert_success(&safe);
    assert_eq!(common::snapshot_count(&machine), before + 1);
    let other_tool = json!({
        "hook_event_name": "BeforeTool",
        "tool_name": "write_file",
        "cwd": machine.workspace,
        "tool_input": { "path": "x" }
    })
    .to_string();
    let allowed = common::hook_with_stdin(&machine, "gemini", &other_tool);
    common::assert_success(&allowed);
    assert_eq!(common::snapshot_count(&machine), before + 1);
}

#[test]
fn gemini_malformed_or_missing_command_blocks() {
    let machine = common::machine();
    let malformed = common::hook_with_stdin(&machine, "gemini", "{\"hook_event_name\":");
    assert_eq!(malformed.status.code(), Some(2));
    assert!(
        common::stderr(&malformed).contains("invalid hook JSON"),
        "{}",
        common::stderr(&malformed)
    );
    let missing = json!({
        "hook_event_name": "BeforeTool",
        "tool_name": "run_shell_command",
        "cwd": machine.workspace,
        "tool_input": {}
    })
    .to_string();
    let blocked = common::hook_with_stdin(&machine, "gemini", &missing);
    assert_eq!(blocked.status.code(), Some(2));
    assert!(
        common::stderr(&blocked).contains("command"),
        "{}",
        common::stderr(&blocked)
    );
}

#[test]
fn gemini_doctor_reports_missing_and_disabled_hooks() {
    let temp = tempdir().expect("temp dir");
    let home = temp.path();
    fs::create_dir_all(home.join(".gemini")).expect("gemini dir");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("Gemini CLI"), "{problems:?}");

    let settings_path = home.join(".gemini/settings.json");
    let flash_home = home.join("flash-home");
    let trust_dir = home.join("trust");
    fs::create_dir_all(&flash_home).expect("flash home");
    fs::create_dir_all(&trust_dir).expect("trust dir");
    let setup = run_flash(
        home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    assert!(flash_cli::agent_hooks::doctor_problems(home, exe).is_empty());

    let mut settings: Value =
        serde_json::from_str(&fs::read_to_string(&settings_path).expect("settings")).expect("json");
    settings["hooksConfig"] = json!({ "disabled": ["flash-guard"] });
    fs::write(&settings_path, settings.to_string()).expect("write settings");
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert!(
        problems.iter().any(|p| p.contains("disabled")),
        "{problems:?}"
    );
}
