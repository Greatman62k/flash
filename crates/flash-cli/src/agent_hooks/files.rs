//! Shared and standalone agent config files.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};

use super::adapters::Health;
use super::config::{read_json_object, write_json_object};

pub(super) const COPILOT_MARKER: &str = "hook --agent copilot";
pub(super) const COPILOT_PLUGIN: &str = "flash.json";

pub(super) fn copilot_config_dir(home: &Path) -> PathBuf {
    let same_home = std::env::var_os("HOME").is_some_and(|value| Path::new(&value) == home);
    if same_home
        && let Some(copilot) = std::env::var_os("COPILOT_HOME").filter(|value| !value.is_empty())
    {
        return PathBuf::from(copilot);
    }
    home.join(".copilot")
}

pub(super) fn copilot_hooks_path(home: &Path) -> PathBuf {
    copilot_config_dir(home).join("hooks").join(COPILOT_PLUGIN)
}

pub(super) fn install_copilot(home: &Path, command: &str) -> Result<()> {
    let path = copilot_hooks_path(home);
    let mut root = if path.exists() {
        read_json_object(&path)?
    } else {
        Map::new()
    };
    root.entry("version".to_string()).or_insert(Value::from(1));
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    let hooks = hooks.as_object_mut().with_context(|| {
        format!(
            "{}: hooks must be an object; Flash did not change it",
            path.display()
        )
    })?;
    let entries = hooks
        .entry("preToolUse")
        .or_insert_with(|| Value::Array(Vec::new()));
    let entries = entries.as_array_mut().with_context(|| {
        format!(
            "{}: hooks.preToolUse must be an array; Flash did not change it",
            path.display()
        )
    })?;
    let had_marker = entries
        .iter()
        .any(|entry| command_contains(entry, COPILOT_MARKER));
    if path.exists() && !had_marker {
        bail!(
            "{} exists and was not written by Flash; move it aside before installing the Flash hook",
            path.display()
        );
    }
    entries.retain(|entry| !command_contains(entry, COPILOT_MARKER));
    entries.push(json!({
        "type": "command",
        "command": command,
        "timeoutSec": 30,
        "matcher": "bash"
    }));
    write_json_object(&path, &root)
}

pub(super) fn remove_copilot(home: &Path) -> Result<Option<PathBuf>> {
    let path = copilot_hooks_path(home);
    if !path.exists() {
        return Ok(None);
    }
    let mut root = read_json_object(&path)?;
    let Some(entries) = root
        .get_mut("hooks")
        .and_then(Value::as_object_mut)
        .and_then(|hooks| hooks.get_mut("preToolUse"))
        .and_then(Value::as_array_mut)
    else {
        return Ok(None);
    };
    let before = entries.len();
    entries.retain(|entry| !command_contains(entry, COPILOT_MARKER));
    if entries.len() == before {
        return Ok(None);
    }
    if entries.is_empty() && only_our_file(&root) {
        fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
    } else {
        write_json_object(&path, &root)?;
    }
    Ok(Some(path))
}

fn only_our_file(root: &Map<String, Value>) -> bool {
    let mut keys: Vec<&str> = root.keys().map(String::as_str).collect();
    keys.sort_unstable();
    if keys != ["hooks", "version"] {
        return false;
    }
    root.get("hooks")
        .and_then(Value::as_object)
        .is_some_and(|hooks| {
            let mut keys: Vec<&str> = hooks.keys().map(String::as_str).collect();
            keys.sort_unstable();
            keys == ["preToolUse"]
        })
}

pub(super) fn health_copilot(home: &Path, exe: &str) -> Health {
    let path = copilot_hooks_path(home);
    if !path.exists() {
        return Health::Missing;
    }
    let root = match read_json_object(&path) {
        Ok(root) => root,
        Err(error) => return Health::Unreadable(error.to_string()),
    };
    let Some(entry) = find_entry(&root, "preToolUse", COPILOT_MARKER) else {
        return Health::Missing;
    };
    if !command_contains(entry, exe) {
        return Health::Stale;
    }
    if disabled_all(&root) {
        return Health::Disabled("disableAllHooks is true".to_string());
    }
    let settings = copilot_config_dir(home).join("settings.json");
    if let Ok(settings) = read_json_object(&settings)
        && disabled_all(&settings)
    {
        return Health::Disabled(format!(
            "disableAllHooks is true in {}",
            settings_path_display(home)
        ));
    }
    Health::Ok
}

