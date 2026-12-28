//! Kiro, both formats.
//!
//! V3 reads `~/.kiro/hooks/`. The V2 engine reads hooks only from the agent in
//! use, so each JSON agent in `~/.kiro/agents/` gets one too. The built-in
//! default agent has no file (see `kiro_own`), and a project's agents get the
//! hook from `flash on`. `flash doctor` reports what is still bare.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::{Map, Value, json};

use super::adapters::Health;
use super::config::{TIMEOUT_SECS, read_json_object, write_json_object};
use super::files::{self, KIRO_MARKER, command_contains, kiro_command_contains};
use super::{kiro_default, kiro_own};
use crate::setup::shell_quote_path;

const EVENT: &str = "preToolUse";

fn agent_files(home: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(home.join(".kiro/agents"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json") && path.is_file())
        .collect();
    found.sort();
    found
}

/// The agent, unless it cannot take a 2.x hook: it is unreadable, or its hooks
/// are in V3's array form.
fn read_agent(path: &Path) -> Option<Map<String, Value>> {
    let root = read_json_object(path)
        .ok()
        .filter(|root| !root.is_empty())?;
    match root.get("hooks") {
        None => Some(root),
        Some(Value::Object(hooks)) => hooks.get(EVENT).is_none_or(Value::is_array).then_some(root),
        Some(_) => None,
    }
}

fn ours(root: &Map<String, Value>) -> Option<&Value> {
    files::find_entry(root, EVENT, KIRO_MARKER)
}

/// Point Flash's hook in an agent Kiro has rewritten at `command`, leaving one
/// entry. An agent without the hook gets none: the V3 hook file serves it.
fn refresh_rewritten(path: &Path, command: &str) -> Result<bool> {
    let Ok(mut root) = read_json_object(path) else {
        return Ok(false);
    };
    let Some(Value::Array(entries)) = root.get_mut("hooks") else {
        return Ok(false);
    };
    let flash = |entry: &Value| kiro_command_contains(entry, KIRO_MARKER);
    let Some(first) = entries.iter().position(flash) else {
        return Ok(false);
    };
    let Some(mut entry) = entries.get(first).and_then(Value::as_object).cloned() else {
        return Ok(false);
    };
    entry.insert("trigger".to_string(), json!(EVENT));
    entry.insert("matcher".to_string(), json!("*"));
    entry.insert("timeout".to_string(), json!(TIMEOUT_SECS));
    entry.insert(
        "action".to_string(),
        json!({"type": "command", "command": command}),
    );
    entry.remove("enabled");
    let before = entries.clone();
    entries.retain(|entry| !flash(entry));
    entries.insert(first, Value::Object(entry));
    // Kiro keeps a fingerprint of these files, so write only for a change.
    let changed = *entries != before;
    if changed {
        write_json_object(path, &root)?;
    }
    Ok(changed)
}

pub(super) fn install(home: &Path, command: &str) -> Result<()> {
    files::install_kiro_v3(home, command)?;
    kiro_own::install(home)?;
    for path in agent_files(home) {
        hook_agent(&path, command)?;
    }
    Ok(())
}

/// Give one agent Flash's hook, or point the one it has at `command`. True if
/// the file changed.
fn hook_agent(path: &Path, command: &str) -> Result<bool> {
    let Some(mut root) = read_agent(path) else {
        return refresh_rewritten(path, command);
    };
    let before = root.clone();
    let hooks = root.entry("hooks").or_insert_with(|| json!({}));
    let Some(hooks) = hooks.as_object_mut() else {
        return Ok(false);
    };
    let entries = hooks.entry(EVENT).or_insert_with(|| json!([]));
    let Some(entries) = entries.as_array_mut() else {
        return Ok(false);
    };
    entries.retain(|entry| !command_contains(entry, KIRO_MARKER));
    entries.push(json!({
        "matcher": "*",
        "command": command,
        "timeout_ms": TIMEOUT_SECS * 1000
    }));
    // Kiro keeps a fingerprint of these files, so write only for a change.
    if root == before {
        return Ok(false);
    }
    write_json_object(path, &root)?;
    Ok(true)
}

/// A project's agent files. They usually come with a repository, so a link that
/// could lead Flash to write somewhere else is passed over.
fn project_files(workspace: &Path) -> Vec<PathBuf> {
    let linked = |path: &Path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink());
    if linked(&workspace.join(".kiro")) || linked(&workspace.join(".kiro/agents")) {
        return Vec::new();
    }
    let mut files = agent_files(workspace);
    files.retain(|path| !linked(path));
    files
}

/// The hook as a committed file carries it: nothing happens where this Flash is
/// not installed, such as on a teammate's machine.
fn project_command(exe: &Path) -> Result<String> {
    let quoted = shell_quote_path(exe)?;
    Ok(format!("[ ! -x {quoted} ] || {quoted} hook --agent kiro"))
}

/// Hook the agents in `workspace`. Returns the files changed.
pub(super) fn install_project(workspace: &Path, exe: &Path) -> Result<Vec<PathBuf>> {
    let command = project_command(exe)?;
    let mut changed = Vec::new();
    for path in project_files(workspace) {
        if hook_agent(&path, &command)? {
            changed.push(path);
        }
    }
    Ok(changed)
}

fn strip_file(path: &Path) -> Result<bool> {
    // Like `install`, leave a file that cannot be read as it is.
    let Ok(mut root) = read_json_object(path) else {
        return Ok(false);
    };
    let changed = strip(&mut root);
    if changed {
        write_json_object(path, &root)?;
    }
    Ok(changed)
}

/// Take Flash's hook out of the agents in `workspace`.
pub(super) fn remove_project(workspace: &Path) -> Result<Vec<PathBuf>> {
    let mut changed = Vec::new();
    for path in project_files(workspace) {
        if strip_file(&path)? {
            changed.push(path);
        }
    }
    Ok(changed)
}

/// Take Flash's entries out of an agent's hooks, in either form. False if it
/// had none.
fn strip(root: &mut Map<String, Value>) -> bool {
    match root.get_mut("hooks") {
        // The list Kiro 3 rewrites an agent into.
        Some(Value::Array(entries)) => {
            let before = entries.len();
            entries.retain(|entry| !kiro_command_contains(entry, KIRO_MARKER));
            let changed = entries.len() < before;
            if changed && entries.is_empty() {
                root.remove("hooks");
            }
            changed
        }
        Some(Value::Object(hooks)) => {
            let Some(entries) = hooks.get_mut(EVENT).and_then(Value::as_array_mut) else {
                return false;
            };
            let before = entries.len();
            entries.retain(|entry| !command_contains(entry, KIRO_MARKER));
            let changed = entries.len() < before;
            if changed && entries.is_empty() {
                hooks.remove(EVENT);
                if hooks.is_empty() {
                    root.remove("hooks");
                }
            }
            changed
        }
        _ => false,
    }
}

pub(super) fn remove(home: &Path) -> Result<Option<PathBuf>> {
    let mut removed = files::remove_kiro_v3(home)?;
    // Before the hooks come out, so that an unchanged agent is recognised.
    if let Some(path) = kiro_own::remove(home)? {
        removed.get_or_insert(path);
    }
    for path in agent_files(home) {
        if strip_file(&path)? {
            removed.get_or_insert(path);
        }
    }
    Ok(removed)
}

/// Whether V2 would run this agent's Flash hook, in either form Kiro writes.
fn hooked(root: &Map<String, Value>, exe: &str) -> bool {
    let current =
        |entry: &Value| command_contains(entry, KIRO_MARKER) && command_contains(entry, exe);
    let Some(Value::Array(rewritten)) = root.get("hooks") else {
        return ours(root).is_some_and(|entry| {
            current(entry)
                && entry.get("matcher").and_then(Value::as_str) == Some("*")
                && entry.get("timeout_ms").and_then(Value::as_u64).is_some()
        });
    };
    rewritten.iter().any(|entry| {
        entry
            .get("trigger")
            .and_then(Value::as_str)
            .is_some_and(|trigger| trigger.eq_ignore_ascii_case(EVENT))
            && entry.get("matcher").is_none_or(|matcher| matcher == "*")
            && entry.get("enabled") != Some(&Value::Bool(false))
            && entry.get("action").is_some_and(current)
    })
}

/// Whether the agent's hook runs a Flash binary other than `exe`.
fn stale(root: &Map<String, Value>, exe: &str) -> bool {
    match root.get("hooks") {
        Some(Value::Array(entries)) => entries.iter().any(|entry| {
            kiro_command_contains(entry, KIRO_MARKER) && !kiro_command_contains(entry, exe)
        }),
        _ => ours(root).is_some_and(|entry| !command_contains(entry, exe)),
    }
}

/// The global agents with no working hook, or `None` if one points to another
/// Flash binary that `flash setup` would replace.
fn bare_agents(home: &Path, exe: &str, on_v2: bool) -> Option<Vec<String>> {
    let mut bare = Vec::new();
    for path in agent_files(home) {
        let root = read_json_object(&path).ok();
        if root.as_ref().is_some_and(|root| stale(root, exe)) {
            return None;
        }
        // V3's array form is served by the V3 hook file.
        let v3_only = !on_v2
            && root
                .as_ref()
                .is_some_and(|root| root.get("hooks").is_some_and(Value::is_array));
        if !v3_only && !root.is_some_and(|root| hooked(&root, exe)) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            bare.push(format!("~/.kiro/agents/{name}"));
        }
    }
    Some(bare)
}

