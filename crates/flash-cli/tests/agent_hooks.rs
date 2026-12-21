#![forbid(unsafe_code)]

//! Agent pre-command hook tests through the real binary.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::json;
use tempfile::tempdir;

mod common;

fn payload(cwd: &Path, command: &str) -> String {
    json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "cwd": cwd,
        "tool_input": { "command": command }
    })
    .to_string()
}

fn hook_command(machine: &common::Machine, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
    command
        .current_dir(&machine.workspace)
        .env_clear()
        .env("HOME", machine.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_TRUST_DIR", &machine.home)
        .args(args);
    command
}

fn run_hook_with_stdin(machine: &common::Machine, input: &str) -> Output {
    let mut child = hook_command(machine, &["hook", "--agent", "claude"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn flash hook");
    child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write hook input");
    child.wait_with_output().expect("wait for flash hook")
}

fn snapshot_count(machine: &common::Machine) -> usize {
    machine.snapshots().len()
}

#[test]
fn hook_checkpoints_an_absolute_git_command() {
    let machine = common::machine();
    let before = snapshot_count(&machine);
    let output = run_hook_with_stdin(
        &machine,
        &payload(&machine.workspace, "/usr/bin/git reset --hard HEAD"),
    );
    common::assert_success(&output);
    let snapshots = machine.snapshots();
    assert_eq!(snapshots.len(), before + 1);
    let label = snapshots[0].snapshot.label.as_deref().unwrap_or("");
    assert!(label.contains("git reset --hard HEAD"), "{label}");
}

#[test]
fn hook_allows_a_safe_git_command_without_a_checkpoint() {
    let machine = common::machine();
    let before = snapshot_count(&machine);
    let output = run_hook_with_stdin(&machine, &payload(&machine.workspace, "git status --short"));
    common::assert_success(&output);
    assert_eq!(snapshot_count(&machine), before);
}

#[test]
fn hook_does_not_treat_quoted_text_as_a_git_command() {
    let machine = common::machine();
    let before = snapshot_count(&machine);
    let output = run_hook_with_stdin(
        &machine,
        &payload(&machine.workspace, "echo \"git reset --hard\""),
    );
    common::assert_success(&output);
    assert_eq!(snapshot_count(&machine), before);
}

#[test]
fn hook_checkpoints_git_inside_shell_c() {
    let machine = common::machine();
    let before = snapshot_count(&machine);
    let output = run_hook_with_stdin(
        &machine,
        &payload(&machine.workspace, "bash -c '/usr/bin/git clean -fdx'"),
    );
    common::assert_success(&output);
    assert_eq!(snapshot_count(&machine), before + 1);
}

#[test]
fn hook_checkpoints_a_chained_command_once() {
    let machine = common::machine();
    let before = snapshot_count(&machine);
    let output = run_hook_with_stdin(
        &machine,
        &payload(
            &machine.workspace,
            "git reset --hard HEAD && /usr/bin/git clean -fdx",
        ),
    );
    common::assert_success(&output);
    assert_eq!(snapshot_count(&machine), before + 1);
}

#[test]
fn hook_tracks_cd_before_the_git_command() {
    let machine = common::machine();
    let before = snapshot_count(&machine);
    let command = format!(
        "cd {} && /usr/bin/git reset --hard HEAD",
        machine.workspace.display()
    );
    let output = run_hook_with_stdin(&machine, &payload(machine.temp.path(), &command));
    common::assert_success(&output);
    assert_eq!(snapshot_count(&machine), before + 1);
}

#[test]
fn hook_blocks_when_the_checkpoint_fails() {
    let machine = common::machine();
    let fifo = machine.workspace.join("pipe");
    let status = Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(status.success());
    let before = snapshot_count(&machine);
    let output = run_hook_with_stdin(&machine, &payload(&machine.workspace, "git reset --hard"));
    assert_eq!(output.status.code(), Some(2));
    let stderr = common::stderr(&output);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert!(stderr.contains("FIFO"), "{stderr}");
    assert_eq!(snapshot_count(&machine), before);
}

#[test]
fn hook_blocks_a_shell_payload_without_a_command() {
    let machine = common::machine();
    let payload = json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "cwd": machine.workspace
    })
    .to_string();
    let output = run_hook_with_stdin(&machine, &payload);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        common::stderr(&output).contains("command"),
        "{}",
        common::stderr(&output)
    );
}

