//! Hermes shell hook (`~/.hermes/config.yaml`).
//!
//! The config is YAML and may contain comments and user formatting, so Flash
//! edits it as text but validates the whole file with a YAML parser before
//! and after the edit. An invalid YAML file is never rewritten.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::Value as JsonValue;
use yaml_rust2::{Yaml, YamlLoader};

use super::adapters::Health;
use super::config::{read_json_object, write_config_atomic};

const MARKER: &str = "# flash-agent-hook hermes";
const HOOK_MARKER: &str = "hook --agent hermes";

fn config_path(home: &Path) -> PathBuf {
    home.join(".hermes/config.yaml")
}

fn parse_document(text: &str) -> Result<Option<Yaml>> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let docs = YamlLoader::load_from_str(text)
        .map_err(|error| anyhow::anyhow!("not valid YAML; Flash did not change it: {error}"))?;
    if docs.len() > 1 {
        bail!("multiple YAML documents; Flash did not change it");
    }
    let doc = docs.into_iter().next();
    if let Some(doc) = &doc
        && !matches!(doc, Yaml::Hash(_) | Yaml::Null)
    {
        bail!("config.yaml must be a mapping; Flash did not change it");
    }
    Ok(doc)
}

fn get<'a>(yaml: &'a Yaml, key: &str) -> Option<&'a Yaml> {
    yaml.as_hash()?.get(&Yaml::String(key.to_string()))
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn remove_block(text: &str) -> (String, bool) {
    let lines: Vec<&str> = text.lines().collect();
    let mut kept = Vec::new();
    let mut removed = false;
    let mut index = 0;
    while index < lines.len() {
        if lines[index].trim() == MARKER {
            let indent = indent_of(lines[index]);
            removed = true;
            index += 1;
            if index < lines.len()
                && indent_of(lines[index]) == indent
                && lines[index].trim_start().starts_with("- matcher:")
            {
                index += 1;
                while index < lines.len() && indent_of(lines[index]) > indent {
                    index += 1;
                }
            }
            continue;
        }
        kept.push(lines[index]);
        index += 1;
    }
    let mut out = kept.join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    (out, removed)
}

fn block_lines(indent: usize, command: &str) -> Vec<String> {
    let pad = " ".repeat(indent);
    let cont = " ".repeat(indent + 2);
    let quoted = serde_json::to_string(command).expect("quote hook command");
    vec![
        format!("{pad}{MARKER}"),
        format!("{pad}- matcher: \"terminal\""),
        format!("{cont}command: {quoted}"),
        format!("{cont}timeout: 30"),
        format!("{cont}fail_closed: true"),
    ]
}

