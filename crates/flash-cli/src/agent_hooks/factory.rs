//! Factory Droid hooks.
//!
//! Droid reads hooks from `~/.factory/hooks.json` (top-level event keys) and, when that file does not
//! define an event, from the `hooks` key of `~/.factory/settings.json`. The docs name `hooks.json` as
//! the user-level file, but a reported bug says `hooks.json` entries are silently ignored while the
//! `settings.json` `hooks` key always fires. So Flash installs into `settings.json` and only uses
//! `hooks.json` when that file already defines `PreToolUse` hooks of its own (an event defined there
//! overrides `settings.json`, so an entry placed in `settings.json` would be shadowed).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{Map, Value, json};

use super::adapters::Health;
use super::config::{TIMEOUT_SECS, read_json_object, write_json_object};

const MARKER: &str = "hook --agent factory";

/// The shell tool and the tools that write files.
const MATCHER: &str = "Execute|Create|Edit|ApplyPatch";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Loc {
    HooksJson,
    Settings,
}

const BOTH: [Loc; 2] = [Loc::HooksJson, Loc::Settings];

fn path_for(home: &Path, loc: Loc) -> PathBuf {
    match loc {
        Loc::HooksJson => home.join(".factory/hooks.json"),
        Loc::Settings => home.join(".factory/settings.json"),
    }
}

fn groups_ref(root: &Map<String, Value>, loc: Loc) -> Option<&Vec<Value>> {
    let value = match loc {
        Loc::HooksJson => root.get("PreToolUse"),
        Loc::Settings => root.get("hooks").and_then(|hooks| hooks.get("PreToolUse")),
    };
    value.and_then(Value::as_array)
}

fn groups_mut<'a>(
    root: &'a mut Map<String, Value>,
    loc: Loc,
    path: &Path,
) -> Result<&'a mut Vec<Value>> {
    let slot = match loc {
        Loc::HooksJson => root
            .entry("PreToolUse")
            .or_insert_with(|| Value::Array(Vec::new())),
        Loc::Settings => {
            let hooks = root
                .entry("hooks")
                .or_insert_with(|| Value::Object(Map::new()));
            let hooks = hooks.as_object_mut().with_context(|| {
                format!(
                    "{}: hooks must be an object; Flash did not change it",
                    path.display()
                )
            })?;
            hooks
                .entry("PreToolUse")
                .or_insert_with(|| Value::Array(Vec::new()))
        }
    };
    slot.as_array_mut().with_context(|| {
        format!(
            "{}: PreToolUse must be an array; Flash did not change it",
            path.display()
        )
    })
}

/// Drop the key again when removing our entry left it empty.
fn drop_empty_key(root: &mut Map<String, Value>, loc: Loc) {
    match loc {
        Loc::HooksJson => {
            if root
                .get("PreToolUse")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
            {
                root.remove("PreToolUse");
            }
        }
        Loc::Settings => {
            let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) else {
                return;
            };
            let empty = hooks
                .get("PreToolUse")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty);
            if empty {
                hooks.remove("PreToolUse");
            }
        }
    }
}

/// Remove our hook entries from a groups array; true when anything was removed.
fn strip_ours(groups: &mut Vec<Value>) -> bool {
    let before: usize = groups
        .iter()
        .map(|group| group["hooks"].as_array().map_or(0, Vec::len))
        .sum();
    let group_count = groups.len();
    groups.retain_mut(|group| {
        let Some(hooks) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
            return true;
        };
        hooks.retain(|hook| !command_contains(hook, MARKER));
        !hooks.is_empty()
    });
    let after: usize = groups
        .iter()
        .map(|group| group["hooks"].as_array().map_or(0, Vec::len))
        .sum();
    after != before || groups.len() != group_count
}

/// True when a groups array holds a hook that is not ours (or a group we cannot read).
fn has_foreign(groups: &[Value]) -> bool {
    groups.iter().any(|group| {
        group["hooks"]
            .as_array()
            .is_none_or(|hooks| hooks.iter().any(|hook| !command_contains(hook, MARKER)))
    })
}

/// Where the Flash entry belongs: `hooks.json` only when it already has foreign PreToolUse hooks.
fn target(home: &Path) -> Result<Loc> {
    let path = path_for(home, Loc::HooksJson);
    if !path.exists() {
        return Ok(Loc::Settings);
    }
    let root = read_json_object(&path)?;
    Ok(
        if groups_ref(&root, Loc::HooksJson).is_some_and(|groups| has_foreign(groups)) {
            Loc::HooksJson
        } else {
            Loc::Settings
        },
    )
}

/// Remove our entry from one file (cleaning up an emptied key); returns the path when it changed.
fn strip_file(home: &Path, loc: Loc) -> Result<Option<PathBuf>> {
    let path = path_for(home, loc);
    if !path.exists() {
        return Ok(None);
    }
    let mut root = read_json_object(&path)?;
    let changed = match groups_mut_existing(&mut root, loc) {
        Some(groups) => strip_ours(groups),
        None => false,
    };
    if !changed {
        return Ok(None);
    }
    drop_empty_key(&mut root, loc);
    write_json_object(&path, &root)?;
    Ok(Some(path))
}

