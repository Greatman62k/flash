#![forbid(unsafe_code)]

//! Cursor `hooks.json` pre-command hook.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

fn cursor_shell_payload(cwd: &Path, command: &str) -> String {
    json!({
        "command": command,
        "cwd": cwd,
        "sandbox": false
    })
    .to_string()
}

#[test]
fn setup_merges_cursor_hooks_and_uninstall_removes_only_ours() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".cursor")).expect("cursor dir");
    fs::write(
        home.join(".cursor/hooks.json"),
        r#"{"version":1,"hooks":{"beforeShellExecution":[{"command":"./hooks/user.sh","timeout":10}],"afterFileEdit":[{"command":"./hooks/format.sh"}]}}"#,
    )
    .expect("write cursor hooks");

    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    let hooks: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".cursor/hooks.json")).expect("hooks"))
            .expect("json");
    assert_eq!(hooks["version"], 1);
    let shell = hooks["hooks"]["beforeShellExecution"]
        .as_array()
        .expect("array");
    assert!(shell.iter().any(|entry| {
        entry["command"]
            .as_str()
            .is_some_and(|c| c.contains("hook --agent cursor"))
    }));
    assert!(shell.iter().any(|entry| {
        entry["command"]
            .as_str()
            .is_some_and(|c| c.contains("user.sh"))
    }));
    assert!(hooks["hooks"]["afterFileEdit"].as_array().is_some_and(|a| {
        a.iter().any(|entry| {
            entry["command"]
                .as_str()
                .is_some_and(|c| c.contains("format.sh"))
        })
    }));
    let ours = shell
        .iter()
        .find(|entry| {
            entry["command"]
                .as_str()
                .is_some_and(|c| c.contains("hook --agent cursor"))
        })
        .expect("cursor hook");
    assert_eq!(ours["failClosed"], true);
    assert_eq!(ours["timeout"], 600);
    let edit = &hooks["hooks"]["preToolUse"][0];
    assert_eq!(edit["failClosed"], true);
    assert!(
        edit["matcher"]
            .as_str()
            .is_some_and(|m| m.contains("StrReplace"))
    );

    let setup_again = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup_again);
    let hooks: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".cursor/hooks.json")).expect("hooks"))
            .expect("json");
    let count = hooks["hooks"]["beforeShellExecution"]
        .as_array()
        .expect("array")
        .iter()
        .filter(|entry| {
            entry["command"]
                .as_str()
                .is_some_and(|c| c.contains("hook --agent cursor"))
        })
        .count();
    assert_eq!(count, 1);

    let uninstall =
        agent_hook_util::run_flash(&home, &flash_home, &trust_dir, "y\n", &["uninstall"]);
    common::assert_success(&uninstall);
    let hooks: Value =
        serde_json::from_str(&fs::read_to_string(home.join(".cursor/hooks.json")).expect("hooks"))
            .expect("json");
    let shell = hooks["hooks"]["beforeShellExecution"]
        .as_array()
        .expect("array");
    assert_eq!(hooks["hooks"]["preToolUse"], json!([]));
    assert!(shell.iter().all(|entry| {
        !entry["command"]
            .as_str()
            .is_some_and(|c| c.contains("hook --agent cursor"))
    }));
    assert!(shell.iter().any(|entry| {
        entry["command"]
            .as_str()
            .is_some_and(|c| c.contains("user.sh"))
    }));
}

#[test]
fn cursor_invalid_json_is_never_rewritten() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".cursor")).expect("cursor dir");
    let path = home.join(".cursor/hooks.json");
    fs::write(&path, "{not json").expect("write invalid");
    let setup = agent_hook_util::run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    assert!(!setup.status.success());
    assert_eq!(fs::read_to_string(&path).expect("invalid"), "{not json");
}

