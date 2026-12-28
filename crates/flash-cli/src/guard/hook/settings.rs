//! An edit tool's change to a settings file that also holds Flash's hook.
//!
//! The call gives the exact new text, so the result can be compared with the
//! file as it stands. The edit runs only if everything about hooks is the same
//! afterwards. A shell line gives no such text and stays refused.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use yaml_rust2::{Yaml, YamlLoader};

use super::patch::real_path;
use crate::agent_hooks::{Format, settings_files};

/// Whether `written`, an edit tool's call, changes only the one settings file
/// in `targets` and leaves Flash's hook in it working. Anything that cannot be
/// told for certain is `false`.
pub(super) fn keeps_hook(targets: &[PathBuf], written: &str, user_home: &Path) -> bool {
    let [target] = targets else {
        return false;
    };
    let Some((_, format)) = settings_files(user_home)
        .into_iter()
        .find(|(file, _)| real_path(file) == *target)
    else {
        return false;
    };
    let Ok(old) = fs::read_to_string(target) else {
        return false;
    };
    let Some(new) = result_of(written, &old) else {
        return false;
    };
    match format {
        Format::Json => same_json(&old, &new),
        Format::Yaml => same_yaml(&old, &new),
    }
}

/// The text of the file after the call, for the edit tools Flash knows.
fn result_of(written: &str, old: &str) -> Option<String> {
    let call: Value = serde_json::from_str(written).ok()?;
    let input = call.get("tool_input")?;
    match call.get("tool_name")?.as_str()? {
        "Write" | "write_file" | "Create" => Some(input.get("content")?.as_str()?.to_string()),
        "Edit" | "edit" | "replace" | "StrReplace" => replaced(old, input),
        "patch" if input.get("mode").is_none_or(|mode| mode == "replace") => replaced(old, input),
        "MultiEdit" => input
            .get("edits")?
            .as_array()?
            .iter()
            .try_fold(old.to_string(), |text, edit| replaced(&text, edit)),
        _ => None,
    }
}

/// One exact replacement. The agents' tools also match loosely; a loose match
/// could land anywhere, so it is not guessed at.
fn replaced(text: &str, edit: &Value) -> Option<String> {
    let text_of = |keys: [&str; 2]| keys.iter().find_map(|key| edit.get(key)?.as_str());
    let from = text_of(["old_string", "old_str"])?;
    let to = text_of(["new_string", "new_str"])?;
    // Some tools take the line break too when the new text is empty.
    if from.is_empty() || to.is_empty() {
        return None;
    }
    let all = ["replace_all", "allow_multiple", "change_all"]
        .iter()
        .any(|key| edit.get(key).and_then(Value::as_bool) == Some(true));
    match text.matches(from).count() {
        0 => None,
        1 => Some(text.replacen(from, to, 1)),
        _ => all.then(|| text.replace(from, to)),
    }
}

/// Both are JSON objects with the same hook settings. A file that stops being
/// JSON is ignored by the agent, hooks and all.
fn same_json(old: &str, new: &str) -> bool {
    let object = |text| {
        serde_json::from_str::<Value>(text)
            .ok()
            .filter(Value::is_object)
    };
    let (Some(old), Some(new)) = (object(old), object(new)) else {
        return false;
    };
    hook_settings(&old) == hook_settings(&new)
}

/// Every value kept under a key that says "hook", and `env`, which can move
/// where the hook looks for Flash. Keyed by where it is.
fn hook_settings(settings: &Value) -> BTreeMap<String, &Value> {
    let mut found = BTreeMap::new();
    let mut open = vec![(String::new(), settings)];
    while let Some((at, value)) = open.pop() {
        match value {
            Value::Object(map) => {
                for (key, value) in map {
                    let at = format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"));
                    if key == "env" || key.to_ascii_lowercase().contains("hook") {
                        found.insert(at, value);
                    } else {
                        open.push((at, value));
                    }
                }
            }
            Value::Array(items) => {
                open.extend(
                    items
                        .iter()
                        .enumerate()
                        .map(|(index, value)| (format!("{at}/{index}"), value)),
                );
            }
            _ => {}
        }
    }
    found
}

/// Both are one YAML mapping with the same `plugins`, `env` and hook settings.
fn same_yaml(old: &str, new: &str) -> bool {
    let (Some(old), Some(new)) = (hermes_settings(old), hermes_settings(new)) else {
        return false;
    };
    old == new
}

fn hermes_settings(text: &str) -> Option<Vec<(String, Yaml)>> {
    let mut docs = YamlLoader::load_from_str(text).ok()?;
    if docs.len() != 1 {
        return None;
    }
    let Yaml::Hash(map) = docs.pop()? else {
        return None;
    };
    let mut kept: Vec<(String, Yaml)> = map
        .into_iter()
        .filter_map(|(key, value)| {
            let key = key.as_str()?.to_string();
            let about_hooks = key == "plugins" || key == "env" || key.contains("hook");
            about_hooks.then_some((key, value))
        })
        .collect();
    kept.sort_by(|a, b| a.0.cmp(&b.0));
    Some(kept)
}
