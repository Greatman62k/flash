#![forbid(unsafe_code)]

//! Crush pre-command hook (crushrc text config).

use std::fs;
use std::path::Path;

use serde_json::json;

mod agent_hook_util;
mod common;

fn crush_payload(cwd: &Path, command: &str) -> String {
    json!({
        "event": "PreToolUse",
        "hook_event_name": "PreToolUse",
        "session_id": "313909e",
        "cwd": cwd,
        "tool_name": "bash",
        "tool_input": { "command": command },
        "tool_use_id": "call_01"
    })
    .to_string()
}

#[test]
fn setup_appends_crushrc_block_and_uninstall_removes_only_it() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".config/crush")).expect("crush dir");
    let crushrc = home.join(".config/crush/crushrc");
    fs::write(
        &crushrc,
        "provider add ollama --type ollama\noption debug true\n",
    )
    .expect("write crushrc");
    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    let text = fs::read_to_string(&crushrc).expect("crushrc");
    assert!(text.contains("provider add ollama --type ollama"), "{text}");
    assert!(text.contains("option debug true"), "{text}");
    assert!(text.contains("# flash-agent-hook crush"), "{text}");
    let line = text
        .lines()
        .find(|line| line.starts_with("hook add PreToolUse"))
        .expect("hook add line");
    assert!(!line.contains("--matcher"), "{line}");
    assert!(line.contains("hook --agent crush"), "{line}");
    assert!(line.contains("--name flash-guard"), "{line}");
    assert!(line.contains("--timeout 600"), "{line}");
    assert!(line.contains("--on-error deny"), "{line}");

    let setup_again = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup_again);
    let text = fs::read_to_string(&crushrc).expect("crushrc");
    assert_eq!(text.matches("# flash-agent-hook crush").count(), 1);
    let hooks = text
        .lines()
        .filter(|line| line.starts_with("hook add PreToolUse"));
    assert_eq!(hooks.count(), 1);

    let uninstall =
        agent_hook_util::run_flash(&home, &flash_home, &trust_dir, "y\n", &["uninstall"]);
    common::assert_success(&uninstall);
    let text = fs::read_to_string(&crushrc).expect("crushrc");
    assert!(!text.contains("flash-agent-hook crush"), "{text}");
    assert!(!text.contains("hook add PreToolUse"), "{text}");
    assert!(text.contains("provider add ollama --type ollama"), "{text}");
    assert!(text.contains("option debug true"), "{text}");
}

#[test]
fn crush_payload_checkpoints_and_malformed_blocks() {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    let output = common::hook_with_stdin(
        &machine,
        "crush",
        &crush_payload(&machine.workspace, "/usr/bin/git reset --hard HEAD"),
    );
    common::assert_success(&output);
    assert_eq!(common::snapshot_count(&machine), before + 1);
    let safe = common::hook_with_stdin(
        &machine,
        "crush",
        &crush_payload(&machine.workspace, "git status --short"),
    );
    common::assert_success(&safe);
    assert_eq!(common::snapshot_count(&machine), before + 1);

    let malformed = common::hook_with_stdin(&machine, "crush", "{\"event\":");
    assert_eq_code(&malformed, 2);
    assert!(
        common::stderr(&malformed).contains("invalid hook JSON"),
        "{}",
        common::stderr(&malformed)
    );
    let missing = json!({
        "event": "PreToolUse",
        "hook_event_name": "PreToolUse",
        "cwd": machine.workspace,
        "tool_name": "bash",
        "tool_input": {}
    })
    .to_string();
    let blocked = common::hook_with_stdin(&machine, "crush", &missing);
    assert_eq_code(&blocked, 2);
}

fn assert_eq_code(output: &std::process::Output, expected: i32) {
    assert_eq!(output.status.code(), Some(expected));
}

#[test]
fn crush_doctor_reports_missing_and_disabled_hooks() {
    let temp = tempfile::tempdir().expect("temp dir");
    let home = temp.path();
    fs::create_dir_all(home.join(".config/crush")).expect("crush dir");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("Crush"), "{problems:?}");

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
    assert!(flash_cli::agent_hooks::doctor_problems(home, exe).is_empty());

    let crushrc = home.join(".config/crush/crushrc");
    let mut text = fs::read_to_string(&crushrc).expect("crushrc");
    text.push_str("hook remove PreToolUse --name flash-guard\n");
    fs::write(&crushrc, text).expect("write crushrc");
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert!(
        problems.iter().any(|p| p.contains("disabled")),
        "{problems:?}"
    );
}
