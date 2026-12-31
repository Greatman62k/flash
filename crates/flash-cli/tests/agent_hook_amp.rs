#![forbid(unsafe_code)]

//! Amp plugin hook.

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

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

/// Run the installed plugin under Node with stand-ins for Amp's helpers, as
/// documented, for each tool call. `None` when Node is not installed.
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
    fs::create_dir_all(user.join(".config/amp")).expect("amp dir");
    flash_cli::agent_hooks::install(
        &user,
        Path::new(env!("CARGO_BIN_EXE_flash")),
        flash_cli::agent_hooks::Agent::Amp,
    )
    .expect("install plugin");
    let plugin = base.join("plugin.mjs");
    fs::copy(user.join(".config/amp/plugins/flash-guard.ts"), &plugin).expect("copy plugin");
    let driver = base.join("driver.mjs");
    let script = r#"
import install from "./plugin.mjs"
import { fileURLToPath, pathToFileURL } from "node:url"
import { resolve } from "node:path"
const [root, calls] = process.argv.slice(2)
let handler
install({
  system: { workspaceRoot: pathToFileURL(root) },
  helpers: {
    filePathFromURI: (uri) => fileURLToPath(uri),
    // As Amp's: two tool names, and nothing when there is no command.
    shellCommandFromToolCall: ({ tool, input }) => {
      if (tool === "Bash" && input.cmd) return { command: input.cmd, dir: input.cwd }
      if (tool === "shell_command" && input.command)
        return { command: input.command, dir: input.workdir }
      return null
    },
    filesModifiedByToolCall: ({ input }) =>
      input.changes?.map((file) => pathToFileURL(resolve(root, file))) ?? null,
  },
  on: (_name, run) => { handler = run },
})
const results = []
for (const [tool, input] of JSON.parse(calls)) {
  const answer = await handler({ tool, input })
  results.push(answer.action === "allow" ? "allow" : answer.message)
}
console.log(JSON.stringify(results))
"#;
    fs::write(&driver, script).expect("write driver");
    let node_dir = node.parent().expect("node has a parent directory");
    let path = agent_hook_util::test_path_with(&[node_dir]);
    let output = Command::new(node)
        .current_dir(base)
        .arg(&driver)
        .arg(&machine.workspace)
        .arg(calls.to_string())
        .env_clear()
        .env("HOME", &user)
        .env("PATH", path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_TRUST_DIR", &machine.home)
        .output()
        .expect("run node");
    common::assert_success(&output);
    Some(serde_json::from_slice(&output.stdout).expect("results"))
}

fn newest_label(machine: &common::Machine) -> String {
    let newest = machine.snapshots().into_iter().next();
    newest
        .and_then(|entry| entry.snapshot.label)
        .unwrap_or_default()
}

#[test]
fn each_amp_edit_tool_is_saved_first() {
    for (tool, input, label) in [
        // Files as Amp's helper reports them.
        (
            "edit_file",
            json!({ "changes": ["notes.txt"] }),
            "agent: edit notes.txt",
        ),
        (
            "create_file",
            json!({ "changes": ["notes.txt"] }),
            "agent: edit notes.txt",
        ),
        (
            "apply_patch",
            json!({ "changes": ["notes.txt", "more.txt"] }),
            "agent: edit notes.txt and 1 more",
        ),
        // The helper says nothing: the named path, then the whole project.
        (
            "delete_file",
            json!({ "path": "notes.txt" }),
            "agent: edit notes.txt",
        ),
        ("apply_patch", json!({}), "agent: edit"),
    ] {
        let machine = common::machine();
        machine.write("notes.txt", "before");
        let before = common::snapshot_count(&machine);
        let Some(results) = run_plugin(&machine, json!([[tool, input]])) else {
            return;
        };
        assert_eq!(results, ["allow"], "{tool} {input}");
        assert_eq!(
            common::snapshot_count(&machine),
            before + 1,
            "{tool} {input}"
        );
        assert_eq!(newest_label(&machine), label, "{tool} {input}");
    }
}