#[test]
fn cursor_before_shell_execution_allows_with_json_and_checkpoints() {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    let output = common::hook_with_stdin(
        &machine,
        "cursor",
        &cursor_shell_payload(&machine.workspace, "/usr/bin/git reset --hard HEAD"),
    );
    common::assert_success(&output);
    let allowed: Value = serde_json::from_slice(&output.stdout).expect("cursor allow JSON");
    assert_eq!(allowed["permission"], "allow");
    assert_eq!(common::snapshot_count(&machine), before + 1);

    let safe = common::hook_with_stdin(
        &machine,
        "cursor",
        &cursor_shell_payload(&machine.workspace, "git status --short"),
    );
    common::assert_success(&safe);
    let allowed: Value = serde_json::from_slice(&safe.stdout).expect("cursor allow JSON");
    assert_eq!(allowed["permission"], "allow");
    assert_eq!(common::snapshot_count(&machine), before + 1);

    let pre_tool = json!({
        "tool_name": "Shell",
        "tool_input": { "command": "git clean -fdx", "working_directory": machine.workspace },
        "tool_use_id": "abc123",
        "cwd": machine.workspace
    })
    .to_string();
    let output = common::hook_with_stdin(&machine, "cursor", &pre_tool);
    common::assert_success(&output);
    assert_eq!(common::snapshot_count(&machine), before + 2);
}

#[test]
fn cursor_fifo_blocks_with_permission_deny() {
    let machine = common::machine();
    let fifo = machine.workspace.join("pipe");
    let status = Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(status.success());
    let before = common::snapshot_count(&machine);
    let blocked = common::hook_with_stdin(
        &machine,
        "cursor",
        &cursor_shell_payload(&machine.workspace, "git reset --hard"),
    );
    assert_eq!(blocked.status.code(), Some(0));
    let denied: Value = serde_json::from_slice(&blocked.stdout).expect("cursor deny JSON");
    assert_eq!(denied["permission"], "deny");
    assert!(
        denied["user_message"]
            .as_str()
            .is_some_and(|m| m.contains("FIFO")),
        "{denied}"
    );
    assert!(
        denied["agent_message"]
            .as_str()
            .is_some_and(|m| m.contains("FIFO")),
        "{denied}"
    );
    assert_eq!(common::snapshot_count(&machine), before);
}

#[test]
fn cursor_malformed_input_denies_with_json() {
    let machine = common::machine();
    let malformed = common::hook_with_stdin(&machine, "cursor", "{\"command\":");
    assert_eq!(malformed.status.code(), Some(0));
    let denied: Value = serde_json::from_slice(&malformed.stdout).expect("cursor deny JSON");
    assert_eq!(denied["permission"], "deny");
    assert!(
        denied["agent_message"]
            .as_str()
            .is_some_and(|m| m.contains("invalid hook JSON")),
        "{denied}"
    );
}

#[test]
fn cursor_doctor_reports_missing_and_not_fail_closed() {
    let temp = tempfile::tempdir().expect("temp dir");
    let home = temp.path();
    fs::create_dir_all(home.join(".cursor")).expect("cursor dir");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("Cursor"), "{problems:?}");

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

    let path = home.join(".cursor/hooks.json");
    let mut hooks: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("hooks")).expect("json");
    for entry in hooks["hooks"]["beforeShellExecution"]
        .as_array_mut()
        .expect("array")
    {
        if entry["command"]
            .as_str()
            .is_some_and(|c| c.contains("hook --agent cursor"))
        {
            entry["failClosed"] = Value::Bool(false);
        }
    }
    fs::write(&path, hooks.to_string()).expect("write hooks");
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert!(
        problems.iter().any(|p| p.contains("fail-closed")),
        "{problems:?}"
    );
}

fn cursor_tool(cwd: &Path, tool: &str, input: Value) -> String {
    json!({
        "hook_event_name": "preToolUse",
        "tool_name": tool,
        "tool_input": input,
        "workspace_roots": [cwd]
    })
    .to_string()
}

