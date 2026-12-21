//! Crush `crushrc` text configuration.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::adapters::Health;

pub(super) const CRUSH_MARKER: &str = "# flash-agent-hook crush";

pub(super) fn crush_config_dir(home: &Path) -> PathBuf {
    let same_home = std::env::var_os("HOME").is_some_and(|value| Path::new(&value) == home);
    if same_home
        && let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty())
    {
        return PathBuf::from(xdg).join("crush");
    }
    home.join(".config/crush")
}

pub(super) fn crushrc_path(home: &Path) -> PathBuf {
    crush_config_dir(home).join("crushrc")
}

fn shell_quote_word(value: &str) -> String {
    let mut out = String::from("'");
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn crush_block(command: &str) -> String {
    format!(
        "{CRUSH_MARKER}\nhook add PreToolUse --matcher '^bash$' --command {} --name flash-guard --timeout 30 --on-error deny\n",
        shell_quote_word(command)
    )
}

fn remove_crush_block(text: &str) -> (String, bool) {
    let lines: Vec<&str> = text.lines().collect();
    let mut kept = Vec::new();
    let mut removed = false;
    let mut index = 0;
    while index < lines.len() {
        if lines[index].trim() == CRUSH_MARKER {
            removed = true;
            index += 1;
            if index < lines.len()
                && lines[index].contains("hook add PreToolUse")
                && lines[index].contains("flash-guard")
            {
                index += 1;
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

pub(super) fn install_crush(home: &Path, command: &str) -> Result<()> {
    let path = crushrc_path(home);
    let existing = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    let (mut text, _) = remove_crush_block(&existing);
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&crush_block(command));
    super::config::write_config_atomic(&path, text.as_bytes())
}

pub(super) fn remove_crush(home: &Path) -> Result<Option<PathBuf>> {
    let path = crushrc_path(home);
    let existing = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    let (text, removed) = remove_crush_block(&existing);
    if !removed {
        return Ok(None);
    }
    super::config::write_config_atomic(&path, text.as_bytes())?;
    Ok(Some(path))
}

pub(super) fn health_crush(home: &Path, exe: &str) -> Health {
    let path = crushrc_path(home);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Health::Missing,
        Err(error) => return Health::Unreadable(error.to_string()),
    };
    let lines: Vec<&str> = text.lines().collect();
    let Some(marker) = lines.iter().position(|line| line.trim() == CRUSH_MARKER) else {
        return Health::Missing;
    };
    let Some(line) = lines.get(marker + 1) else {
        return Health::Missing;
    };
    if !line.contains("hook add PreToolUse") || !line.contains("flash-guard") {
        return Health::Missing;
    }
    if !line.contains(exe) {
        return Health::Stale;
    }
    if !line.contains("--on-error deny") {
        return Health::Disabled(
            "the Flash hook is not fail-closed (missing --on-error deny)".to_string(),
        );
    }
    let later_remove = lines[marker + 2..]
        .iter()
        .any(|line| line.contains("hook remove PreToolUse") || line.contains("hook rm PreToolUse"));
    if later_remove {
        return Health::Disabled("a later crushrc line removes the flash-guard hook".to_string());
    }
    Health::Ok
}

pub(super) fn preflight_crush(home: &Path) -> Result<()> {
    let path = crushrc_path(home);
    if path.exists() {
        let _ = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    }
    Ok(())
}
