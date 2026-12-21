#![forbid(unsafe_code)]

//! Amp plugin hook.

use std::fs;
use std::path::Path;

use serde_json::json;

mod agent_hook_util;
mod common;

fn amp_payload(cwd: &Path, command: &str) -> String {
    json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "cwd": cwd,
        "tool_input": { "command": command }
    })
    .to_string()
}

#[test]
fn setup_installs_amp_plugin_and_uninstall_removes_only_ours() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".config/amp/plugins")).expect("amp plugins dir");
    fs::write(
        home.join(".config/amp/plugins/user.ts"),
        "// user plugin\nexport default function () {}\n",
    )
    .expect("write user plugin");
    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    let path = home.join(".config/amp/plugins/flash-guard.ts");
    let plugin = fs::read_to_string(&path).expect("amp plugin");
    assert!(plugin.contains("// flash-agent-hook amp"), "{plugin}");
    assert!(plugin.contains("hook\", \"--agent\", \"amp\""), "{plugin}");
    assert!(plugin.contains("reject-and-continue"), "{plugin}");
    assert!(plugin.contains("shellCommandFromToolCall"), "{plugin}");
    let user = fs::read_to_string(home.join(".config/amp/plugins/user.ts")).expect("user");
    assert!(user.contains("// user plugin"), "{user}");

    let setup_again = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup_again);
    let plugin = fs::read_to_string(&path).expect("amp plugin");
    assert_eq!(plugin.matches("// flash-agent-hook amp").count(), 1);

    let uninstall =
        agent_hook_util::run_flash(&home, &flash_home, &trust_dir, "y\n", &["uninstall"]);
    common::assert_success(&uninstall);
    assert!(!path.exists());
    assert!(home.join(".config/amp/plugins/user.ts").is_file());
}

#[test]
fn setup_refuses_a_foreign_amp_plugin() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".config/amp/plugins")).expect("amp plugins dir");
    let path = home.join(".config/amp/plugins/flash-guard.ts");
    fs::write(&path, "// foreign\nexport default function () {}\n").expect("write foreign");
    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    assert!(!setup.status.success());
    assert_eq!(
        fs::read_to_string(&path).expect("foreign"),
        "// foreign\nexport default function () {}\n"
    );
}

#[test]
fn amp_payload_checkpoints_and_malformed_blocks() {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    let output = common::hook_with_stdin(
        &machine,
        "amp",
        &amp_payload(&machine.workspace, "/usr/bin/git reset --hard HEAD"),
    );
    common::assert_success(&output);
    assert_eq!(common::snapshot_count(&machine), before + 1);
    let safe = common::hook_with_stdin(
        &machine,
        "amp",
        &amp_payload(&machine.workspace, "git status --short"),
    );
    common::assert_success(&safe);
    assert_eq!(common::snapshot_count(&machine), before + 1);

    let malformed = common::hook_with_stdin(&machine, "amp", "{\"hook_event_name\":");
    assert_eq!(malformed.status.code(), Some(2));
    assert!(
        common::stderr(&malformed).contains("invalid hook JSON"),
        "{}",
        common::stderr(&malformed)
    );
}

#[test]
fn amp_doctor_reports_missing_and_stale_plugins() {
    let temp = tempfile::tempdir().expect("temp dir");
    let home = temp.path();
    fs::create_dir_all(home.join(".config/amp")).expect("amp dir");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("Amp"), "{problems:?}");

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

    let path = home.join(".config/amp/plugins/flash-guard.ts");
    let plugin = fs::read_to_string(&path).expect("plugin");
    let exe_text = exe.to_string_lossy().to_string();
    fs::write(&path, plugin.replace(&exe_text, "/old/flash")).expect("write stale plugin");
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert!(
        problems.iter().any(|p| p.contains("another Flash binary")),
        "{problems:?}"
    );
}