#[test]
fn cursor_file_tools_checkpoint_before_they_run() {
    let file = |machine: &common::Machine| machine.workspace.join("notes.txt");
    type Shape = fn(&Path) -> (&'static str, Value);
    let shapes: [Shape; 5] = [
        |f| ("Write", json!({ "file_path": f, "content": "x" })),
        |f| {
            (
                "StrReplace",
                json!({ "path": f, "old_string": "a", "new_string": "b" }),
            )
        },
        |f| ("Delete", json!({ "file_path": f })),
        // The input as a JSON string.
        |f| ("Write", Value::from(json!({ "path": f }).to_string())),
        // No file named: the open folder is saved.
        |_| ("Write", json!({ "file_path": "" })),
    ];
    for shape in shapes {
        let machine = common::machine();
        fs::write(file(&machine), "keep me").expect("write");
        let before = common::snapshot_count(&machine);
        let (tool, input) = shape(&file(&machine));
        let payload = cursor_tool(&machine.workspace, tool, input);
        let output = common::hook_with_stdin(&machine, "cursor", &payload);
        common::assert_success(&output);
        let allowed: Value = serde_json::from_slice(&output.stdout).expect("allow JSON");
        assert_eq!(allowed["permission"], "allow", "{payload}");
        assert_eq!(common::snapshot_count(&machine), before + 1, "{payload}");
    }
}

#[test]
fn cursor_reads_save_nothing() {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    let read = cursor_tool(&machine.workspace, "Read", json!({ "file_path": "a" }));
    let output = common::hook_with_stdin(&machine, "cursor", &read);
    common::assert_success(&output);
    assert_eq!(common::snapshot_count(&machine), before);
}

#[test]
fn an_older_cursor_install_is_reported_as_stale() {
    let temp = tempfile::tempdir().expect("temp dir");
    let home = temp.path();
    fs::create_dir_all(home.join(".cursor")).expect("cursor dir");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    let old = json!({ "version": 1, "hooks": { "beforeShellExecution": [{
        "command": format!("{} hook --agent cursor", exe.display()),
        "timeout": 600,
        "failClosed": true
    }]}});
    fs::write(home.join(".cursor/hooks.json"), old.to_string()).expect("write");
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert_eq!(problems.len(), 1, "{problems:?}");
}

/// The hook as Cursor runs a user-level one: from `~/.cursor`.
fn hook_from_cursor_dir(machine: &common::Machine, payload: &Value) -> Value {
    let dir = machine.temp.path().join(".cursor");
    fs::create_dir_all(&dir).expect("cursor dir");
    let mut child = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(dir)
        .env_clear()
        .env("HOME", machine.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_TRUST_DIR", &machine.home)
        .args(["hook", "--agent", "cursor"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn hook");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(payload.to_string().as_bytes())
        .expect("write payload");
    let output = child.wait_with_output().expect("wait");
    serde_json::from_slice(&output.stdout).expect("cursor JSON")
}

#[test]
fn a_cursor_payload_without_a_cwd_uses_the_workspace_roots() {
    let machine = common::machine();
    let other = machine.temp.path().join("not-a-project");
    fs::create_dir_all(&other).expect("other root");
    let payloads = [
        // A shell line.
        json!({ "command": "rm tracked.txt", "cwd": "",
                "workspace_roots": [&machine.workspace] }),
        // An edit naming no file, with the project as the second open folder.
        json!({ "hook_event_name": "preToolUse", "tool_name": "Write", "tool_input": {},
                "workspace_roots": [&other, &machine.workspace] }),
        // A file named relative to the root.
        json!({ "hook_event_name": "preToolUse", "tool_name": "StrReplace",
                "tool_input": { "path": "tracked.txt" },
                "workspace_roots": [&machine.workspace] }),
    ];
    for payload in payloads {
        fs::write(machine.workspace.join("tracked.txt"), payload.to_string()).expect("change");
        let before = common::snapshot_count(&machine);
        let answer = hook_from_cursor_dir(&machine, &payload);
        assert_eq!(answer["permission"], "allow", "{payload}");
        assert_eq!(common::snapshot_count(&machine), before + 1, "{payload}");
    }
}

#[test]
fn a_cursor_tool_may_not_delete_or_empty_the_hooks_file() {
    let machine = common::machine();
    let hooks = machine.temp.path().join(".cursor/hooks.json");
    fs::create_dir_all(hooks.parent().expect("parent")).expect("cursor dir");
    let installed = json!({ "version": 1, "hooks": { "preToolUse": [
        { "command": "flash hook --agent cursor" }
    ]}});
    fs::write(&hooks, installed.to_string()).expect("write hooks");
    for (tool, input) in [
        ("Delete", json!({ "file_path": &hooks })),
        ("Write", json!({ "file_path": &hooks, "content": "{}" })),
        (
            "StrReplace",
            json!({ "path": &hooks, "old_string": "preToolUse", "new_string": "off" }),
        ),
    ] {
        let payload = json!({ "hook_event_name": "preToolUse", "tool_name": tool,
            "tool_input": input, "workspace_roots": [&machine.workspace] });
        let answer = hook_from_cursor_dir(&machine, &payload);
        assert_eq!(answer["permission"], "deny", "{payload}");
    }
}
