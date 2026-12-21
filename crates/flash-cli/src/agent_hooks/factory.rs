//! Factory Droid hooks.json (top-level event keys).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{Map, Value, json};

use super::adapters::Health;
use super::config::{read_json_object, write_json_object};

const MARKER: &str = "hook --agent factory";

fn hooks_path(home: &Path) -> PathBuf {
    home.join(".factory/hooks.json")
}

pub(super) fn install(home: &Path, command: &str) -> Result<()> {
    let path = hooks_path(home);
    let mut root = if path.exists() {
        read_json_object(&path)?
    } else {
        Map::new()
    };
    let groups = root
        .entry("PreToolUse")
        .or_insert_with(|| Value::Array(Vec::new()));
    let groups = groups.as_array_mut().with_context(|| {
        format!(
            "{}: PreToolUse must be an array; Flash did not change it",
            path.display()
        )
    })?;
    groups.retain_mut(|group| {
        let Some(hooks) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
            return true;
        };
        hooks.retain(|hook| !command_contains(hook, MARKER));
        !hooks.is_empty()
    });
    groups.push(json!({
        "matcher": "Execute",
        "hooks": [{
            "type": "command",
            "command": command,
            "timeout": 60,
            "onFailure": "block"
        }]
    }));
    write_json_object(&path, &root)
}

pub(super) fn remove(home: &Path) -> Result<Option<PathBuf>> {
    let path = hooks_path(home);
    if !path.exists() {
        return Ok(None);
    }
    let mut root = read_json_object(&path)?;
    let Some(groups) = root.get_mut("PreToolUse").and_then(Value::as_array_mut) else {
        return Ok(None);
    };
    let before = groups.len();
    let hooks_before: usize = groups
        .iter()
        .map(|group| group["hooks"].as_array().map_or(0, Vec::len))
        .sum();
    groups.retain_mut(|group| {
        let Some(hooks) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
            return true;
        };
        hooks.retain(|hook| !command_contains(hook, MARKER));
        !hooks.is_empty()
    });
    let hooks_after: usize = groups
        .iter()
        .map(|group| group["hooks"].as_array().map_or(0, Vec::len))
        .sum();
    if groups.len() == before && hooks_after == hooks_before {
        return Ok(None);
    }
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
    let Some(hook) = root
        .get("PreToolUse")
        .and_then(Value::as_array)
        .and_then(|groups| {
            groups.iter().find_map(|group| {
                group["hooks"]
                    .as_array()
                    .and_then(|hooks| hooks.iter().find(|hook| command_contains(hook, MARKER)))
            })
        })
    else {
        return Health::Missing;
    };
    if !command_contains(hook, exe) {
        return Health::Stale;
    }
    if root.get("hooksDisabled").and_then(Value::as_bool) == Some(true) {
        return Health::Disabled("hooksDisabled is true in ~/.factory/hooks.json".to_string());
    }
    if settings_disabled(home) {
        return Health::Disabled("hooksDisabled is true in ~/.factory/settings.json".to_string());
    }
    if hook.get("onFailure").and_then(Value::as_str) != Some("block") {
        return Health::Disabled(
            "the Flash hook is not fail-closed (missing onFailure: block)".to_string(),
        );
    }
    Health::Ok
}

fn settings_disabled(home: &Path) -> bool {
    let path = home.join(".factory/settings.json");
    read_json_object(&path).ok().and_then(|root| {
        root.get("hooks")
            .and_then(|hooks| hooks.get("hooksDisabled"))
            .and_then(Value::as_bool)
    }) == Some(true)
}

pub(super) fn preflight(home: &Path) -> Result<()> {
    let path = hooks_path(home);
    if path.exists() {
        let _ = read_json_object(&path)?;
    }
    Ok(())
}

fn command_contains(entry: &Value, needle: &str) -> bool {
    entry
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|command| command.contains(needle))
}
