//! Whether Claude Code's settings stop the hooks in the user's own file.
//!
//! `disableAllHooks` takes the value left after precedence: managed settings,
//! then the project's local file, its shared file and the user's file.
//! `allowManagedHooksOnly` counts in managed settings only. Settings that come
//! from a server, device management or the command line are not visible here.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::adapters::Health;
use super::config::read_json_object;
use crate::project;

#[cfg(target_os = "macos")]
const MANAGED_DIR: &str = "/Library/Application Support/ClaudeCode";
#[cfg(not(target_os = "macos"))]
const MANAGED_DIR: &str = "/etc/claude-code";

const ALL_OFF: &str = "disableAllHooks";
const MANAGED_ONLY: &str = "allowManagedHooksOnly";

/// What keeps Claude Code from running the user's hooks for a session started
/// here or at the top of this repository.
pub(super) fn blocking(home: &Path) -> Option<Health> {
    let current = std::env::current_dir().ok();
    check(Path::new(MANAGED_DIR), home, current.as_deref()).unwrap_or_else(Some)
}

fn check(managed: &Path, home: &Path, current: Option<&Path>) -> Result<Option<Health>, Health> {
    let files = managed_files(managed)?;
    if let Some((true, file)) = setting(&files, MANAGED_ONLY)? {
        return Ok(Some(off(MANAGED_ONLY, &file)));
    }
    // A managed value, on or off, overrides every other file.
    if let Some((disabled, file)) = setting(&files, ALL_OFF)? {
        return Ok(disabled.then(|| off(ALL_OFF, &file)));
    }
    let user = home.join(".claude/settings.json");
    let root = current.and_then(|dir| project::find_workspace(dir).ok());
    for session in [current, root.as_deref()] {
        // Lowest precedence first: the last file that has the key wins.
        let mut chain = vec![user.clone()];
        if let Some(dir) = session {
            chain.push(dir.join(".claude/settings.json"));
            chain.push(dir.join(".claude/settings.local.json"));
            // Claude Code keeps the local file at the top of the repository.
            chain.extend(
                root.as_ref()
                    .map(|top| top.join(".claude/settings.local.json")),
            );
        }
        if let Some((true, file)) = setting(&chain, ALL_OFF)? {
            return Ok(Some(off(ALL_OFF, &file)));
        }
    }
    Ok(None)
}

fn off(key: &str, file: &Path) -> Health {
    Health::Disabled(format!("{key} is true in {}", file.display()))
}

/// `managed-settings.json`, then the drop-in files in the order they apply.
fn managed_files(dir: &Path) -> Result<Vec<PathBuf>, Health> {
    let mut drop_ins = Vec::new();
    let drop_in_dir = dir.join("managed-settings.d");
    let unreadable =
        |error: std::io::Error| Health::Unreadable(format!("{}: {error}", drop_in_dir.display()));
    match fs::read_dir(&drop_in_dir) {
        Ok(entries) => {
            for entry in entries {
                let path = entry.map_err(unreadable)?.path();
                if path
                    .extension()
                    .is_some_and(|extension| extension == "json")
                {
                    drop_ins.push(path);
                }
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(unreadable(error)),
    }
    drop_ins.sort();
    drop_ins.insert(0, dir.join("managed-settings.json"));
    Ok(drop_ins)
}

/// The value of `key` in the last of `files` that sets it, and that file.
fn setting(files: &[PathBuf], key: &str) -> Result<Option<(bool, PathBuf)>, Health> {
    let mut found = None;
    for file in files {
        let settings =
            read_json_object(file).map_err(|error| Health::Unreadable(format!("{error:#}")))?;
        if let Some(value) = settings.get(key).and_then(Value::as_bool) {
            found = Some((value, file.clone()));
        }
    }
    Ok(found)
}

#[cfg(test)]
#[path = "claude_settings_tests.rs"]
mod tests;