fn groups_mut_existing(root: &mut Map<String, Value>, loc: Loc) -> Option<&mut Vec<Value>> {
    match loc {
        Loc::HooksJson => root.get_mut("PreToolUse"),
        Loc::Settings => root
            .get_mut("hooks")
            .and_then(Value::as_object_mut)
            .and_then(|hooks| hooks.get_mut("PreToolUse")),
    }
    .and_then(Value::as_array_mut)
}

pub(super) fn install(home: &Path, command: &str) -> Result<()> {
    let loc = target(home)?;
    let other = if loc == Loc::HooksJson {
        Loc::Settings
    } else {
        Loc::HooksJson
    };
    // Validate the file we will write before touching the other one.
    let path = path_for(home, loc);
    let mut root = if path.exists() {
        read_json_object(&path)?
    } else {
        Map::new()
    };
    let groups = groups_mut(&mut root, loc, &path)?;
    strip_ours(groups);
    groups.push(json!({
        "matcher": MATCHER,
        "hooks": [{
            "type": "command",
            "command": command,
            "timeout": TIMEOUT_SECS,
            "onFailure": "block"
        }]
    }));
    // A copy left by an earlier Flash version in the other file would be shadowed or ignored.
    strip_file(home, other)?;
    write_json_object(&path, &root)
}

pub(super) fn remove(home: &Path) -> Result<Option<PathBuf>> {
    let mut first = None;
    for loc in BOTH {
        if let Some(path) = strip_file(home, loc)? {
            first.get_or_insert(path);
        }
    }
    Ok(first)
}

pub(super) fn health(home: &Path, exe: &str) -> Health {
    let mut found: Option<(Loc, String, Value)> = None;
    let mut roots: Vec<(Loc, Map<String, Value>)> = Vec::new();
    for loc in BOTH {
        let path = path_for(home, loc);
        if !path.exists() {
            continue;
        }
        match read_json_object(&path) {
            Ok(root) => roots.push((loc, root)),
            Err(error) => return Health::Unreadable(error.to_string()),
        }
    }
    for (loc, root) in &roots {
        let hook = groups_ref(root, *loc).and_then(|groups| {
            groups.iter().find_map(|group| {
                let hook = group["hooks"]
                    .as_array()?
                    .iter()
                    .find(|hook| command_contains(hook, MARKER))?;
                Some((group["matcher"].as_str().unwrap_or(""), hook))
            })
        });
        if let Some((matcher, hook)) = hook {
            // hooks.json wins over settings.json, so look there first.
            if found.is_none() || *loc == Loc::HooksJson {
                found = Some((*loc, matcher.to_string(), hook.clone()));
            }
        }
    }
    let Some((loc, matcher, hook)) = found else {
        return Health::Missing;
    };
    if !command_contains(&hook, exe) {
        return Health::Stale;
    }
    if loc == Loc::Settings {
        let shadowed = roots.iter().any(|(l, root)| {
            *l == Loc::HooksJson
                && groups_ref(root, Loc::HooksJson).is_some_and(|groups| !groups.is_empty())
        });
        if shadowed {
            return Health::Disabled(
                "~/.factory/hooks.json defines PreToolUse and overrides the Flash hook in ~/.factory/settings.json; run `flash setup` again"
                    .to_string(),
            );
        }
    }
    for (l, root) in &roots {
        let disabled = match l {
            Loc::HooksJson => root.get("hooksDisabled"),
            Loc::Settings => root
                .get("hooks")
                .and_then(|hooks| hooks.get("hooksDisabled")),
        };
        if disabled.and_then(Value::as_bool) == Some(true) {
            let file = if *l == Loc::HooksJson {
                "hooks.json"
            } else {
                "settings.json"
            };
            return Health::Disabled(format!("hooksDisabled is true in ~/.factory/{file}"));
        }
    }
    if hook.get("onFailure").and_then(Value::as_str) != Some("block") {
        return Health::Disabled(
            "the Flash hook is not fail-closed (missing onFailure: block)".to_string(),
        );
    }
    // A matcher of everything also covers the tools.
    if matcher != MATCHER && !matches!(matcher.as_str(), "" | "*" | ".*") {
        return Health::Disabled(
            "the Flash hook does not run before every tool that changes files; run `flash setup` again"
                .to_string(),
        );
    }
    Health::Ok
}

pub(super) fn preflight(home: &Path) -> Result<()> {
    for loc in BOTH {
        let path = path_for(home, loc);
        if path.exists() {
            let _ = read_json_object(&path)?;
        }
    }
    Ok(())
}

fn command_contains(entry: &Value, needle: &str) -> bool {
    entry
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|command| command.contains(needle))
}