fn insert_block(text: &str, command: &str) -> Result<String> {
    let mut lines: Vec<String> = text.lines().map(ToOwned::to_owned).collect();
    let hooks_line = lines
        .iter()
        .position(|line| indent_of(line) == 0 && line.trim_start().starts_with("hooks:"));
    let Some(hooks_index) = hooks_line else {
        lines.push("hooks:".to_string());
        lines.push("  pre_tool_call:".to_string());
        lines.extend(block_lines(4, command));
        let mut out = lines.join("\n");
        out.push('\n');
        parse_document(&out)?;
        return Ok(out);
    };
    let hooks_end = lines
        .iter()
        .enumerate()
        .skip(hooks_index + 1)
        .find(|(_, line)| {
            let trimmed = line.trim();
            !trimmed.is_empty() && !trimmed.starts_with('#') && indent_of(line) == 0
        })
        .map(|(index, _)| index)
        .unwrap_or(lines.len());
    let pre_index = (hooks_index + 1..hooks_end).find(|&index| {
        let trimmed = lines[index].trim_start();
        indent_of(&lines[index]) > 0 && trimmed.starts_with("pre_tool_call:")
    });
    match pre_index {
        None => {
            let mut new_block = vec!["  pre_tool_call:".to_string()];
            new_block.extend(block_lines(4, command));
            lines.splice(hooks_end..hooks_end, new_block);
        }
        Some(pre_index) => {
            let pre_indent = indent_of(&lines[pre_index]);
            let pre_end = lines
                .iter()
                .enumerate()
                .skip(pre_index + 1)
                .take_while(|(index, _)| *index < hooks_end)
                .find(|(_, line)| {
                    let trimmed = line.trim();
                    !trimmed.is_empty()
                        && !trimmed.starts_with('#')
                        && indent_of(line) <= pre_indent
                })
                .map(|(index, _)| index)
                .unwrap_or(hooks_end);
            let block = block_lines(pre_indent + 2, command);
            lines.splice(pre_end..pre_end, block);
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    parse_document(&out)?;
    Ok(out)
}

pub(super) fn install(home: &Path, command: &str) -> Result<()> {
    let path = config_path(home);
    let existing = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    parse_document(&existing)?;
    let (text, _) = remove_block(&existing);
    let text = insert_block(&text, command)?;
    write_config_atomic(&path, text.as_bytes())
}

pub(super) fn remove(home: &Path) -> Result<Option<PathBuf>> {
    let path = config_path(home);
    let existing = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    parse_document(&existing)?;
    let (text, removed) = remove_block(&existing);
    if !removed {
        return Ok(None);
    }
    parse_document(&text)?;
    write_config_atomic(&path, text.as_bytes())?;
    Ok(Some(path))
}

fn hook_entry(doc: &Yaml) -> Option<(&str, bool)> {
    let hooks = get(doc, "hooks")?;
    let entries = get(hooks, "pre_tool_call")?.as_vec()?;
    for entry in entries {
        let command = get(entry, "command")?.as_str()?;
        if command.contains(HOOK_MARKER) {
            let fail_closed = get(entry, "fail_closed")
                .or_else(|| get(entry, "failClosed"))
                .and_then(Yaml::as_bool)
                .unwrap_or(false);
            return Some((command, fail_closed));
        }
    }
    None
}

fn approved(home: &Path, command: &str, doc: &Yaml) -> bool {
    if get(doc, "hooks_auto_accept").and_then(Yaml::as_bool) == Some(true) {
        return true;
    }
    let allowlist = home.join(".hermes/shell-hooks-allowlist.json");
    let Ok(root) = read_json_object(&allowlist) else {
        return false;
    };
    root.get("approvals")
        .and_then(JsonValue::as_array)
        .is_some_and(|approvals| {
            approvals.iter().any(|entry| {
                entry.get("event").and_then(JsonValue::as_str) == Some("pre_tool_call")
                    && entry.get("command").and_then(JsonValue::as_str) == Some(command)
            })
        })
}

pub(super) fn health(home: &Path, exe: &str) -> Health {
    let path = config_path(home);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Health::Missing,
        Err(error) => return Health::Unreadable(error.to_string()),
    };
    let doc = match parse_document(&text) {
        Ok(Some(doc)) => doc,
        Ok(None) => return Health::Missing,
        Err(error) => return Health::Unreadable(error.to_string()),
    };
    let Some((command, fail_closed)) = hook_entry(&doc) else {
        return Health::Missing;
    };
    if !command.contains(exe) {
        return Health::Stale;
    }
    if !fail_closed {
        return Health::Disabled(
            "the Flash hook is not fail-closed (missing fail_closed: true)".to_string(),
        );
    }
    if !approved(home, command, &doc) {
        return Health::Disabled(
            "Hermes has not approved the Flash hook yet; run Hermes once and approve it, or set hooks_auto_accept: true"
                .to_string(),
        );
    }
    Health::Ok
}

pub(super) fn preflight(home: &Path) -> Result<()> {
    let path = config_path(home);
    if path.exists() {
        let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        parse_document(&text)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_our_block() {
        let text = "hooks:\n  pre_tool_call:\n    # flash-agent-hook hermes\n    - matcher: \"terminal\"\n      command: \"'/bin/flash' hook --agent hermes\"\n      timeout: 30\n      fail_closed: true\n";
        let doc = parse_document(text).expect("parse").expect("doc");
        let (command, fail_closed) = hook_entry(&doc).expect("entry");
        assert!(command.contains("hook --agent hermes"));
        assert!(fail_closed);
    }
}
