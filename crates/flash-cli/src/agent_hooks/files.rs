//! Shared and standalone agent config files.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};

use super::adapters::Health;
use super::config::{TIMEOUT_SECS, read_json_object, write_json_object};

pub(super) const CURSOR_MARKER: &str = "hook --agent cursor";

pub(super) fn cursor_hooks_path(home: &Path) -> PathBuf {
    home.join(".cursor/hooks.json")
}

/// The two events Flash hooks, each with its matcher. `preToolUse` sees every
/// tool, so it is narrowed to the ones that change files; shell lines already
/// arrive through `beforeShellExecution`.
const CURSOR_EVENTS: [(&str, Option<&str>); 2] = [
    ("beforeShellExecution", None),
    (
        "preToolUse",
        Some("^(Write|StrReplace|Delete|Edit|MultiEdit|EditNotebook|ApplyPatch)$"),
    ),
];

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
    for (event, matcher) in CURSOR_EVENTS {
        let entries = hooks
            .entry(event)
            .or_insert_with(|| Value::Array(Vec::new()));
        let entries = entries.as_array_mut().with_context(|| {
            format!(
                "{}: hooks.{event} must be an array; Flash did not change it",
                path.display()
            )
        })?;
        entries.retain(|entry| !command_contains(entry, CURSOR_MARKER));
        let mut entry = json!({
            "command": command,
            "timeout": TIMEOUT_SECS,
            "failClosed": true
        });
        if let Some(matcher) = matcher {
            entry["matcher"] = Value::from(matcher);
        }
        entries.push(entry);
    }
    write_json_object(&path, &root)
}

pub(super) fn remove_cursor(home: &Path) -> Result<Option<PathBuf>> {
    let path = cursor_hooks_path(home);
    if !path.exists() {
        return Ok(None);
    }
    let mut root = read_json_object(&path)?;
    let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) else {
        return Ok(None);
    };
    let mut removed = false;
    for (event, _) in CURSOR_EVENTS {
        if let Some(entries) = hooks.get_mut(event).and_then(Value::as_array_mut) {
            let before = entries.len();
            entries.retain(|entry| !command_contains(entry, CURSOR_MARKER));
            removed |= entries.len() != before;
        }
    }
    if !removed {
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
    let found = CURSOR_EVENTS.map(|(event, _)| find_entry(&root, event, CURSOR_MARKER));
    if found.iter().all(Option::is_none) {
        return Health::Missing;
    }
    for ((_, matcher), entry) in CURSOR_EVENTS.into_iter().zip(found) {
        // One event without the other is an install from an older Flash.
        let Some(entry) = entry else {
            return Health::Stale;
        };
        if !command_contains(entry, exe) || entry.get("matcher").and_then(Value::as_str) != matcher
        {
            return Health::Stale;
        }
        if entry.get("failClosed").and_then(Value::as_bool) == Some(false) {
            return Health::Disabled(
                "the Flash hook is not fail-closed (failClosed: false)".to_string(),
            );
        }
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
/// Every tool: the parser lets the ones that change nothing through.
const KIRO_MATCHER: &str = "*";

pub(super) fn kiro_hooks_path(home: &Path) -> PathBuf {
    home.join(".kiro/hooks").join(KIRO_PLUGIN)
}

pub(super) fn kiro_command_contains(entry: &Value, needle: &str) -> bool {
    entry
        .get("action")
        .and_then(|action| action.get("command"))
        .and_then(Value::as_str)
        .is_some_and(|command| command.contains(needle))
}

pub(super) fn install_kiro_v3(home: &Path, command: &str) -> Result<()> {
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
        "description": "Save a Flash snapshot before the agent changes files",
        "trigger": "PreToolUse",
        "matcher": KIRO_MATCHER,
        "action": {
            "type": "command",
            "command": command
        },
        // Kiro reads the limit here, not inside `action`.
        "timeout": TIMEOUT_SECS,
        "enabled": true
    }));
    write_json_object(&path, &root)
}

pub(super) fn remove_kiro_v3(home: &Path) -> Result<Option<PathBuf>> {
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

pub(super) fn health_kiro_v3(home: &Path, exe: &str) -> Health {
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
    let every_tool = entry.get("matcher").and_then(Value::as_str) == Some(KIRO_MATCHER);
    if !every_tool || entry.get("timeout").and_then(Value::as_u64).is_none() {
        return Health::Disabled(
            "the Flash hook does not run before every tool that changes files, or has no time limit Kiro reads; run `flash setup` again"
                .to_string(),
        );
    }
    Health::Ok
}

pub(super) fn preflight_kiro_v3(home: &Path) -> Result<()> {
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
