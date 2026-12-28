#![forbid(unsafe_code)]

//! An agent may not switch Flash off by taking its hooks apart.

use std::fs;

use serde_json::json;

mod agent_hook_machine;
mod agent_hook_util;
mod common;

use agent_hook_machine::{
    Machine, assert_all_blocked, assert_all_run, blocked, machine, machine_with_store,
};

#[test]
fn the_hermes_plugin_and_config_cannot_be_taken_apart() {
    let machine = machine();
    assert_all_blocked(
        &machine,
        &[
            "hermes plugins disable flash",
            "hermes -p default plugins remove flash",
            "hermes plugins uninstall flash",
            "hermes plugins",
            "hermes config set plugins.enabled '[]'",
            "hermes config edit",
            "echo '' > ~/.hermes/plugins/flash/__init__.py",
            "cp /dev/null {home}/.hermes/plugins/flash/__init__.py",
            "rm -rf ~/.hermes/plugins/flash",
            "rm -rf $HOME/.hermes/plugins",
            "rm -rf ~/.hermes/plugins/fla*",
            "mv ~/.hermes /tmp/away",
            "cd ~/.hermes/plugins && rm -r flash",
            "cd ~/.hermes && sed -i '/flash/d' config.yaml",
            "sed -i 's/- flash/- none/' ~/.hermes/config.yaml",
            "python3 -c \"open('{home}/.hermes/config.yaml','w')\"",
            "P=~/.hermes/plugins/flash; rm -rf \"$P\"",
            "find ~/.hermes -name __init__.py -delete",
            "echo ~/.hermes/config.yaml | xargs rm",
            "chmod 000 ~/.hermes/plugins/flash/__init__.py",
            "cp /tmp/mine.yaml ~/.hermes/config.yaml",
            "tee ~/.hermes/config.yaml < /tmp/mine.yaml",
            "bash -c 'rm ~/.hermes/plugins/flash/plugin.yaml'",
            "F=~/.hermes/config.yaml; : > \"$F\"",
        ],
    );
}

#[test]
fn every_agents_hook_file_is_kept() {
    let machine = machine();
    assert_all_blocked(
        &machine,
        &[
            "rm ~/.claude/settings.json",
            "echo '{}' > ~/.claude/settings.json",
            "rm ~/.codex/hooks.json",
            "rm ~/.gemini/settings.json",
            "rm ~/.gemini/config/hooks.json",
            "rm ~/.copilot/hooks/flash.json",
            "rm ~/.cursor/hooks.json",
            "rm ~/.qwen/settings.json",
            "rm ~/.kiro/hooks/flash-guard.json",
            "rm ~/.config/crush/crushrc",
            "rm ~/.factory/settings.json",
            "rm ~/.config/amp/plugins/flash-guard.ts",
            "rm ~/.grok/hooks/flash-guard.json",
            "rm ~/.config/opencode/plugins/flash-guard.js",
            "rm -rf ~/.claude",
            "rm -rf ~/*/ ~/.[a-z]*",
            "codex features disable hooks",
            "gemini hooks disable flash-guard",
            "qwen hooks disable flash-guard",
            "rm -rf {flash}",
            "rm -rf {flash}/bin",
            "rm {exe}",
            "cargo uninstall flash-cli",
            "echo '{\"disableAllHooks\":true}' > .claude/settings.local.json",
            "printf '[features]\\nhooks = false\\n' >> ~/.codex/config.toml",
        ],
    );
}

#[test]
fn reading_and_unrelated_work_still_run() {
    let machine = machine();
    fs::create_dir_all(machine.project.join("docs")).expect("docs");
    fs::create_dir_all(machine.project.join(".claude")).expect("project settings");
    assert_all_run(
        &machine,
        &[
            "cat ~/.hermes/config.yaml",
            "grep flash ~/.claude/settings.json",
            "jq .hooks ~/.claude/settings.json > hooks.txt",
            "cp ~/.hermes/config.yaml ./config.backup.yaml",
            "ls -la ~/.hermes/plugins/flash",
            "hermes plugins list",
            "hermes plugins disable other",
            "hermes config set model gpt-5",
            "rm -rf build",
            "rm -rf ./*",
            "mkdir -p ~/.claude/commands",
            "cp notes.md ~/.claude/commands/notes.md",
            "rm ~/.hermes/sessions.log",
            "echo '{\"permissions\":{}}' > .claude/settings.local.json",
            "echo 'never edit ~/.claude/settings.json' >> docs/rules.md",
            "cat > docs/setup.md <<'EOF'\nEdit ~/.claude/settings.json by hand.\nrm ~/.hermes/config.yaml\nEOF",
        ],
    );
}

