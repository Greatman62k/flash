//! VS Code's Local harness reads Copilot's hook file. This says whether it is
//! here, and what would stop it from running that file.

use std::fs;
use std::path::{Path, PathBuf};

use super::copilot::copilot_config_dir;

/// Where VS Code keeps a user's data: desktop on Linux and macOS, and the
/// server that remote windows run.
const USER_DIRS: [&str; 6] = [
    ".config/Code/User",
    ".config/Code - Insiders/User",
    "Library/Application Support/Code/User",
    "Library/Application Support/Code - Insiders/User",
    ".vscode-server/data/User",
    ".vscode-server-insiders/data/User",
];

fn user_dirs(home: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    USER_DIRS.iter().map(|dir| home.join(dir))
}

/// Copilot Chat has stored something here.
pub(super) fn installed(home: &Path) -> bool {
    user_dirs(home).any(|dir| dir.join("globalStorage/github.copilot-chat").is_dir())
}

/// Why VS Code would not run the hook, as far as the user settings show.
/// Profiles, workspace settings, organisation policy and workspace trust are
/// not read.
pub(super) fn gap(home: &Path) -> Option<String> {
    if !installed(home) {
        return None;
    }
    if copilot_config_dir(home) != home.join(".copilot") {
        return Some(
            "VS Code's Local harness reads only ~/.copilot/hooks, and COPILOT_HOME puts \
             Flash's hook elsewhere"
                .to_string(),
        );
    }
    user_dirs(home).find_map(|dir| {
        let file = dir.join("settings.json");
        let text = squeezed(&fs::read_to_string(&file).ok()?);
        let off = if text.contains(r#""chat.useHooks":false"#) {
            "chat.useHooks is false"
        } else if text.contains(r#""~/.copilot/hooks":false"#) {
            "chat.hookFilesLocations turns ~/.copilot/hooks off"
        } else {
            return None;
        };
        Some(format!(
            "VS Code does not run Flash's hook: {off} in {}",
            file.display()
        ))
    })
}

/// The settings without whole-line comments and without spaces.
fn squeezed(text: &str) -> String {
    text.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(str::split_whitespace)
        .collect()
}
