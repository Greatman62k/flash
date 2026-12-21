//! Agent config file merging and atomic writes.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};

use super::{
    Agent, CLAUDE_MARKER, CODEX_MARKER, OPENCODE_MARKER, OPENCODE_PLUGIN, opencode_config_dir,
};
use crate::setup::shell_quote_path;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

pub(super) fn hook_command(current_exe: &Path, agent: Agent) -> Result<String> {
    let quoted = shell_quote_path(current_exe)?;
    let name = match agent {
        Agent::Claude => "claude",
        Agent::Codex => "codex",
        Agent::OpenCode => "opencode",
    };
    Ok(format!("{quoted} hook --agent {name}"))
}

pub(super) fn update_claude(path: &Path, command: &str) -> Result<()> {
    update_json_hook(path, "Bash", command, CLAUDE_MARKER)
}

pub(super) fn update_codex(path: &Path, command: &str) -> Result<()> {
    update_json_hook(path, ".*", command, CODEX_MARKER)
}

fn update_json_hook(path: &Path, matcher: &str, command: &str, marker: &str) -> Result<()> {
    let mut root = read_json_object(path)?;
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
    remove_marker_groups(groups, marker);
    groups.push(json!({
        "matcher": matcher,
        "hooks": [{
            "type": "command",
            "command": command,
            "timeout": 300
        }]
    }));
    write_json_object(path, &root)
}

pub(super) fn remove_from_json(path: &Path, marker: &str) -> Result<Option<PathBuf>> {
    if !path.exists() {
        return Ok(None);
    }
    let mut root = read_json_object(path)?;
    let Some(groups) = root
        .get_mut("hooks")
        .and_then(Value::as_object_mut)
        .and_then(|hooks| hooks.get_mut("PreToolUse"))
        .and_then(Value::as_array_mut)
    else {
        return Ok(None);
    };
    let before = groups.len();
    let hooks_before: usize = groups
        .iter()
        .map(|group| group["hooks"].as_array().map_or(0, Vec::len))
        .sum();
    remove_marker_groups(groups, marker);
    let hooks_after: usize = groups
        .iter()
        .map(|group| group["hooks"].as_array().map_or(0, Vec::len))
        .sum();
    if groups.len() == before && hooks_after == hooks_before {
        return Ok(None);
    }
    write_json_object(path, &root)?;
    Ok(Some(path.to_path_buf()))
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

pub(super) fn json_has_hook(path: &Path, marker: &str, exe: &str) -> bool {
    let Ok(root) = read_json_object(path) else {
        return false;
    };
    root.get("hooks")
        .and_then(Value::as_object)
        .and_then(|hooks| hooks.get("PreToolUse"))
        .and_then(Value::as_array)
        .is_some_and(|groups| {
            groups.iter().any(|group| {
                group["hooks"].as_array().is_some_and(|hooks| {
                    hooks.iter().any(|hook| {
                        hook.get("command")
                            .and_then(Value::as_str)
                            .is_some_and(|command| {
                                command.contains(marker) && command.contains(exe)
                            })
                    })
                })
            })
        })
}

pub(super) fn write_opencode_plugin(home: &Path, current_exe: &Path) -> Result<()> {
    let dir = opencode_config_dir(home).join("plugins");
    let path = dir.join(OPENCODE_PLUGIN);
    if path.exists() {
        let existing =
            fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        if !existing.contains(OPENCODE_MARKER) {
            bail!(
                "{} exists and was not written by Flash; move it aside before installing the Flash hook",
                path.display()
            );
        }
    }
    fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let exe = current_exe
        .to_str()
        .context("Flash binary path is not valid UTF-8")?;
    let literal = serde_json::to_string(exe).context("quote Flash binary path")?;
    let script = format!(
        r#"{OPENCODE_MARKER}
import {{ spawnSync }} from "node:child_process"

const FLASH = {literal}

export const FlashGuard = async ({{ directory }}) => ({{
  "tool.execute.before": async (input, output) => {{
    if (input.tool !== "bash" && input.tool !== "shell") return
    const command = output.args?.command ?? output.args?.cmd
    if (typeof command !== "string" || command.length === 0) return
    const payload = JSON.stringify({{
      hook_event_name: "PreToolUse",
      tool_name: "Bash",
      cwd: directory,
      tool_input: {{ command }},
    }})
    const result = spawnSync(FLASH, ["hook", "--agent", "opencode"], {{
      input: payload,
      encoding: "utf8",
    }})
    if (result.error) {{
      throw new Error(`Flash hook failed: ${{result.error.message}}`)
    }}
    if (result.status !== 0) {{
      throw new Error((result.stderr || "Flash blocked this command").trim())
    }}
  }},
}})
"#
    );
    write_config_atomic(&path, script.as_bytes())
}

pub(super) fn remove_opencode_plugin(home: &Path) -> Result<Option<PathBuf>> {
    let path = opencode_config_dir(home)
        .join("plugins")
        .join(OPENCODE_PLUGIN);
    let existing = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    if !existing.contains(OPENCODE_MARKER) {
        return Ok(None);
    }
    fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
    Ok(Some(path))
}

pub(super) fn plugin_is_current(path: &Path, exe: &str) -> bool {
    fs::read_to_string(path)
        .map(|text| text.contains(OPENCODE_MARKER) && text.contains(exe))
        .unwrap_or(false)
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

fn write_json_object(path: &Path, root: &Map<String, Value>) -> Result<()> {
    let mut text =
        serde_json::to_string_pretty(&Value::Object(root.clone())).context("render JSON config")?;
    text.push('\n');
    write_config_atomic(path, text.as_bytes())
}

fn write_config_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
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
