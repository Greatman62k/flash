//! Agent config file merging and atomic writes.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};

use super::Agent;
use super::adapters::Health;
use crate::setup::shell_quote_path;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Seconds an agent waits for the hook. A first snapshot of a large project can
/// take minutes, and most agents run the command anyway once they give up.
pub(super) const TIMEOUT_SECS: u64 = 600;
/// Codex keeps its earlier limit: see `codex_spec`.
pub(super) const CODEX_TIMEOUT_SECS: u64 = 300;
/// The limit in `hermes_plugin.py`.
pub(super) const HERMES_TIMEOUT_SECS: u64 = 300;

pub(super) struct NestedSpec {
    pub(super) path: PathBuf,
    pub(super) event: &'static str,
    pub(super) matcher: &'static str,
    pub(super) timeout: u64,
    /// Ask the agent to stop the command when the hook fails or times out.
    pub(super) block_on_failure: bool,
    pub(super) name: Option<&'static str>,
    pub(super) marker: &'static str,
    pub(super) disabled: fn(&Map<String, Value>) -> Option<String>,
}

pub(super) fn hook_command(current_exe: &Path, agent: Agent) -> Result<String> {
    let quoted = shell_quote_path(current_exe)?;
    Ok(format!("{quoted} hook --agent {}", agent.id()))
}

pub(super) fn claude_spec(home: &Path) -> NestedSpec {
    NestedSpec {
        path: home.join(".claude/settings.json"),
        event: "PreToolUse",
        matcher: "Bash|Edit|Write|MultiEdit|NotebookEdit",
        timeout: TIMEOUT_SECS,
        block_on_failure: true,
        name: None,
        marker: "hook --agent claude",
        disabled: |_| None,
    }
}

pub(super) fn codex_spec(home: &Path) -> NestedSpec {
    NestedSpec {
        path: home.join(".codex/hooks.json"),
        event: "PreToolUse",
        matcher: ".*",
        // Do not change this entry lightly: Codex skips a changed hook until
        // the user trusts it again. It has no setting to block on failure.
        timeout: CODEX_TIMEOUT_SECS,
        block_on_failure: false,
        name: None,
        marker: "hook --agent codex",
        disabled: |_| None,
    }
}

pub(super) fn gemini_spec(home: &Path) -> NestedSpec {
    NestedSpec {
        path: home.join(".gemini/settings.json"),
        event: "BeforeTool",
        matcher: "run_shell_command|write_file|replace",
        timeout: TIMEOUT_SECS * 1000,
        block_on_failure: false,
        name: Some("flash-guard"),
        marker: "hook --agent gemini",
        disabled: gemini_disabled,
    }
}

pub(super) fn qwen_spec(home: &Path) -> NestedSpec {
    NestedSpec {
        path: home.join(".qwen/settings.json"),
        event: "PreToolUse",
        matcher: "^(run_shell_command|monitor|write_file|edit|notebook_edit)$",
        timeout: TIMEOUT_SECS * 1000,
        block_on_failure: false,
        name: Some("flash-guard"),
        marker: "hook --agent qwen",
        disabled: qwen_disabled,
    }
}

pub(super) fn install_nested(spec: &NestedSpec, command: &str) -> Result<()> {
    let mut root = read_json_object(&spec.path)?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    let hooks = hooks.as_object_mut().with_context(|| {
        format!(
            "{}: hooks must be an object; Flash did not change it",
            spec.path.display()
        )
    })?;
    let groups = hooks
        .entry(spec.event)
        .or_insert_with(|| Value::Array(Vec::new()));
    let groups = groups.as_array_mut().with_context(|| {
        format!(
            "{}: hooks.{} must be an array; Flash did not change it",
            spec.path.display(),
            spec.event
        )
    })?;
    remove_marker_groups(groups, spec.marker);
    let mut hook = json!({
        "type": "command",
        "command": command,
        "timeout": spec.timeout
    });
    if spec.block_on_failure {
        hook["onFailure"] = Value::String("block".to_string());
    }
    if let Some(name) = spec.name {
        hook["name"] = Value::String(name.to_string());
    }
    groups.push(json!({
        "matcher": spec.matcher,
        "hooks": [hook]
    }));
    write_json_object(&spec.path, &root)
}