#[test]
fn hook_ignores_other_events() {
    let machine = common::machine();
    let before = snapshot_count(&machine);
    let payload = json!({
        "hook_event_name": "PostToolUse",
        "tool_name": "Bash",
        "cwd": machine.workspace,
        "tool_input": { "command": "git reset --hard" }
    })
    .to_string();
    let output = run_hook_with_stdin(&machine, &payload);
    common::assert_success(&output);
    assert_eq!(snapshot_count(&machine), before);
}

#[test]
fn hook_supports_explicit_command_and_cwd_for_other_agents() {
    let machine = common::machine();
    let before = snapshot_count(&machine);
    let output = hook_command(
        &machine,
        &[
            "hook",
            "--agent",
            "other",
            "--cwd",
            machine.workspace.to_str().expect("utf-8 workspace"),
            "--command",
            "env PATH=/usr/bin:/bin git reset --hard HEAD",
        ],
    )
    .output()
    .expect("run flash hook");
    common::assert_success(&output);
    assert_eq!(snapshot_count(&machine), before + 1);
}

#[test]
fn hook_can_block_an_absolute_git_command_even_if_path_is_not_used() {
    // The hook does not run the command; it only checks that a checkpoint was
    // taken before the agent runs it.
    let machine = common::machine();
    let before = snapshot_count(&machine);
    let output = run_hook_with_stdin(
        &machine,
        &payload(&machine.workspace, "sudo /usr/bin/git reset --hard HEAD"),
    );
    common::assert_success(&output);
    assert_eq!(snapshot_count(&machine), before + 1);
}

