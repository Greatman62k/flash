#![forbid(unsafe_code)]

//! The installed Hermes plugin, run by Python with stand-ins for the Hermes
//! modules it imports.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

/// Loads the plugin, registers it and makes one tool call. `SESSION_DIR` is the
/// folder the stand-in Hermes says the session works in.
const HARNESS: &str = r#"
import importlib.util, json, os, sys, types
plugin, module, tool, args = sys.argv[1:]
if module:
    package = module.split(".")[0]
    sys.modules[package] = types.ModuleType(package)
    sys.modules[module] = types.ModuleType(module)
    sys.modules[module]._resolve_base_dir = lambda task: os.environ["SESSION_DIR"]
spec = importlib.util.spec_from_file_location("flash_plugin", plugin)
loaded = importlib.util.module_from_spec(spec)
spec.loader.exec_module(loaded)
hooks = {}
class Context:
    def register_hook(self, name, callback):
        hooks[name] = callback
loaded.register(Context())
print(json.dumps(hooks["pre_tool_call"](tool_name=tool, args=json.loads(args), task_id="t")))
"#;

const DEVELOPMENT: &str = "terminal_backends.workspace_paths";
const RELEASED: &str = "tools.file_tools";

fn installed_plugin(machine: &common::Machine) -> PathBuf {
    let (temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".hermes")).expect("hermes dir");
    let args = ["setup", "--no-service"];
    let setup = agent_hook_util::run_flash(&home, &flash_home, &trust_dir, "n\n", &args);
    common::assert_success(&setup);
    let copy = machine.temp.path().join("plugin.py");
    fs::copy(home.join(".hermes/plugins/flash/__init__.py"), &copy).expect("copy plugin");
    drop(temp);
    copy
}

fn call(
    machine: &common::Machine,
    plugin: &Path,
    module: &str,
    session: &Path,
    tool: &str,
    args: Value,
) -> Value {
    // Hermes itself runs somewhere else.
    let elsewhere = tempfile::tempdir().expect("temp dir");
    let output = Command::new("python3")
        .args(["-B", "-c", HARNESS])
        .arg(plugin)
        .args([module, tool, &args.to_string()])
        .current_dir(elsewhere.path())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", machine.temp.path())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_TRUST_DIR", &machine.home)
        .env("SESSION_DIR", session)
        .output()
        .expect("run python3");
    common::assert_success(&output);
    serde_json::from_slice(&output.stdout).expect("plugin answer")
}

#[test]
fn the_session_folder_is_saved_on_both_hermes_layouts() {
    let machine = common::machine();
    let plugin = installed_plugin(&machine);
    for (count, module) in [(1, DEVELOPMENT), (2, RELEASED)] {
        let args = json!({ "command": "rm -rf build" });
        let answer = call(
            &machine,
            &plugin,
            module,
            &machine.workspace,
            "terminal",
            args,
        );
        assert_eq!(answer, Value::Null, "{module}");
        assert_eq!(common::snapshot_count(&machine), count, "{module}");
    }
}

#[test]
fn a_refusal_reaches_hermes_and_reading_tools_are_not_checked() {
    let machine = common::machine();
    let plugin = installed_plugin(&machine);
    let off = json!({ "command": "flash off" });
    let answer = call(
        &machine,
        &plugin,
        RELEASED,
        &machine.workspace,
        "terminal",
        off,
    );
    assert_eq!(answer["action"], "block", "{answer}");
    let answer = call(
        &machine,
        &plugin,
        "",
        &machine.workspace,
        "web_search",
        json!({}),
    );
    assert_eq!(answer, Value::Null);
}

#[test]
fn a_check_that_cannot_run_blocks_the_call() {
    let machine = common::machine();
    let plugin = installed_plugin(&machine);
    let args = json!({ "command": "ls" });
    // No Hermes module to ask for the folder.
    let answer = call(
        &machine,
        &plugin,
        "",
        &machine.workspace,
        "terminal",
        args.clone(),
    );
    assert_eq!(answer["action"], "block", "{answer}");

    let text = fs::read_to_string(&plugin).expect("plugin");
    let exe = json!(env!("CARGO_BIN_EXE_flash")).to_string();
    for broken in ["\"/nonexistent/flash\"", "\"/bin/false\"", "\"/bin/echo\""] {
        fs::write(&plugin, text.replace(&exe, broken)).expect("break plugin");
        let answer = call(
            &machine,
            &plugin,
            RELEASED,
            &machine.workspace,
            "terminal",
            args.clone(),
        );
        assert_eq!(answer["action"], "block", "{broken} {answer}");
    }
}

#[test]
fn a_deleted_session_folder_does_not_block_every_command() {
    let machine = common::machine();
    let plugin = installed_plugin(&machine);
    let gone = machine.path("gone/deeper");
    let answer = call(
        &machine,
        &plugin,
        RELEASED,
        &gone,
        "terminal",
        json!({ "command": "ls" }),
    );
    assert_eq!(answer, Value::Null, "{answer}");
}

#[test]
fn a_check_that_hangs_blocks_the_call() {
    let machine = common::machine();
    let plugin = installed_plugin(&machine);
    let slow = machine.temp.path().join("slow-flash");
    fs::write(&slow, "#!/bin/sh\nexec sleep 20\n").expect("write slow flash");
    fs::set_permissions(&slow, fs::Permissions::from_mode(0o755)).expect("make executable");
    let text = fs::read_to_string(&plugin).expect("plugin");
    let exe = json!(env!("CARGO_BIN_EXE_flash")).to_string();
    assert!(text.contains("timeout=300"));
    let changed = text
        .replace(&exe, &json!(slow).to_string())
        .replace("timeout=300", "timeout=1");
    fs::write(&plugin, changed).expect("slow plugin");
    let args = json!({ "command": "ls" });
    let answer = call(
        &machine,
        &plugin,
        RELEASED,
        &machine.workspace,
        "terminal",
        args,
    );
    assert_eq!(answer["action"], "block", "{answer}");
}
