//! Grok Build hooks (`~/.grok/hooks/*.json`).

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};

use super::adapters::Health;
use super::config::{TIMEOUT_SECS, read_json_object, write_json_object};

const MARKER: &str = "hook --agent grok";
const PLUGIN: &str = "flash-guard.json";

fn hooks_path(home: &Path) -> PathBuf {
    home.join(".grok/hooks").join(PLUGIN)
}

fn command_contains(entry: &Value, needle: &str) -> bool {
    entry
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|command| command.contains(needle))
}

fn remove_marker_groups(groups: &mut Vec<Value>) -> bool {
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
    groups.len() != before || hooks_after != hooks_before
}

pub(super) fn install(home: &Path, command: &str) -> Result<()> {
    let path = hooks_path(home);
    let mut root = if path.exists() {
        read_json_object(&path)?
    } else {
        Map::new()
    };
    let had_marker = root
        .get("hooks")
        .and_then(Value::as_object)
        .and_then(|hooks| hooks.get("PreToolUse"))
        .and_then(Value::as_array)
        .is_some_and(|groups| {
            groups.iter().any(|group| {
                group["hooks"]
                    .as_array()
                    .is_some_and(|hooks| hooks.iter().any(|hook| command_contains(hook, MARKER)))
            })
        });
    if path.exists() && !had_marker {
        bail!(
            "{} exists and was not written by Flash; move it aside before installing the Flash hook",
            path.display()
        );
    }
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    let hooks = hooks.as_object_mut().with_context(|| {
        format!(
            "{}: hooks must be an object; Flash did not change it",
            path.display()
        )
    })?;
    let groups = hooks
        .entry("PreToolUse")
        .or_insert_with(|| Value::Array(Vec::new()));
    let groups = groups.as_array_mut().with_context(|| {
        format!(
            "{}: hooks.PreToolUse must be an array; Flash did not change it",
            path.display()
        )
    })?;
    remove_marker_groups(groups);
    // No matcher: edits, `monitor` and MCP tools must be seen too.
    groups.push(json!({
        "hooks": [{
            "type": "command",
            "command": command,
            "timeout": TIMEOUT_SECS,
            "failClosed": true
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
    let Some(groups) = root
        .get_mut("hooks")
        .and_then(Value::as_object_mut)
        .and_then(|hooks| hooks.get_mut("PreToolUse"))
        .and_then(Value::as_array_mut)
    else {
        return Ok(None);
    };
    if !remove_marker_groups(groups) {
        return Ok(None);
    }
    if groups.is_empty() {
        fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
    } else {
        write_json_object(&path, &root)?;
    }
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
    let Some((group, hook)) = root
        .get("hooks")
        .and_then(Value::as_object)
        .and_then(|hooks| hooks.get("PreToolUse"))
        .and_then(Value::as_array)
        .and_then(|groups| {
            groups.iter().find_map(|group| {
                group["hooks"]
                    .as_array()
                    .and_then(|hooks| hooks.iter().find(|hook| command_contains(hook, MARKER)))
                    .map(|hook| (group, hook))
            })
        })
    else {
        return Health::Missing;
    };
    if !command_contains(hook, exe) {
        return Health::Stale;
    }
    if hook.get("failClosed").and_then(Value::as_bool) != Some(true) {
        return Health::Disabled(
            "the Flash hook is not fail-closed (missing failClosed: true)".to_string(),
        );
    }
    let matcher = group.get("matcher").and_then(Value::as_str);
    if matcher.is_some_and(|matcher| !matches!(matcher, "" | "*")) {
        return Health::Outdated("file edits, `monitor` and MCP tools are not saved first");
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
