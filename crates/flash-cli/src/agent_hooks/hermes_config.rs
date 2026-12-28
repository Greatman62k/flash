//! Edits to `~/.hermes/config.yaml`.
//!
//! The file is YAML with the user's comments and layout, so Flash edits it as
//! text. Every edit is then parsed and compared with the old file: apart from
//! Flash's own entries nothing may differ, or the file is not written.

use std::ops::Range;

use anyhow::{Result, bail};
use yaml_rust2::yaml::Hash;
use yaml_rust2::{Yaml, YamlLoader};

pub(super) const MARKER: &str = "# flash-agent-hook hermes";
const HOOK_MARKER: &str = "hook --agent hermes";
const NAME: &str = "flash";
const CANNOT: &str = "Flash did not change config.yaml: it cannot edit this `plugins` setting safely. \
                      Write `plugins.enabled` as a list on its own lines, then run `flash setup` again";
const CANNOT_REMOVE: &str = "Flash did not change config.yaml: it cannot remove its old entry under \
                             `hooks.pre_tool_call` safely. Delete the entry that runs \
                             `hook --agent hermes`, then run `flash setup` again";

pub(super) fn parse(text: &str) -> Result<Yaml> {
    let docs = YamlLoader::load_from_str(text)
        .map_err(|error| anyhow::anyhow!("not valid YAML; Flash did not change it: {error}"))?;
    if docs.len() > 1 {
        bail!("multiple YAML documents; Flash did not change it");
    }
    match docs.into_iter().next() {
        None | Some(Yaml::Null) => Ok(Yaml::Hash(Hash::new())),
        Some(doc @ Yaml::Hash(_)) => Ok(doc),
        Some(_) => bail!("config.yaml must be a mapping; Flash did not change it"),
    }
}

pub(super) fn listed(doc: &Yaml, list: &str) -> bool {
    doc["plugins"][list]
        .as_vec()
        .is_some_and(|names| names.iter().any(|name| name.as_str() == Some(NAME)))
}

/// The shell hook that earlier versions of Flash installed.
pub(super) fn has_shell_hook(doc: &Yaml) -> bool {
    doc["hooks"]["pre_tool_call"]
        .as_vec()
        .is_some_and(|entries| entries.iter().any(is_our_hook))
}

fn is_our_hook(entry: &Yaml) -> bool {
    entry["command"]
        .as_str()
        .is_some_and(|command| command.contains(HOOK_MARKER))
}

/// `text` with the Flash plugin enabled and the old shell hook gone.
pub(super) fn enable(text: &str) -> Result<String> {
    let old = parse(text)?;
    let mut lines = remove_shell_hook(text);
    if !listed(&old, "enabled") {
        add_name(&mut lines)?;
    }
    let new = join(&lines);
    let doc = parse(&new)?;
    if has_shell_hook(&doc) {
        bail!(CANNOT_REMOVE);
    }
    if !listed(&doc, "enabled") || without_flash(&doc) != without_flash(&old) {
        bail!(CANNOT);
    }
    Ok(new)
}

/// `text` without anything Flash added.
pub(super) fn disable(text: &str) -> Result<String> {
    let old = parse(text)?;
    let mut lines = remove_shell_hook(text);
    if listed(&old, "enabled") {
        remove_name(&mut lines);
    }
    let new = join(&lines);
    let doc = parse(&new)?;
    if has_shell_hook(&doc) {
        bail!(CANNOT_REMOVE);
    }
    if listed(&doc, "enabled") || without_flash(&doc) != without_flash(&old) {
        bail!(CANNOT);
    }
    Ok(new)
}

/// The settings that are not Flash's, with keys left empty taken out.
fn without_flash(doc: &Yaml) -> Yaml {
    let mut doc = doc.clone();
    prune(&mut doc, "plugins", "enabled", |name| {
        name.as_str() == Some(NAME)
    });
    prune(&mut doc, "hooks", "pre_tool_call", is_our_hook);
    doc
}