pub(super) fn remove_nested(spec: &NestedSpec) -> Result<Option<PathBuf>> {
    if !spec.path.exists() {
        return Ok(None);
    }
    let mut root = read_json_object(&spec.path)?;
    let Some(groups) = root
        .get_mut("hooks")
        .and_then(Value::as_object_mut)
        .and_then(|hooks| hooks.get_mut(spec.event))
        .and_then(Value::as_array_mut)
    else {
        return Ok(None);
    };
    let before = groups.len();
    let hooks_before: usize = groups
        .iter()
        .map(|group| group["hooks"].as_array().map_or(0, Vec::len))
        .sum();
    remove_marker_groups(groups, spec.marker);
    let hooks_after: usize = groups
        .iter()
        .map(|group| group["hooks"].as_array().map_or(0, Vec::len))
        .sum();
    if groups.len() == before && hooks_after == hooks_before {
        return Ok(None);
    }
    write_json_object(&spec.path, &root)?;
    Ok(Some(spec.path.clone()))
}

pub(super) fn health_nested(spec: &NestedSpec, exe: &str) -> Health {
    let root = match read_json_object(&spec.path) {
        Ok(root) => root,
        Err(error) => return Health::Unreadable(error.to_string()),
    };
    let Some((matcher, hook)) = find_marker_hook(&root, spec.event, spec.marker) else {
        return Health::Missing;
    };
    if !hook
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|command| command.contains(exe))
    {
        return Health::Stale;
    }
    if let Some(reason) = (spec.disabled)(&root) {
        return Health::Disabled(reason);
    }
    // A matcher of everything also covers the tools.
    if matcher != spec.matcher && !matches!(matcher, "" | "*" | ".*") {
        return Health::Outdated("its matcher misses tools that change files");
    }
    if spec.block_on_failure && hook.get("onFailure").and_then(Value::as_str) != Some("block") {
        return Health::Outdated("a failed or slow hook lets the command run");
    }
    if hook
        .get("timeout")
        .and_then(Value::as_u64)
        .is_none_or(|timeout| timeout < spec.timeout)
    {
        return Health::Outdated("its timeout is too short");
    }
    Health::Ok
}

pub(super) fn preflight_json(path: &Path) -> Result<()> {
    if path.exists() {
        let _ = read_json_object(path)?;
    }
    Ok(())
}

/// Flash's hook and the matcher of the group that holds it.
fn find_marker_hook<'a>(
    root: &'a Map<String, Value>,
    event: &str,
    marker: &str,
) -> Option<(&'a str, &'a Value)> {
    let groups = root.get("hooks")?.get(event)?.as_array()?;
    groups.iter().find_map(|group| {
        let hook = group["hooks"].as_array()?.iter().find(|hook| {
            hook.get("command")
                .and_then(Value::as_str)
                .is_some_and(|command| command.contains(marker))
        })?;
        Some((group["matcher"].as_str().unwrap_or(""), hook))
    })
}

fn gemini_disabled(root: &Map<String, Value>) -> Option<String> {
    if let Some(config) = root.get("hooksConfig") {
        if config.get("enabled").and_then(Value::as_bool) == Some(false) {
            return Some("hooksConfig.enabled is false".to_string());
        }
        let disabled = config
            .get("disabled")
            .and_then(Value::as_array)
            .is_some_and(|names| names.iter().any(|name| name == "flash-guard"));
        if disabled {
            return Some("flash-guard is listed in hooksConfig.disabled".to_string());
        }
    }
    hook_disabled(root, "BeforeTool", "hook --agent gemini")
}

