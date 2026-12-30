//! Where Flash's agent hooks live. An agent may read these files, not change
//! them.

use std::fs;
use std::path::{Path, PathBuf};

use super::{OPENCODE_MARKER, OPENCODE_PLUGIN, adapters, plugins};
use super::{copilot, crush, files, hermes_config};

/// A settings file, named by the end of its path, and the words that turn
/// hooks off when written into it.
pub(crate) type Switch = (PathBuf, &'static [&'static str]);

/// The files that hold a Flash hook now. Agents without one are left out, so
/// their settings stay free to edit.
pub(crate) fn hook_files(home: &Path) -> Vec<PathBuf> {
    let hermes = home.join(".hermes/plugins/flash");
    let has_plugin = holds(&hermes.join("__init__.py"), hermes_config::MARKER);
    let config = home.join(".hermes/config.yaml");
    let has_config = has_plugin || holds(&config, "hook --agent hermes");
    let mut kept: Vec<PathBuf> = candidates(home)
        .into_iter()
        .filter(|(path, marker)| holds(path, marker))
        .map(|(path, _)| path)
        .collect();
    kept.extend(has_plugin.then_some(hermes));
    kept.extend(has_config.then_some(config));
    kept
}

/// Where `id`'s hook may be, whether or not Flash's entry is there now.
pub(super) fn marked_files(home: &Path, id: &str) -> Vec<PathBuf> {
    let ends = format!(" {id}");
    candidates(home)
        .into_iter()
        .filter(|(_, marker)| marker.ends_with(&ends))
        .map(|(path, _)| path)
        .collect()
}

/// Each hook file but Hermes's, and what Flash writes in it.
fn candidates(home: &Path) -> Vec<(PathBuf, &'static str)> {
    let opencode = adapters::opencode_config_dir(home).join("plugins");
    let amp = plugins::amp_config_dir(home).join("plugins");
    vec![
        (home.join(".claude/settings.json"), "hook --agent claude"),
        (home.join(".codex/hooks.json"), "hook --agent codex"),
        (home.join(".gemini/settings.json"), "hook --agent gemini"),
        (
            home.join(".gemini/config/hooks.json"),
            "hook --agent antigravity",
        ),
        (copilot::copilot_hooks_path(home), copilot::COPILOT_MARKER),
        (files::cursor_hooks_path(home), files::CURSOR_MARKER),
        (home.join(".qwen/settings.json"), "hook --agent qwen"),
        (files::kiro_hooks_path(home), files::KIRO_MARKER),
        (crush::crushrc_path(home), crush::CRUSH_MARKER),
        (home.join(".factory/settings.json"), "hook --agent factory"),
        (home.join(".factory/hooks.json"), "hook --agent factory"),
        (amp.join(plugins::AMP_PLUGIN), plugins::AMP_MARKER),
        (
            home.join(".grok/hooks/flash-guard.json"),
            "hook --agent grok",
        ),
        (opencode.join(OPENCODE_PLUGIN), OPENCODE_MARKER),
    ]
}

/// How a settings file is written.
#[derive(Clone, Copy)]
pub(crate) enum Format {
    Json,
    Yaml,
}

/// The files that hold a Flash hook among the user's other settings. The rest
/// of `hook_files` are Flash's own, with nothing else in them to change.
pub(crate) fn settings_files(home: &Path) -> Vec<(PathBuf, Format)> {
    let held = hook_files(home);
    [
        (".claude/settings.json", Format::Json),
        (".gemini/settings.json", Format::Json),
        (".qwen/settings.json", Format::Json),
        (".factory/settings.json", Format::Json),
        (".hermes/config.yaml", Format::Yaml),
    ]
    .into_iter()
    .map(|(file, format)| (home.join(file), format))
    .filter(|(file, _)| held.contains(file))
    .collect()
}

/// Ways to turn hooks off that leave Flash's own entry alone, such as a
/// project's settings file.
pub(crate) fn switches(home: &Path) -> Vec<Switch> {
    const CLAUDE: &[&str] = &["disableAllHooks", "allowManagedHooksOnly"];
    const VSCODE: &[&str] = &["chat.useHooks", "chat.hookFilesLocations"];
    let mut switches: Vec<Switch> = [
        (".claude/settings.json", CLAUDE),
        (".claude/settings.local.json", CLAUDE),
        (
            ".qwen/settings.json",
            &["disableAllHooks", "flash-guard"] as &[_],
        ),
        (".gemini/settings.json", &["hooksConfig", "flash-guard"]),
        (".factory/settings.json", &["hooksDisabled"]),
        (".factory/hooks.json", &["hooksDisabled"]),
        (
            ".codex/config.toml",
            &["hooks=false", "unified_exec_tty=true"],
        ),
        (".vscode/settings.json", VSCODE),
        ("Code/User/settings.json", VSCODE),
        ("Code - Insiders/User/settings.json", VSCODE),
        ("data/User/settings.json", VSCODE),
        ("data/Machine/settings.json", VSCODE),
    ]
    .into_iter()
    .map(|(file, words)| (PathBuf::from(file), words))
    .collect();
    // Droid reads this file instead of the settings file Flash is in.
    if holds(&home.join(".factory/settings.json"), "hook --agent factory") {
        switches.push((home.join(".factory/hooks.json"), &["PreToolUse"]));
    }
    switches
}

fn holds(path: &Path, marker: &str) -> bool {
    fs::read(path).is_ok_and(|bytes| {
        bytes
            .windows(marker.len())
            .any(|window| window == marker.as_bytes())
    })
}