fn prune(doc: &mut Yaml, section: &str, list: &str, ours: impl Fn(&Yaml) -> bool) {
    let Yaml::Hash(root) = doc else { return };
    let section = Yaml::String(section.to_string());
    let list = Yaml::String(list.to_string());
    if let Some(Yaml::Hash(inner)) = root.get_mut(&section) {
        if let Some(Yaml::Array(entries)) = inner.get_mut(&list) {
            entries.retain(|entry| !ours(entry));
        }
        if inner.get(&list).is_some_and(is_empty) {
            inner.remove(&list);
        }
    }
    if root.get(&section).is_some_and(is_empty) {
        root.remove(&section);
    }
}

fn is_empty(value: &Yaml) -> bool {
    match value {
        Yaml::Null => true,
        Yaml::Array(entries) => entries.is_empty(),
        Yaml::Hash(map) => map.is_empty(),
        _ => false,
    }
}

fn join(lines: &[String]) -> String {
    let mut text = lines.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn is_content(line: &str) -> bool {
    let line = line.trim_start();
    !line.is_empty() && !line.starts_with('#')
}

/// The value written after `key:` on this line, without a comment.
fn value_of<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.trim_start().strip_prefix(key)?.strip_prefix(':')?;
    Some(rest.split(" #").next().unwrap_or(rest).trim())
}

/// Whether nothing is nested under the key at `index`.
fn is_bare(lines: &[String], index: usize) -> bool {
    let indent = indent_of(&lines[index]);
    lines[index + 1..]
        .iter()
        .find(|line| is_content(line))
        .is_none_or(|line| {
            indent_of(line) < indent
                || (indent_of(line) == indent && !line.trim_start().starts_with("- "))
        })
}

/// The `plugins:` line and the `enabled:` line under it.
fn find_enabled(lines: &[String]) -> (Option<usize>, Option<usize>) {
    let Some(plugins) = lines
        .iter()
        .position(|line| indent_of(line) == 0 && value_of(line, "plugins").is_some())
    else {
        return (None, None);
    };
    let mut children = lines
        .iter()
        .enumerate()
        .skip(plugins + 1)
        .filter(|(_, line)| is_content(line))
        .take_while(|(_, line)| indent_of(line) > 0)
        .peekable();
    let child = children.peek().map_or(2, |(_, line)| indent_of(line));
    let enabled = children
        .find(|(_, line)| indent_of(line) == child && value_of(line, "enabled").is_some())
        .map(|(index, _)| index);
    (Some(plugins), enabled)
}

fn add_name(lines: &mut Vec<String>) -> Result<()> {
    let item = |indent: usize| format!("{}- {NAME} {MARKER}", " ".repeat(indent));
    let (plugins, enabled) = find_enabled(lines);
    let Some(plugins) = plugins else {
        lines.push(format!("plugins: {MARKER}"));
        lines.push(format!("  enabled: {MARKER}"));
        lines.push(item(4));
        return Ok(());
    };
    match value_of(&lines[plugins], "plugins") {
        Some("") => {}
        Some("{}") => lines[plugins] = "plugins:".to_string(),
        _ => bail!(CANNOT),
    }
    let Some(enabled) = enabled else {
        let child = lines[plugins + 1..]
            .iter()
            .find(|line| is_content(line))
            .map(|line| indent_of(line))
            .filter(|indent| *indent > 0)
            .unwrap_or(2);
        let key = format!("{}enabled: {MARKER}", " ".repeat(child));
        lines.splice(plugins + 1..plugins + 1, [key, item(child + 2)]);
        return Ok(());
    };
    let indent = indent_of(&lines[enabled]);
    match value_of(&lines[enabled], "enabled") {
        Some("") => {}
        Some("[]") => lines[enabled] = lines[enabled].replacen("[]", "", 1).trim_end().to_string(),
        Some(flow) if flow.starts_with('[') => {
            lines[enabled] = lines[enabled].replacen('[', &format!("[{NAME}, "), 1);
            return Ok(());
        }
        _ => bail!(CANNOT),
    }
    let existing = lines[enabled + 1..]
        .iter()
        .find(|line| is_content(line))
        .filter(|line| line.trim_start().starts_with("- ") && indent_of(line) >= indent)
        .map(|line| indent_of(line));
    lines.insert(enabled + 1, item(existing.unwrap_or(indent + 2)));
    Ok(())
}