#[test]
fn hook_agent_configs_are_installed_idempotently_and_removed() {
    let temp = tempdir().expect("temp dir");
    let home = temp.path();
    fs::create_dir_all(home.join(".claude")).expect("claude dir");
    fs::create_dir_all(home.join(".codex")).expect("codex dir");
    fs::create_dir_all(home.join(".config/opencode")).expect("opencode dir");
    fs::write(
        home.join(".claude/settings.json"),
        r#"{"permissions":{"allow":["Bash(ls *)"]},"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"echo user-hook"}]}]}}"#,
    )
    .expect("write claude settings");
    fs::write(
        home.join(".codex/hooks.json"),
        r#"{"hooks":{"PostToolUse":[{"matcher":".*","hooks":[{"type":"command","command":"echo user-hook"}]}]}}"#,
    )
    .expect("write codex hooks");
    let exe = Path::new("/home/sam/.local/bin/flash");

    let installed = flash_cli::agent_hooks::install_all(home, exe).expect("install hooks");
    assert_eq!(installed.len(), 3, "{installed:?}");

    let claude: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(home.join(".claude/settings.json")).expect("read"),
    )
    .expect("json");
    assert_eq!(claude["permissions"]["allow"][0], "Bash(ls *)");
    let claude_hooks = claude["hooks"]["PreToolUse"].as_array().expect("array");
    assert!(claude_hooks.iter().any(|group| {
        group["hooks"].as_array().is_some_and(|hooks| {
            hooks.iter().any(|hook| {
                hook["command"]
                    .as_str()
                    .is_some_and(|c| c.contains("hook --agent claude"))
            })
        })
    }));
    assert!(claude_hooks.iter().any(|group| {
        group["hooks"].as_array().is_some_and(|hooks| {
            hooks.iter().any(|hook| {
                hook["command"]
                    .as_str()
                    .is_some_and(|c| c.contains("user-hook"))
            })
        })
    }));

    let codex: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(home.join(".codex/hooks.json")).expect("read"))
            .expect("json");
    assert!(
        codex["hooks"]["PostToolUse"]
            .as_array()
            .is_some_and(|groups| {
                groups.iter().any(|group| {
                    group["hooks"].as_array().is_some_and(|hooks| {
                        hooks.iter().any(|hook| {
                            hook["command"]
                                .as_str()
                                .is_some_and(|c| c.contains("user-hook"))
                        })
                    })
                })
            })
    );
    assert!(
        codex["hooks"]["PreToolUse"]
            .as_array()
            .is_some_and(|groups| {
                groups.iter().any(|group| {
                    group["hooks"].as_array().is_some_and(|hooks| {
                        hooks.iter().any(|hook| {
                            hook["command"]
                                .as_str()
                                .is_some_and(|c| c.contains("hook --agent codex"))
                        })
                    })
                })
            })
    );

    let plugin = fs::read_to_string(home.join(".config/opencode/plugins/flash-guard.js"))
        .expect("opencode plugin");
    assert!(plugin.contains("// flash-agent-hook opencode"), "{plugin}");
    assert!(
        plugin.contains("\"hook\", \"--agent\", \"opencode\""),
        "{plugin}"
    );

    // A second setup must not add duplicates.
    flash_cli::agent_hooks::install_all(home, exe).expect("install again");
    let claude: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(home.join(".claude/settings.json")).expect("read"),
    )
    .expect("json");
    let count = claude["hooks"]["PreToolUse"]
        .as_array()
        .expect("array")
        .iter()
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .filter(|hook| {
            hook["command"]
                .as_str()
                .is_some_and(|c| c.contains("hook --agent claude"))
        })
        .count();
    assert_eq!(count, 1);

    let removed = flash_cli::agent_hooks::remove_all(home).expect("remove hooks");
    assert_eq!(removed.len(), 3, "{removed:?}");
    let claude: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(home.join(".claude/settings.json")).expect("read"),
    )
    .expect("json");
    assert_eq!(claude["permissions"]["allow"][0], "Bash(ls *)");
    assert!(
        claude["hooks"]["PreToolUse"]
            .as_array()
            .is_some_and(|groups| {
                groups.iter().any(|group| {
                    group["hooks"].as_array().is_some_and(|hooks| {
                        hooks.iter().any(|hook| {
                            hook["command"]
                                .as_str()
                                .is_some_and(|c| c.contains("user-hook"))
                        })
                    })
                })
            })
    );
    assert!(
        !home
            .join(".config/opencode/plugins/flash-guard.js")
            .exists()
    );
    assert!(
        !home
            .join(".config/opencode/plugins/flash-guard.js")
            .exists()
    );
}

#[test]
fn hook_handles_git_dash_c_from_outside_the_workspace() {
    let machine = common::machine();
    let before = snapshot_count(&machine);
    let command = format!(
        "/usr/bin/git -C {} reset --hard HEAD",
        machine.workspace.display()
    );
    let output = run_hook_with_stdin(&machine, &payload(machine.temp.path(), &command));
    common::assert_success(&output);
    assert_eq!(snapshot_count(&machine), before + 1);
}

#[test]
fn hook_blocks_a_linked_worktree_without_saving_a_pair() {
    let machine = common::machine();
    let linked = common::linked::linked(&machine, "feature");
    let before = snapshot_count(&machine);
    let output = run_hook_with_stdin(&machine, &payload(&linked, "git reset --hard HEAD"));
    assert_eq!(output.status.code(), Some(2));
    let stderr = common::stderr(&output);
    assert!(stderr.contains("linked-worktree"), "{stderr}");
    assert_eq!(snapshot_count(&machine), before);
    let vault_root = flash_cli::project::vault_path(&machine.home, &linked).expect("vault path");
    let vault = flash_engine::Vault::open(&vault_root).expect("open linked vault");
    assert!(flash_engine::history(&vault).expect("history").is_empty());
}