fn qwen_disabled(root: &Map<String, Value>) -> Option<String> {
    if root.get("disableAllHooks").and_then(Value::as_bool) == Some(true) {
        return Some("disableAllHooks is true".to_string());
    }
    let disabled = root
        .get("hooks")
        .and_then(Value::as_object)
        .and_then(|hooks| hooks.get("disabled"))
        .and_then(Value::as_array)
        .is_some_and(|names| names.iter().any(|name| name == "flash-guard"));
    if disabled {
        return Some("flash-guard is listed in hooks.disabled".to_string());
    }
    hook_disabled(root, "PreToolUse", "hook --agent qwen")
}

fn hook_disabled(root: &Map<String, Value>, event: &str, marker: &str) -> Option<String> {
    let (_, hook) = find_marker_hook(root, event, marker)?;
    if hook.get("enabled").and_then(Value::as_bool) == Some(false) {
        return Some("the flash-guard hook has enabled = false".to_string());
    }
    None
}

pub(super) fn codex_config_disabled(home: &Path) -> Option<String> {
    let path = home.join(".codex/config.toml");
    let text = fs::read_to_string(path).ok()?;
    let mut in_features = false;
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_features = line.eq_ignore_ascii_case("[features]");
            continue;
        }
        if in_features
            && let Some((key, value)) = line.split_once('=')
            && key.trim() == "hooks"
            && value.trim() == "false"
        {
            return Some(
                "hooks are disabled in ~/.codex/config.toml ([features] hooks = false)".to_string(),
            );
        }
    }
    None
}

fn remove_marker_groups(groups: &mut Vec<Value>, marker: &str) {
    groups.retain_mut(|group| {
        let Some(object) = group.as_object_mut() else {
            return true;
        };
        let Some(hooks) = object.get_mut("hooks").and_then(Value::as_array_mut) else {
            return true;
        };
        hooks.retain(|hook| {
            !hook
                .get("command")
                .and_then(Value::as_str)
                .is_some_and(|command| command.contains(marker))
        });
        !hooks.is_empty()
    });
}

pub(super) fn read_json_object(path: &Path) -> Result<Map<String, Value>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    let value: Value = serde_json::from_slice(&bytes).with_context(|| {
        format!(
            "{} is not valid JSON; Flash did not change it",
            path.display()
        )
    })?;
    match value {
        Value::Object(map) => Ok(map),
        _ => bail!(
            "{} must contain a JSON object; Flash did not change it",
            path.display()
        ),
    }
}

pub(super) fn write_json_object(path: &Path, root: &Map<String, Value>) -> Result<()> {
    let mut text =
        serde_json::to_string_pretty(&Value::Object(root.clone())).context("render JSON config")?;
    text.push('\n');
    write_config_atomic(path, text.as_bytes())
}

pub(super) fn write_config_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let path = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            fs::canonicalize(path).with_context(|| format!("resolve symlink {}", path.display()))?
        }
        _ => path.to_path_buf(),
    };
    let parent = path
        .parent()
        .context("config path has no parent directory")?;
    fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    let mode = fs::metadata(&path)
        .map(|metadata| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                metadata.permissions().mode() & 0o777
            }
            #[cfg(not(unix))]
            {
                let _ = metadata;
                0o600
            }
        })
        .unwrap_or(0o600);
    let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(
        ".flash-agent-hook-{}-{sequence}",
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(mode);
    }
    let mut file = options
        .open(&temp)
        .with_context(|| format!("create {}", temp.display()))?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(error).with_context(|| format!("write {}", temp.display()));
    }
    if let Err(error) = fs::rename(&temp, &path) {
        let _ = fs::remove_file(&temp);
        return Err(error).with_context(|| format!("replace {}", path.display()));
    }
    let _ = flash_engine::platform::sync_dir(parent);
    Ok(())
}