fn settings_path_display(home: &Path) -> String {
    copilot_config_dir(home)
        .join("settings.json")
        .display()
        .to_string()
}

fn disabled_all(root: &Map<String, Value>) -> bool {
    root.get("disableAllHooks").and_then(Value::as_bool) == Some(true)
}

pub(super) fn preflight_copilot(home: &Path) -> Result<()> {
    let path = copilot_hooks_path(home);
    if path.exists() {
        let _ = read_json_object(&path)?;
    }
    Ok(())
}

pub(super) const CURSOR_MARKER: &str = "hook --agent cursor";

pub(super) fn cursor_hooks_path(home: &Path) -> PathBuf {
    home.join(".cursor/hooks.json")
}

pub(super) fn install_cursor(home: &Path, command: &str) -> Result<()> {
    let path = cursor_hooks_path(home);
    let mut root = if path.exists() {
        read_json_object(&path)?
    } else {
        Map::new()
    };
    root.entry("version".to_string()).or_insert(Value::from(1));
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    let hooks = hooks.as_object_mut().with_context(|| {
        format!(
            "{}: hooks must be an object; Flash did not change it",
            path.display()
        )
    })?;
    let entries = hooks
        .entry("beforeShellExecution")
        .or_insert_with(|| Value::Array(Vec::new()));
    let entries = entries.as_array_mut().with_context(|| {
        format!(
            "{}: hooks.beforeShellExecution must be an array; Flash did not change it",
            path.display()
        )
    })?;
    entries.retain(|entry| !command_contains(entry, CURSOR_MARKER));
    entries.push(json!({
        "command": command,
        "timeout": 30,
        "failClosed": true
    }));
    write_json_object(&path, &root)
}

pub(super) fn remove_cursor(home: &Path) -> Result<Option<PathBuf>> {
    let path = cursor_hooks_path(home);
    if !path.exists() {
        return Ok(None);
    }
    let mut root = read_json_object(&path)?;
    let Some(entries) = root
        .get_mut("hooks")
        .and_then(Value::as_object_mut)
        .and_then(|hooks| hooks.get_mut("beforeShellExecution"))
        .and_then(Value::as_array_mut)
    else {
        return Ok(None);
    };
    let before = entries.len();
    entries.retain(|entry| !command_contains(entry, CURSOR_MARKER));
    if entries.len() == before {
        return Ok(None);
    }
    write_json_object(&path, &root)?;
    Ok(Some(path))
}

pub(super) fn health_cursor(home: &Path, exe: &str) -> Health {
    let path = cursor_hooks_path(home);
    if !path.exists() {
        return Health::Missing;
    }
    let root = match read_json_object(&path) {
        Ok(root) => root,
        Err(error) => return Health::Unreadable(error.to_string()),
    };
    let Some(entry) = find_entry(&root, "beforeShellExecution", CURSOR_MARKER) else {
        return Health::Missing;
    };
    if !command_contains(entry, exe) {
        return Health::Stale;
    }
    if entry.get("failClosed").and_then(Value::as_bool) == Some(false) {
        return Health::Disabled(
            "the Flash hook is not fail-closed (failClosed: false)".to_string(),
        );
    }
    Health::Ok
}

pub(super) fn preflight_cursor(home: &Path) -> Result<()> {
    let path = cursor_hooks_path(home);
    if path.exists() {
        let _ = read_json_object(&path)?;
    }
    Ok(())
}

pub(super) const KIRO_MARKER: &str = "hook --agent kiro";
pub(super) const KIRO_PLUGIN: &str = "flash-guard.json";

