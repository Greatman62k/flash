#![forbid(unsafe_code)]

//! Gemini CLI and Qwen Code can run a shell command in a folder other than the
//! session's, named in `tool_input`. That folder is the one to save.

use std::path::Path;

use serde_json::json;

mod agent_hook_util;
mod common;

/// The agent, its hook event and its shell tool's folder argument.
const AGENTS: [(&str, &str, &str); 2] = [
    ("gemini", "BeforeTool", "dir_path"),
    ("qwen", "PreToolUse", "directory"),
];

fn payload(event: &str, argument: &str, session: &Path, folder: &Path, command: &str) -> String {
    let mut input = json!({ "command": command });
    input[argument] = json!(folder);
    json!({
        "cwd": session,
        "hook_event_name": event,
        "tool_name": "run_shell_command",
        "tool_input": input,
    })
    .to_string()
}

#[test]
fn a_command_run_in_another_project_saves_that_project() {
    for (agent, event, argument) in AGENTS {
        let machine = common::machine();
        let other = machine.other_project();
        let before = machine.saves_in(&other);
        let input = payload(event, argument, &machine.workspace, &other, "rm notes.txt");
        std::fs::write(other.join("notes.txt"), "only copy\n").expect("write");

        common::assert_success(&common::hook_with_stdin(&machine, agent, &input));

        assert!(machine.saves_in(&other) > before, "{agent}: not saved");
    }
}

#[test]
fn a_relative_folder_is_taken_from_the_session_folder() {
    for (agent, event, argument) in AGENTS {
        let machine = common::machine();
        let other = machine.other_project();
        let before = machine.saves_in(&other);
        let relative = Path::new("../other");
        let input = payload(
            event,
            argument,
            &machine.workspace,
            relative,
            "rm notes.txt",
        );
        std::fs::write(other.join("notes.txt"), "only copy\n").expect("write");

        common::assert_success(&common::hook_with_stdin(&machine, agent, &input));

        assert!(machine.saves_in(&other) > before, "{agent}: not saved");
    }
}

#[test]
fn a_git_command_is_judged_in_the_folder_it_runs_in() {
    for (agent, event, argument) in AGENTS {
        let machine = common::machine();
        let other = machine.other_project();
        let before = machine.saves_in(&other);
        std::fs::write(other.join("tracked.txt"), "uncommitted\n").expect("write");
        let command = "git checkout -- .";
        let input = payload(event, argument, &machine.workspace, &other, command);

        common::assert_success(&common::hook_with_stdin(&machine, agent, &input));

        assert!(machine.saves_in(&other) > before, "{agent}: not saved");
    }
}

#[test]
fn a_file_in_the_session_project_named_from_elsewhere_is_still_saved() {
    for (agent, event, argument) in AGENTS {
        let machine = common::machine();
        let other = machine.other_project();
        let file = machine.write("keep.txt", "only copy\n");
        let before = common::snapshot_count(&machine);
        let command = format!("rm {}", file.display());
        let input = payload(event, argument, &machine.workspace, &other, &command);

        common::assert_success(&common::hook_with_stdin(&machine, agent, &input));

        assert!(
            common::snapshot_count(&machine) > before,
            "{agent}: not saved"
        );
    }
}

/// Qwen Code's `monitor` runs a shell command too, so the installed hook has
/// to be asked about it, and an install from before has to be brought up to date.
#[test]
fn setup_has_qwen_call_the_hook_for_monitor_commands() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    let settings = home.join(".qwen/settings.json");
    std::fs::create_dir_all(home.join(".qwen")).expect("qwen dir");
    let setup = || {
        let args = ["setup", "--no-service"];
        common::assert_success(&agent_hook_util::run_flash(
            &home,
            &flash_home,
            &trust_dir,
            "n\n",
            &args,
        ));
        std::fs::read_to_string(&settings).expect("settings")
    };
    let installed = setup();
    assert!(installed.contains("|monitor|"), "{installed}");

    std::fs::write(&settings, installed.replace("|monitor|", "|")).expect("older entry");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let problems = flash_cli::agent_hooks::doctor_problems(&home, exe);
    assert!(
        problems.iter().any(|p| p.contains("matcher misses")),
        "{problems:?}"
    );

    assert!(setup().contains("|monitor|"));
}