fn remove_name(lines: &mut Vec<String>) {
    let (Some(plugins), Some(enabled)) = find_enabled(lines) else {
        return;
    };
    let is_name = |text: &str| text.trim().trim_matches(['"', '\'']) == NAME;
    let value = value_of(&lines[enabled], "enabled")
        .unwrap_or_default()
        .to_string();
    if let Some(flow) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
        let kept: Vec<&str> = flow
            .split(',')
            .map(str::trim)
            .filter(|n| !is_name(n))
            .collect();
        lines[enabled] = lines[enabled].replacen(&value, &format!("[{}]", kept.join(", ")), 1);
        return;
    }
    let indent = indent_of(&lines[enabled]);
    let mut index = enabled + 1;
    let mut others = false;
    while index < lines.len() {
        let line = &lines[index];
        if !is_content(line) {
            index += 1;
            continue;
        }
        let Some(name) = line.trim_start().strip_prefix("- ") else {
            break;
        };
        if indent_of(line) < indent {
            break;
        }
        if is_name(name.split(" #").next().unwrap_or(name)) {
            lines.remove(index);
        } else {
            others = true;
            index += 1;
        }
    }
    if others {
        return;
    }
    if lines[enabled].contains(MARKER) {
        lines.remove(enabled);
        if lines[plugins].contains(MARKER) && is_bare(lines, plugins) {
            lines.remove(plugins);
        }
    } else {
        lines[enabled] = lines[enabled].replacen("enabled:", "enabled: []", 1);
    }
}

/// The lines of `text` without the shell hook Flash wrote. Entries are told
/// apart by what they run, not by their layout: earlier versions wrote
/// different keys, and Hermes rewrites the file without comments.
fn remove_shell_hook(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = text.lines().map(ToOwned::to_owned).collect();
    let mut removed = false;
    while let Some(entry) = find_shell_hook(&lines) {
        lines.drain(entry);
        removed = true;
    }
    let before = lines.len();
    lines.retain(|line| line.trim() != MARKER);
    if removed || lines.len() != before {
        for key in ["pre_tool_call", "hooks"] {
            if let Some(index) = lines
                .iter()
                .position(|line| value_of(line, key) == Some(""))
                && is_bare(&lines, index)
            {
                lines.remove(index);
            }
        }
    }
    lines
}

/// The lines of the first entry under `hooks.pre_tool_call` that is Flash's.
fn find_shell_hook(lines: &[String]) -> Option<Range<usize>> {
    let hooks = lines
        .iter()
        .position(|line| indent_of(line) == 0 && value_of(line, "hooks") == Some(""))?;
    let key = (hooks + 1..lines.len())
        .take_while(|&index| !is_content(&lines[index]) || indent_of(&lines[index]) > 0)
        .find(|&index| value_of(&lines[index], "pre_tool_call") == Some(""))?;
    let mut start = (key + 1..lines.len()).find(|&index| is_content(&lines[index]))?;
    let indent = indent_of(&lines[start]);
    while start < lines.len()
        && indent_of(&lines[start]) == indent
        && lines[start].trim_start().starts_with('-')
    {
        // `next` is the following entry; `end` leaves its comments to it.
        let (mut next, mut end) = (start + 1, start + 1);
        while next < lines.len() && (!is_content(&lines[next]) || indent_of(&lines[next]) > indent)
        {
            if is_content(&lines[next]) {
                end = next + 1;
            }
            next += 1;
        }
        if is_our_item(&lines[start..end], indent) {
            return Some(start..end);
        }
        start = next;
    }
    None
}

/// Whether these lines, one entry of a list, are Flash's hook.
fn is_our_item(lines: &[String], indent: usize) -> bool {
    let item: Vec<&str> = lines
        .iter()
        .map(|line| line.get(indent..).unwrap_or_default())
        .collect();
    YamlLoader::load_from_str(&item.join("\n"))
        .is_ok_and(|docs| docs.first().is_some_and(|doc| is_our_hook(&doc[0])))
}