pub(super) fn kiro_hooks_path(home: &Path) -> PathBuf {
    home.join(".kiro/hooks").join(KIRO_PLUGIN)
}

fn kiro_command_contains(entry: &Value, needle: &str) -> bool {
    entry
        .get("action")
        .and_then(|action| action.get("command"))
        .and_then(Value::as_str)
        .is_some_and(|command| command.contains(needle))
}

pub(super) fn install_kiro(home: &Path, command: &str) -> Result<()> {
    let path = kiro_hooks_path(home);
    let mut root = if path.exists() {
        read_json_object(&path)?
    } else {
        Map::new()
    };
    let had_marker = root
        .get("hooks")
        .and_then(Value::as_array)
        .is_some_and(|hooks| {
            hooks
                .iter()
                .any(|entry| kiro_command_contains(entry, KIRO_MARKER))
        });
    if path.exists() && !had_marker {
        bail!(
            "{} exists and was not written by Flash; move it aside before installing the Flash hook",
            path.display()
        );
    }
    root.entry("version".to_string())
        .or_insert_with(|| Value::String("v1".to_string()));
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Array(Vec::new()));
    let hooks = hooks.as_array_mut().with_context(|| {
        format!(
            "{}: hooks must be an array; Flash did not change it",
            path.display()
        )
    })?;
    hooks.retain(|entry| !kiro_command_contains(entry, KIRO_MARKER));
    hooks.push(json!({
        "name": "flash-guard",
        "description": "Checkpoint guarded Git commands before the agent runs them",
        "trigger": "PreToolUse",
        "matcher": "shell",
        "action": {
            "type": "command",
            "command": command,
            "timeout": 30
        },
        "enabled": true
    }));
    write_json_object(&path, &root)
}

pub(super) fn remove_kiro(home: &Path) -> Result<Option<PathBuf>> {
    let path = kiro_hooks_path(home);
    if !path.exists() {
        return Ok(None);
    }
    let mut root = read_json_object(&path)?;
    let Some(hooks) = root.get_mut("hooks").and_then(Value::as_array_mut) else {
        return Ok(None);
    };
    let before = hooks.len();
    hooks.retain(|entry| !kiro_command_contains(entry, KIRO_MARKER));
    if hooks.len() == before {
        return Ok(None);
    }
    if hooks.is_empty() {
        fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
    } else {
        write_json_object(&path, &root)?;
    }
    Ok(Some(path))
}

pub(super) fn health_kiro(home: &Path, exe: &str) -> Health {
    let path = kiro_hooks_path(home);
    if !path.exists() {
        return Health::Missing;
    }
    let root = match read_json_object(&path) {
        Ok(root) => root,
        Err(error) => return Health::Unreadable(error.to_string()),
    };
    let Some(entry) = root
        .get("hooks")
        .and_then(Value::as_array)
        .and_then(|hooks| {
            hooks
                .iter()
                .find(|entry| kiro_command_contains(entry, KIRO_MARKER))
        })
    else {
        return Health::Missing;
    };
    if !kiro_command_contains(entry, exe) {
        return Health::Stale;
    }
    if entry.get("enabled").and_then(Value::as_bool) == Some(false) {
        return Health::Disabled("the flash-guard hook has enabled = false".to_string());
    }
    Health::Ok
}

pub(super) fn preflight_kiro(home: &Path) -> Result<()> {
    let path = kiro_hooks_path(home);
    if path.exists() {
        let _ = read_json_object(&path)?;
    }
    Ok(())
}

pub(super) fn find_entry<'a>(
    root: &'a Map<String, Value>,
    event: &str,
    marker: &str,
) -> Option<&'a Value> {
    root.get("hooks")
        .and_then(Value::as_object)
        .and_then(|hooks| hooks.get(event))
        .and_then(Value::as_array)
        .and_then(|entries| entries.iter().find(|entry| command_contains(entry, marker)))
}

pub(super) fn command_contains(entry: &Value, needle: &str) -> bool {
    entry
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|command| command.contains(needle))
}
