#![forbid(unsafe_code)]

//! Kiro CLI 2.x reads hooks from the agent's own file.

use std::fs;

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

use agent_hook_util::*;

fn read(path: &std::path::Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn setup_hooks_each_kiro_agent_and_uninstall_takes_only_ours() {
    let (_temp, home, flash_home, trust_dir) = temp_setup();
    let agents = home.join(".kiro/agents");
    fs::create_dir_all(&agents).unwrap();
    let own = json!({"name": "own", "tools": ["*"],
        "hooks": {"preToolUse": [{"command": "echo mine", "matcher": "fs_write"}]}});
    let plain = json!({"name": "plain", "tools": ["*"]});
    let v3 = json!({"name": "v3", "hooks": [{"trigger": "PreToolUse"}]});
    for (name, value) in [("own", &own), ("plain", &plain), ("v3", &v3)] {
        fs::write(agents.join(format!("{name}.json")), value.to_string()).unwrap();
    }
    fs::write(agents.join("broken.json"), "{ nope").unwrap();

    let flash = |args: &[&str]| run_flash(&home, &flash_home, &trust_dir, "y\n", args);
    for _ in 0..2 {
        common::assert_success(&flash(&["setup", "--no-service"]));
    }

    let hooks = read(&agents.join("own.json"))["hooks"]["preToolUse"].clone();
    assert_eq!(hooks.as_array().unwrap().len(), 2, "{hooks}");
    assert_eq!(hooks[0]["command"], "echo mine");
    let ours = &read(&agents.join("plain.json"))["hooks"]["preToolUse"][0];
    assert_eq!(ours["matcher"], "*");
    assert_eq!(ours["timeout_ms"], 600_000);
    assert!(
        ours["command"]
            .as_str()
            .unwrap()
            .contains("hook --agent kiro")
    );
    assert_eq!(read(&agents.join("v3.json")), v3);
    assert_eq!(
        fs::read_to_string(agents.join("broken.json")).unwrap(),
        "{ nope"
    );

    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_flash"));
    let problems = flash_cli::agent_hooks::doctor_problems(&home, exe);
    assert!(
        problems.iter().any(|p| p.contains("broken.json")),
        "{problems:?}"
    );

    common::assert_success(&flash(&["uninstall"]));
    assert_eq!(read(&agents.join("own.json")), own);
    assert_eq!(read(&agents.join("plain.json")), plain);
}

#[test]
fn a_kiro_2x_payload_is_saved_first() {
    for (tool, input) in [
        ("execute_bash", json!({"command": "rm tracked.txt"})),
        (
            "fs_write",
            json!({"command": "create", "path": "tracked.txt", "file_text": "x"}),
        ),
    ] {
        let machine = common::machine();
        let before = common::snapshot_count(&machine);
        let payload = json!({"hook_event_name": "preToolUse", "cwd": machine.workspace,
            "tool_name": tool, "tool_input": input});
        let output = common::hook_with_stdin(&machine, "kiro", &payload.to_string());
        common::assert_success(&output);
        assert!(common::snapshot_count(&machine) > before, "{tool}: no save");
    }
}

/// `agents/name.json` as `kiro-cli agent upgrade` leaves it: `hooks` becomes a
/// list, `timeout_ms` becomes seconds, and two blocks are added.
fn upgraded(commands: &[&str]) -> Value {
    let hooks: Vec<Value> = commands
        .iter()
        .enumerate()
        .map(|(n, command)| {
            json!({"name": format!("preToolUse-{n}"), "trigger": "preToolUse", "matcher": "*",
                "action": {"type": "command", "command": command}, "timeout": 600})
        })
        .collect();
    json!({"name": "a", "tools": ["*"], "hooks": hooks,
        "permissions": {"rules": [{"capability": "fs_read", "effect": "allow"}]},
        "kiroUpgrade": {"revision": 3}})
}

#[test]
fn uninstall_takes_flashs_hook_out_of_an_agent_kiro_has_rewritten() {
    let (_temp, home, flash_home, trust_dir) = temp_setup();
    let agents = home.join(".kiro/agents");
    fs::create_dir_all(&agents).unwrap();
    for name in ["shared", "only", "theirs"] {
        fs::write(agents.join(format!("{name}.json")), r#"{"name":"a"}"#).unwrap();
    }
    let flash = |args: &[&str]| run_flash(&home, &flash_home, &trust_dir, "y\n", args);
    common::assert_success(&flash(&["setup", "--no-service"]));
    let installed = read(&agents.join("shared.json"));
    let ours = installed["hooks"]["preToolUse"][0]["command"]
        .as_str()
        .unwrap();
    // A second Flash entry, left by a binary that has since moved.
    let moved = "/gone/flash hook --agent kiro";
    let write = |name: &str, value: &Value| {
        fs::write(agents.join(format!("{name}.json")), value.to_string()).unwrap();
    };
    write("shared", &upgraded(&["./guard.sh", ours, moved]));
    write("only", &upgraded(&[ours]));
    let theirs = upgraded(&["./guard.sh"]).to_string();
    fs::write(agents.join("theirs.json"), &theirs).unwrap();

    common::assert_success(&flash(&["uninstall"]));

    let mut kept = upgraded(&["./guard.sh"]);
    assert_eq!(read(&agents.join("shared.json")), kept);
    kept.as_object_mut().unwrap().remove("hooks");
    assert_eq!(read(&agents.join("only.json")), kept);
    assert_eq!(
        fs::read_to_string(agents.join("theirs.json")).unwrap(),
        theirs
    );
}

#[test]
fn setup_repoints_flashs_hook_in_an_agent_kiro_has_rewritten() {
    let (_temp, home, flash_home, trust_dir) = temp_setup();
    let agents = home.join(".kiro/agents");
    fs::create_dir_all(&agents).unwrap();
    fs::create_dir_all(home.join(".kiro/settings")).unwrap();
    let flash = |args: &[&str]| run_flash(&home, &flash_home, &trust_dir, "y\n", args);
    common::assert_success(&flash(&["setup", "--no-service"]));
    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_flash"));
    let current = format!("'{}' hook --agent kiro", exe.display());
    let moved = "/gone/flash hook --agent kiro";

    // Left by an earlier location, twice, and switched off.
    let mut old = upgraded(&["./guard.sh", moved, "/older/flash hook --agent kiro"]);
    old["hooks"][1]["enabled"] = json!(false);
    fs::write(agents.join("moved.json"), old.to_string()).unwrap();
    let theirs = upgraded(&["./guard.sh"]).to_string();
    fs::write(agents.join("theirs.json"), &theirs).unwrap();

    // With V3 saved too: V3 also runs the hooks in the agent in use.
    for settings in [r#"{"chat.agentEngine":"v3"}"#, "{}"] {
        fs::write(home.join(".kiro/settings/cli.json"), settings).unwrap();
        let problems = flash_cli::agent_hooks::doctor_problems(&home, exe);
        assert!(
            problems.iter().any(|p| p.contains("another Flash binary")),
            "{settings}: {problems:?}"
        );
    }

    common::assert_success(&flash(&["setup", "--no-service"]));

    assert_eq!(
        read(&agents.join("moved.json")),
        upgraded(&["./guard.sh", &current])
    );
    assert_eq!(
        fs::read_to_string(agents.join("theirs.json")).unwrap(),
        theirs
    );
    fs::write(
        home.join(".kiro/settings/cli.json"),
        r#"{"chat.agentEngine":"v3"}"#,
    )
    .unwrap();
    let problems = flash_cli::agent_hooks::doctor_problems(&home, exe);
    assert!(problems.is_empty(), "{problems:?}");
}