/// What a V2 run would start without: the default agent, and a project's agents.
fn v2_gaps(
    home: &Path,
    project: Option<&Path>,
    exe: &str,
    global: &Map<String, Value>,
) -> Result<Vec<String>> {
    let mut bare = Vec::new();
    let mut files = agent_files(home);
    let local = project.map(agent_files).unwrap_or_default();
    files.extend(local.iter().cloned());
    bare.extend(kiro_default::default_without_file(global, &files));
    if let Some(project) = project {
        let settings = kiro_default::settings(project)?;
        if settings.contains_key("chat.defaultAgent") {
            bare.extend(kiro_default::default_without_file(&settings, &files));
        }
    }
    bare.dedup();
    for path in local {
        if !read_json_object(&path).is_ok_and(|root| hooked(&root, exe)) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            bare.push(format!(
                ".kiro/agents/{name} (run `flash on` in that project)"
            ));
        }
    }
    Ok(bare)
}

fn agent_health(home: &Path, project: Option<&Path>, exe: &str) -> Result<Health> {
    let global = kiro_default::settings(home)?;
    let fix = kiro_default::v3_fix(&global);
    let Some(mut bare) = bare_agents(home, exe, fix.is_some()) else {
        return Ok(Health::Stale);
    };
    let Some(fix) = fix else {
        return Ok(if bare.is_empty() {
            Health::Ok
        } else {
            Health::Gap(format!(
                "Kiro CLI's V2 engine (`--v2`) runs no Flash hook for: {}; run `flash setup` again, or check the files are valid",
                bare.join(", ")
            ))
        });
    };
    bare.extend(v2_gaps(home, project, exe, &global)?);
    if bare.is_empty() {
        return Ok(Health::Ok);
    }
    Ok(Health::Gap(format!(
        "Kiro's V2 engine (CLI 2.x, `--v2`, and `--no-interactive` runs on 3.x) runs no Flash hook for: {}. On Kiro CLI 3, `{fix}` moves runs to V3. To stay on V2, run `flash setup`, which hooks the default agent unless you chose one with no JSON file Flash can add to",
        bare.join(", ")
    )))
}

pub(super) fn health(home: &Path, exe: &str) -> Health {
    let v3 = files::health_kiro_v3(home, exe);
    if !matches!(v3, Health::Ok) {
        return v3;
    }
    let project = std::env::current_dir()
        .ok()
        .and_then(|cwd| kiro_default::project_root(home, &cwd));
    agent_health(home, project.as_deref(), exe)
        .unwrap_or_else(|error| Health::Unreadable(format!("{error:#}")))
}