#[test]
fn an_amp_read_saves_nothing_and_flash_state_is_refused() {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    let state = machine.home.join("enrolled/x");
    let calls = json!([
        ["Read", { "path": "tracked.txt" }],
        ["Grep", { "pattern": "x" }],
        ["glob", { "filePattern": "*" }],
        ["shell_command_status", { "pid": 1 }],
        ["create_file", { "path": state }],
    ]);
    let Some(results) = run_plugin(&machine, calls) else {
        return;
    };
    assert_eq!(results[..4], ["allow", "allow", "allow", "allow"]);
    assert!(results[4].contains("BLOCKED"), "{results:?}");
    assert_eq!(common::snapshot_count(&machine), before);
}

#[test]
fn an_amp_mcp_plugin_or_unknown_tool_is_saved_first() {
    for tool in [
        "mcp__filesystem__write_file",
        // Plugin tools are called by their bare names.
        "deploy_site",
        "download_thread_file",
    ] {
        let machine = common::machine();
        let before = common::snapshot_count(&machine);
        let Some(results) = run_plugin(&machine, json!([[tool, { "path": "notes.txt" }]])) else {
            return;
        };
        assert_eq!(results, ["allow"], "{tool}");
        assert_eq!(common::snapshot_count(&machine), before + 1, "{tool}");
        assert_eq!(newest_label(&machine), format!("agent: {tool}"));
    }
}

#[test]
fn every_amp_shell_tool_is_checked() {
    let machine = common::machine();
    let before = common::snapshot_count(&machine);
    let calls = json!([
        // Amp's shell helper does not know this tool.
        ["async_shell_command", { "command": "flash off" }],
        ["shell_command", {}],
        ["Bash", {}],
        ["async_shell_command", { "command": "rm tracked.txt" }],
    ]);
    let Some(results) = run_plugin(&machine, calls) else {
        return;
    };
    assert!(results[0].contains("BLOCKED"), "{results:?}");
    assert!(results[1].contains("BLOCKED"), "{results:?}");
    assert!(results[2].contains("BLOCKED"), "{results:?}");
    assert_eq!(results[3], "allow");
    assert_eq!(common::snapshot_count(&machine), before + 1);
}

#[test]
fn an_amp_command_in_another_project_saves_that_project() {
    let machine = common::machine();
    let elsewhere = machine.temp.path().join("elsewhere");
    fs::create_dir_all(&elsewhere).expect("elsewhere");
    // Opened on a folder with no project, running a command in one that has.
    let opened = common::Machine {
        temp: tempfile::tempdir().expect("temp"),
        home: machine.home.clone(),
        workspace: elsewhere,
    };
    let before = common::snapshot_count(&machine);
    let calls =
        json!([["shell_command", { "command": "rm tracked.txt", "workdir": machine.workspace }]]);
    let Some(results) = run_plugin(&opened, calls) else {
        return;
    };
    assert_eq!(results, ["allow"]);
    assert_eq!(common::snapshot_count(&machine), before + 1);
}

#[test]
fn an_older_amp_plugin_is_reported_as_outdated() {
    let temp = tempfile::tempdir().expect("temp dir");
    let home = temp.path();
    fs::create_dir_all(home.join(".config/amp/plugins")).expect("amp dir");
    let exe = Path::new(env!("CARGO_BIN_EXE_flash"));
    fs::write(
        home.join(".config/amp/plugins/flash-guard.ts"),
        format!(
            "// flash-agent-hook amp\nconst FLASH = {:?}\n",
            exe.display().to_string()
        ),
    )
    .expect("write old plugin");
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert!(
        problems
            .iter()
            .any(|p| p.contains("file edits are not saved first")),
        "{problems:?}"
    );

    // The plugin from before MCP and plugin tools were saved.
    fs::write(
        home.join(".config/amp/plugins/flash-guard.ts"),
        format!(
            "// flash-agent-hook amp\nconst FLASH = {:?}\nfilesModifiedByToolCall\n",
            exe.display().to_string()
        ),
    )
    .expect("write old plugin");
    let problems = flash_cli::agent_hooks::doctor_problems(home, exe);
    assert!(
        problems
            .iter()
            .any(|p| p.contains("MCP and plugin tools are not saved first")),
        "{problems:?}"
    );
}
