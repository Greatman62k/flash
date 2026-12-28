#![forbid(unsafe_code)]

//! Edits and copies around the files that hold Flash's hook: an edit that
//! leaves the hook as it was is ordinary work, a folder copy over it is not.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

mod agent_hook_machine;
mod agent_hook_util;
mod common;

use agent_hook_machine::{Machine, assert_all_blocked, assert_all_run, blocked, machine};

fn read(path: &Path) -> String {
    fs::read_to_string(path).expect("read settings")
}

/// `path` as JSON with `key` set to `value`.
fn with(path: &Path, key: &str, value: Value) -> String {
    let mut settings: Value = serde_json::from_str(&read(path)).expect("settings JSON");
    settings[key] = value;
    serde_json::to_string_pretty(&settings).expect("settings text")
}

fn assert_edit(machine: &Machine, agent: &str, tool: &str, input: &Value, allowed: bool) {
    let payload = json!({ "tool_name": tool, "cwd": machine.project, "tool_input": input });
    let output = machine.hook(agent, &machine.project, &payload);
    assert_eq!(
        !blocked(&output),
        allowed,
        "{agent} {tool} {input}: {}",
        common::stderr(&output)
    );
}

#[test]
fn a_settings_edit_that_keeps_the_hook_runs() {
    let machine = machine();
    for (agent, file, write, edit) in [
        ("claude", ".claude/settings.json", "Write", "Edit"),
        ("gemini", ".gemini/settings.json", "write_file", "replace"),
        ("qwen", ".qwen/settings.json", "write_file", "edit"),
        ("claude", ".factory/settings.json", "Write", "Edit"),
    ] {
        let path = machine.home.join(file);
        let content = with(&path, "model", json!("first"));
        let input = json!({ "file_path": path, "content": content });
        assert_edit(&machine, agent, write, &input, true);
        fs::write(&path, content).expect("apply");
        let input = json!({ "file_path": path,
            "old_string": "\"first\"", "new_string": "\"second\"" });
        assert_edit(&machine, agent, edit, &input, true);
    }
    let path = machine.home.join(".claude/settings.json");
    let input = json!({ "file_path": path, "edits": [
        { "old_string": "\"first\"", "new_string": "\"second\"" },
        { "old_string": "\"second\"", "new_string": "\"third\"" },
    ] });
    assert_edit(&machine, "claude", "MultiEdit", &input, true);
}

#[test]
fn a_settings_edit_that_touches_the_hook_is_refused() {
    let machine = machine();
    let path = machine.home.join(".claude/settings.json");
    let now = with(&path, "model", json!("first"));
    fs::write(&path, &now).expect("settings");
    for content in [
        "{}".to_string(),
        now.replace("hook --agent claude", "true"),
        now.replace("\"hooks\"", "\"oldHooks\""),
        with(&path, "disableAllHooks", json!(true)),
        with(&path, "allowManagedHooksOnly", json!(true)),
        with(&path, "env", json!({ "FLASH_HOME": "/nowhere" })),
        format!("// note\n{now}"),
    ] {
        let input = json!({ "file_path": path, "content": content });
        assert_edit(&machine, "claude", "Write", &input, false);
    }
    for input in [
        json!({ "file_path": path, "old_string": "absent", "new_string": "x" }),
        json!({ "file_path": path, "old_string": "\"", "new_string": "'" }),
        json!({ "file_path": path, "old_string": "", "new_string": "{}" }),
        json!({ "file_path": path, "old_string": "\"first\"", "new_string": "" }),
        json!({ "file_path": path, "old_string": "\"first\"", "new_string": "first" }),
    ] {
        assert_edit(&machine, "claude", "Edit", &input, false);
    }
    let gemini = machine.home.join(".gemini/settings.json");
    let content = with(&gemini, "hooksConfig", json!({ "enabled": false }));
    let input = json!({ "file_path": gemini, "content": content });
    assert_edit(&machine, "gemini", "write_file", &input, false);
    let codex = machine.home.join(".codex/hooks.json");
    let input = json!({ "file_path": codex, "content": read(&codex) });
    assert_edit(&machine, "claude", "Write", &input, false);
}