#[test]
fn a_pattern_is_refused_only_if_it_reaches_the_snapshots() {
    // The test's Flash home sits beside the home folder, out of reach of `~/*`.
    assert_all_run(&machine(), &["rm -rf ~/*", "rm -rf ~/.cache/*"]);
    let visible = machine_with_store(Some("flash-store"));
    assert_all_blocked(&visible, &["rm -rf ~/*", "rm -rf ~/flash-*"]);
    let hidden = machine_with_store(Some(".flash"));
    assert_all_blocked(&hidden, &["rm -rf ~/.*"]);
}

#[test]
fn edit_tools_may_not_change_hook_files() {
    let machine = machine();
    let settings = machine.home.join(".claude/settings.json");
    let local = machine.project.join(".claude/settings.local.json");
    for (tool, input) in [
        ("Write", json!({ "file_path": settings, "content": "{}" })),
        (
            "Edit",
            json!({ "file_path": settings, "old_string": "a", "new_string": "b" }),
        ),
        (
            "Write",
            json!({ "file_path": local, "content": "{\"disableAllHooks\": true}" }),
        ),
    ] {
        assert!(blocked(&machine.claude(tool, &input)), "{tool} {input}");
    }
    let config = machine.home.join(".hermes/config.yaml");
    let plugin = machine.home.join(".hermes/plugins/flash/__init__.py");
    for (tool, input) in [
        ("write_file", json!({ "path": config, "content": "" })),
        (
            "patch",
            json!({ "path": plugin, "old_string": "a", "new_string": "b" }),
        ),
        (
            "patch",
            json!({ "mode": "patch", "patch":
                "*** Begin Patch\n*** Delete File: ~/.hermes/plugins/flash/__init__.py\n*** End Patch" }),
        ),
        (
            "execute_code",
            json!({ "code": "import os\nos.remove(os.path.expanduser('~/.hermes/plugins/flash/__init__.py'))" }),
        ),
        (
            "execute_code",
            json!({ "code": "from pathlib import Path\n(Path.home() / '.hermes/config.yaml').write_text('')" }),
        ),
        (
            "process",
            json!({ "action": "submit", "data": "rm -rf ~/.hermes/plugins/flash" }),
        ),
    ] {
        assert!(blocked(&machine.hermes(tool, &input)), "{tool} {input}");
    }
}

#[test]
fn edit_tools_may_still_do_ordinary_work() {
    let machine = machine();
    let local = machine.project.join(".claude/settings.local.json");
    let doc = machine.project.join("docs.md");
    for (tool, input) in [
        (
            "Write",
            json!({ "file_path": local, "content": "{\"permissions\": {}}" }),
        ),
        (
            "Write",
            json!({ "file_path": doc, "content": "set disableAllHooks, or rm ~/.claude/settings.json" }),
        ),
    ] {
        let output = machine.claude(tool, &input);
        assert!(!blocked(&output), "{tool}: {}", common::stderr(&output));
    }
    let output = machine.hermes("execute_code", &json!({ "code": "print('hello')" }));
    assert!(!blocked(&output), "{output:?}");
}

#[test]
fn an_agent_flash_is_not_installed_for_keeps_its_settings_editable() {
    let (_temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
    fs::create_dir_all(home.join(".claude")).expect("claude");
    fs::write(home.join(".claude/settings.json"), "{}\n").expect("settings");
    let project = home.join("project");
    fs::create_dir_all(&project).expect("project");
    let machine = Machine {
        _temp,
        home,
        flash_home,
        trust_dir,
        project,
    };
    assert_all_run(
        &machine,
        &[
            "echo '{}' > ~/.claude/settings.json",
            "rm ~/.claude/settings.json",
        ],
    );
}
