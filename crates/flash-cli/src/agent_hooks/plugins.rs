//! Agent plugin files that Flash writes itself.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::adapters::Health;
use super::config::{TIMEOUT_SECS, write_config_atomic};
use super::{OPENCODE_MARKER, OPENCODE_PLUGIN};

pub(super) const AMP_MARKER: &str = "// flash-agent-hook amp";
pub(super) const AMP_PLUGIN: &str = "flash-guard.ts";

const NO_LIMIT: &str = "a frozen Flash stalls the tool call";

/// The plugin template with its Flash path and time limit filled in.
fn filled(template: &str, exe_literal: &str) -> String {
    template
        .replace("__LIMIT_MS__", &(TIMEOUT_SECS * 1000).to_string())
        .replace("__FLASH__", exe_literal)
}

pub(super) fn amp_config_dir(home: &Path) -> PathBuf {
    let default = home.join(".config/amp");
    let same_home = std::env::var_os("HOME").is_some_and(|value| Path::new(&value) == home);
    if same_home
        && let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty())
    {
        return PathBuf::from(xdg).join("amp");
    }
    default
}

pub(super) fn write_amp_plugin(home: &Path, current_exe: &Path) -> Result<()> {
    let dir = amp_config_dir(home).join("plugins");
    let path = dir.join(AMP_PLUGIN);
    if path.exists() {
        let existing =
            fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        if !existing.contains(AMP_MARKER) {
            bail!(
                "{} exists and was not written by Flash; move it aside before installing the Flash plugin",
                path.display()
            );
        }
    }
    fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let exe = current_exe
        .to_str()
        .context("Flash binary path is not valid UTF-8")?;
    write_config_atomic(&path, amp_plugin(exe)?.as_bytes())
}

/// The plugin this Flash writes for the binary at `exe`.
fn amp_plugin(exe: &str) -> Result<String> {
    let literal = serde_json::to_string(exe).context("quote Flash binary path")?;
    let body = filled(include_str!("amp_plugin.ts"), &literal);
    Ok(format!("{AMP_MARKER}\n{body}"))
}

pub(super) fn remove_amp_plugin(home: &Path) -> Result<Option<PathBuf>> {
    let path = amp_config_dir(home).join("plugins").join(AMP_PLUGIN);
    let existing = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    if !existing.contains(AMP_MARKER) {
        return Ok(None);
    }
    fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
    Ok(Some(path))
}

pub(super) fn amp_health(path: &Path, exe: &str) -> Health {
    let text = fs::read_to_string(path).unwrap_or_default();
    if !text.contains(AMP_MARKER) || !text.contains(exe) {
        return Health::Stale;
    }
    if amp_plugin(exe).is_ok_and(|current| current != text) {
        return Health::Outdated(if !text.contains("filesModifiedByToolCall") {
            "file edits are not saved first"
        } else if !text.contains("tool_input: input") {
            "MCP and plugin tools are not saved first"
        } else if !text.contains("LIMIT_MS") {
            NO_LIMIT
        } else {
            "the plugin differs from the one this Flash installs"
        });
    }
    Health::Ok
}

pub(super) fn opencode_config_dir(home: &Path) -> PathBuf {
    let default = home.join(".config/opencode");
    let same_home = std::env::var_os("HOME").is_some_and(|value| Path::new(&value) == home);
    if same_home
        && let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty())
    {
        return PathBuf::from(xdg).join("opencode");
    }
    default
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
    write_config_atomic(&path, opencode_plugin(exe)?.as_bytes())
}

/// The plugin this Flash writes for the binary at `exe`.
fn opencode_plugin(exe: &str) -> Result<String> {
    let literal = serde_json::to_string(exe).context("quote Flash binary path")?;
    let body = filled(include_str!("opencode_plugin.js"), &literal);
    Ok(format!("{OPENCODE_MARKER}\n{body}"))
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

pub(super) fn opencode_health(path: &Path, exe: &str) -> Health {
    let text = fs::read_to_string(path).unwrap_or_default();
    if !text.contains(OPENCODE_MARKER) || !text.contains(exe) {
        return Health::Stale;
    }
    if opencode_plugin(exe).is_ok_and(|current| current != text) {
        return Health::Outdated(if !text.contains("apply_patch") {
            "file edits are not saved first"
        } else if !text.contains("LIMIT_MS") {
            NO_LIMIT
        } else {
            "the plugin differs from the one this Flash installs"
        });
    }
    Health::Ok
}
