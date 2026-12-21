//! Google Antigravity hooks.json (top-level named hook groups).

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde_json::{Map, Value, json};

use super::adapters::Health;
use super::config::{read_json_object, write_json_object};

const GROUP: &str = "flash-guard";
const MARKER: &str = "hook --agent antigravity";

fn hooks_path(home: &Path) -> PathBuf {
    home.join(".gemini/config/hooks.json")
}

fn group_contains_marker(group: &Value) -> bool {
    group
        .get("PreToolUse")
        .and_then(Value::as_array)
        .is_some_and(|groups| {
            groups.iter().any(|matcher_group| {
                matcher_group
                    .get("hooks")
                    .and_then(Value::as_array)
                    .is_some_and(|hooks| {
                        hooks.iter().any(|hook| {
                            hook.get("command")
                                .and_then(Value::as_str)
                                .is_some_and(|command| command.contains(MARKER))
                        })
                    })
            })
        })
}

fn marker_hook(group: &Value) -> Option<&Value> {
    group
        .get("PreToolUse")
        .and_then(Value::as_array)
        .and_then(|groups| {
            groups.iter().find_map(|matcher_group| {
                matcher_group
                    .get("hooks")
                    .and_then(Value::as_array)
                    .and_then(|hooks| {
                        hooks.iter().find(|hook| {
                            hook.get("command")
                                .and_then(Value::as_str)
                                .is_some_and(|command| command.contains(MARKER))
                        })
                    })
            })
        })
}

pub(super) fn install(home: &Path, command: &str) -> Result<()> {
    let path = hooks_path(home);
    let mut root = if path.exists() {
        read_json_object(&path)?
    } else {
        Map::new()
    };
    if let Some(existing) = root.get(GROUP)
        && !group_contains_marker(existing)
    {
        bail!(
            "{} already has a \"{GROUP}\" hook group that was not written by Flash; rename it before installing the Flash hook",
            path.display()
        );
    }
    root.insert(
        GROUP.to_string(),
        json!({
            "PreToolUse": [{
                "matcher": "run_command",
                "hooks": [{
                    "type": "command",
                    "command": command,
                    "timeout": 30
                }]
            }]
        }),
    );
    write_json_object(&path, &root)
}

pub(super) fn remove(home: &Path) -> Result<Option<PathBuf>> {
    let path = hooks_path(home);
    if !path.exists() {
        return Ok(None);
    }
    let mut root = read_json_object(&path)?;
    let Some(group) = root.get(GROUP) else {
        return Ok(None);
    };
    if !group_contains_marker(group) {
        return Ok(None);
    }
    root.remove(GROUP);
    write_json_object(&path, &root)?;
    Ok(Some(path))
}

pub(super) fn health(home: &Path, exe: &str) -> Health {
    let path = hooks_path(home);
    if !path.exists() {
        return Health::Missing;
    }
    let root = match read_json_object(&path) {
        Ok(root) => root,
        Err(error) => return Health::Unreadable(error.to_string()),
    };
    let Some(group) = root.get(GROUP) else {
        return Health::Missing;
    };
    if group.get("enabled").and_then(Value::as_bool) == Some(false) {
        return Health::Disabled("the flash-guard hook group has enabled = false".to_string());
    }
    let Some(hook) = marker_hook(group) else {
        return Health::Missing;
    };
    if !hook
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|command| command.contains(exe))
    {
        return Health::Stale;
    }
    Health::Ok
}

pub(super) fn preflight(home: &Path) -> Result<()> {
    let path = hooks_path(home);
    if path.exists() {
        let _ = read_json_object(&path)?;
    }
    Ok(())
}
