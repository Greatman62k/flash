//! Google Antigravity hooks.json (top-level named hook groups).

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde_json::{Map, Value, json};

use super::adapters::Health;
use super::config::{TIMEOUT_SECS, read_json_object, write_json_object};

const GROUP: &str = "flash-guard";
const MARKER: &str = "hook --agent antigravity";
/// Every tool: the parser lets the ones that change nothing through.
const MATCHER: &str = "*";

fn hooks_path(home: &Path) -> PathBuf {
    home.join(".gemini/config/hooks.json")
}

/// Flash's hook and the matcher of the group it is in.
fn marker_hook(group: &Value) -> Option<(&str, &Value)> {
    group
        .get("PreToolUse")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|matcher_group| {
            let hook = matcher_group
                .get("hooks")
                .and_then(Value::as_array)?
                .iter()
                .find(|hook| {
                    hook.get("command")
                        .and_then(Value::as_str)
                        .is_some_and(|command| command.contains(MARKER))
                })?;
            let matcher = matcher_group.get("matcher").and_then(Value::as_str);
            Some((matcher.unwrap_or(""), hook))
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
        && marker_hook(existing).is_none()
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
                "matcher": MATCHER,
                "hooks": [{
                    "type": "command",
                    "command": command,
                    "timeout": TIMEOUT_SECS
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
    if marker_hook(group).is_none() {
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
    let Some((matcher, hook)) = marker_hook(group) else {
        return Health::Missing;
    };
    if !hook
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|command| command.contains(exe))
    {
        return Health::Stale;
    }
    if !matches!(matcher, "" | "*" | ".*") {
        return Health::Disabled(
            "the Flash hook does not run before every tool that changes files; run `flash setup` again"
                .to_string(),
        );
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
