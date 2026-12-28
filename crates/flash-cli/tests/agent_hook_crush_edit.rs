#![forbid(unsafe_code)]

//! Crush beyond plain shell commands: file edits, the terminal, sub-agents,
//! tools Flash does not know, and Crush versions without `--on-error`.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

fn hook(machine: &common::Machine, cwd: &Path, tool: &str, tool_input: Value) -> Output {
    let input = json!({
        "event": "PreToolUse",
        "hook_event_name": "PreToolUse",
        "tool_name": tool,
        "cwd": cwd,
        "tool_input": tool_input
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
        .args(["hook", "--agent", "crush"])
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

#[test]
fn every_tool_that_can_change_files_is_saved_first() {
    for (tool, input) in [
        ("edit", json!({"file_path": "f.txt"})),
        ("multiedit", json!({"file_path": "f.txt"})),
        ("write", json!({"file_path": "f.txt"})),
        ("download", json!({"file_path": "f.txt", "url": "http://x"})),
        ("lsp_replace_symbol", json!({"file_path": "f.txt"})),
        ("lsp_rename", json!({"symbol": "a", "new_name": "b"})),
        ("agent", json!({"prompt": "tidy up"})),
        ("agent_dispatch", json!({"prompt": "tidy up"})),
        ("agent_send", json!({"message": "go on"})),
        ("mcp_files_delete", json!({})),
        ("my_custom_tool", json!({})),
        (
            "terminal",
            json!({"action": "start", "command": "rm f.txt"}),
        ),
        ("terminal", json!({"action": "write", "text": "rm f.txt\r"})),
        ("terminal", json!({"action": "write", "keys": ["enter"]})),
        ("terminal", json!({"action": "paste", "text": "ls"})),
        ("bash", json!({"command": "rm f.txt"})),
    ] {
        let machine = common::machine();
        machine.write("f.txt", "unsaved work\n");
        let before = machine.snapshots().len();
        let output = hook(&machine, &machine.workspace, tool, input.clone());
        common::assert_success(&output);
        assert!(
            machine.snapshots().len() > before,
            "no save for {tool} {input}"
        );
    }
}

#[test]
fn tools_that_only_read_save_nothing() {
    let machine = common::machine();
    machine.write("f.txt", "unsaved work\n");
    let before = machine.snapshots().len();
    for (tool, input) in [
        ("view", json!({"file_path": "f.txt"})),
        ("ls", json!({})),
        ("glob", json!({"pattern": "*"})),
        ("grep", json!({"pattern": "x"})),
        ("fetch", json!({"url": "http://x"})),
        ("todos", json!({})),
        ("job_output", json!({"shell_id": "1"})),
        ("terminal", json!({"action": "read"})),
        ("terminal", json!({"action": "kill"})),
    ] {
        let output = hook(&machine, &machine.workspace, tool, input);
        common::assert_success(&output);
    }
    assert_eq!(machine.snapshots().len(), before);
}

#[test]
fn working_dir_names_the_project_that_is_saved() {
    let machine = common::machine();
    machine.write("f.txt", "unsaved work\n");
    let before = machine.snapshots().len();
    let elsewhere = machine.temp.path();
    let output = hook(
        &machine,
        elsewhere,
        "bash",
        json!({"command": "rm f.txt", "working_dir": machine.workspace}),
    );
    common::assert_success(&output);
    assert!(machine.snapshots().len() > before);
}

#[test]
fn flash_off_typed_into_the_terminal_is_blocked() {
    let machine = common::machine();
    let output = hook(
        &machine,
        &machine.workspace,
        "terminal",
        json!({"action": "write", "text": "flash off\r"}),
    );
    assert_eq!(output.status.code(), Some(2), "{output:?}");
}

fn doctor(home: &Path, flash_home: &Path, trust_dir: &Path, path: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("PATH", path)
        .env("FLASH_HOME", flash_home)
        .env("FLASH_TRUST_DIR", trust_dir)
        .arg("doctor")
        .output()
        .expect("run flash doctor");
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn setup_and_doctor_follow_the_installed_crush_version() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".config/crush")).expect("crush dir");
    let bin = home.join("fake-bin");
    fs::create_dir_all(&bin).expect("bin dir");
    let crush = bin.join("crush");
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let install = |version: &str| {
        fs::write(
            &crush,
            format!("#!/bin/sh\necho 'crush version {version}'\n"),
        )
        .expect("write fake crush");
        fs::set_permissions(&crush, fs::Permissions::from_mode(0o755)).expect("chmod");
    };
    let setup = || {
        let tty = home.join("answer");
        fs::write(&tty, "n\n").expect("write answer");
        let output = Command::new(env!("CARGO_BIN_EXE_flash"))
            .current_dir(&home)
            .env_clear()
            .env("HOME", &home)
            .env("PATH", &path)
            .env("FLASH_HOME", &flash_home)
            .env("FLASH_TRUST_DIR", &trust_dir)
            .env("FLASH_TEST_TTY", &tty)
            .env("FLASH_TEST_UI_TTY", "none")
            .args(["setup", "--no-service"])
            .output()
            .expect("run flash setup");
        common::assert_success(&output);
        fs::read_to_string(home.join(".config/crush/crushrc")).expect("crushrc")
    };

    for version in ["v0.105.0", "v1.0.0"] {
        install(version);
        let text = setup();
        assert!(!text.contains("--on-error"), "{version}: {text}");
        let report = doctor(&home, &flash_home, &trust_dir, &path);
        assert!(report.contains("upgrade Crush"), "{version}: {report}");
    }

    // Upgraded: the line needs writing again, and then it fails closed.
    install("v1.1.0");
    let report = doctor(&home, &flash_home, &trust_dir, &path);
    assert!(report.contains("missing --on-error deny"), "{report}");
    let text = setup();
    assert!(text.contains("--on-error deny"), "{text}");
    let report = doctor(&home, &flash_home, &trust_dir, &path);
    assert!(!report.contains("Crush hook"), "{report}");

    // Downgraded: Crush would not start with this line.
    install("v1.0.0");
    let report = doctor(&home, &flash_home, &trust_dir, &path);
    assert!(report.contains("Crush hook"), "{report}");

    let exe = env!("CARGO_BIN_EXE_flash");
    install("v1.1.0");
    fs::write(
        home.join(".config/crush/crushrc"),
        format!(
            "# flash-agent-hook crush\nhook add PreToolUse --matcher '^bash$' --command '{exe} hook --agent crush' --name flash-guard --timeout 600 --on-error deny\n"
        ),
    )
    .expect("write old hook line");
    let report = doctor(&home, &flash_home, &trust_dir, &path);
    assert!(report.contains("Crush hook"), "{report}");
}