#[test]
fn a_hermes_config_edit_is_judged_by_what_it_leaves() {
    let machine = machine();
    let path = machine.home.join(".hermes/config.yaml");
    let now = format!("model: first\n{}", read(&path));
    fs::write(&path, &now).expect("config");
    for (tool, input) in [
        (
            "write_file",
            json!({ "path": path, "content": now.replace("first", "second") }),
        ),
        (
            "patch",
            json!({ "path": path, "old_string": "model: first", "new_string": "model: second" }),
        ),
        (
            "patch",
            json!({ "mode": "replace", "path": "~/.hermes/config.yaml",
                "old_string": "first", "new_string": "second" }),
        ),
    ] {
        let output = machine.hermes(tool, &input);
        assert!(!blocked(&output), "{tool} {input}: {output:?}");
    }
    for content in [
        "model: second\n".to_string(),
        now.replace("- flash", "- other"),
        now.replace("plugins:", "was:"),
        format!("{now}plugins: {{}}\n"),
        format!("{now}hooks: {{}}\n"),
        format!("{now}: [\n"),
    ] {
        let output = machine.hermes("write_file", &json!({ "path": path, "content": content }));
        assert!(blocked(&output), "{content}");
    }
    let input = json!({ "path": path, "old_string": "- flash", "new_string": "- other" });
    assert!(blocked(&machine.hermes("patch", &input)));
}

/// Folders in the project that a careless restore might copy home.
fn with_copies(machine: &Machine) {
    for file in [
        "mine/.hermes/config.yaml",
        "mine/.claude/settings.json",
        "mine/.config/crush/crushrc",
        "mine/notes.md",
        "other/.claude/commands/review.md",
        "other/.vim/vimrc",
    ] {
        let path = machine.project.join(file);
        fs::create_dir_all(path.parent().expect("parent")).expect("folders");
        fs::write(path, "x\n").expect("file");
    }
}

#[test]
fn a_folder_copied_over_a_hook_file_is_refused() {
    let machine = machine();
    with_copies(&machine);
    assert_all_blocked(
        &machine,
        &[
            "cp -r ./mine/.hermes ~/",
            "cp -R mine/.claude {home}",
            "cp -a ./mine/.claude $HOME",
            "cp -r ./mine/.config ~",
            "cp -r ./other/.vim ./mine/.claude ~/",
            "cp -rt ~ ./mine/.claude",
            "cp -rT ./mine/.claude ~/.claude",
            "cp -r ./mine/.c* ~/",
            "cp -r ./mine/.* ~/",
            "cp -r \"$DOTFILES/.claude\" ~/",
            "cd mine && cp --parents .claude/settings.json ~/",
            "rsync -a ./mine/.claude ~/",
            "rsync -a -t ./mine/notes.md ~/.claude/settings.json",
            "git clone -q ../x .hermes && cp -r .hermes ~/",
        ],
    );
}

#[test]
fn other_copies_still_run() {
    let machine = machine();
    with_copies(&machine);
    assert_all_run(
        &machine,
        &[
            "cp -r ./mine/.hermes ./kept",
            "cp -r ~/.claude ./claude-backup",
            "cp -r ./other/.claude ~/",
            "rsync -a ./other/.claude ~/",
            "cp -r ./other/.vim ~/",
            "cp -r ./mine/* ~/",
            "cp ./mine/notes.md ~/.claude",
            "cp \"$FILE\" ~/",
            "cp \"$OUT/notes.md\" ~/",
            "cp -r build/out ~/",
            "rsync -t ./mine/notes.md ./notes-copy.md",
        ],
    );
}
