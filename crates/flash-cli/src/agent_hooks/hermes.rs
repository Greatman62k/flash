//! The Flash plugin for Hermes (`~/.hermes/plugins/flash`).
//!
//! A shell hook cannot tell which folder a Hermes tool works in: it stays in
//! the start folder after a `cd`, and on the development branch it runs from
//! Hermes's install folder. A plugin runs inside Hermes and can ask.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use super::adapters::Health;
use super::config::write_config_atomic;
use super::hermes_config::{self, MARKER};

const PLUGIN: &str = "__init__.py";
const MANIFEST: &str = "plugin.yaml";
const MANIFEST_BODY: &str = "name: flash\nversion: \"1\"\ndescription: Saves a Flash snapshot before a tool call that may change files.\n";

fn config_path(home: &Path) -> PathBuf {
    home.join(".hermes/config.yaml")
}

fn plugin_dir(home: &Path) -> PathBuf {
    home.join(".hermes/plugins/flash")
}

fn read(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

fn script(exe: &str) -> Result<String> {
    let literal = serde_json::to_string(exe).context("quote Flash binary path")?;
    let body = include_str!("hermes_plugin.py").replace("__FLASH__", &literal);
    Ok(format!("{MARKER}\n{body}"))
}

/// Whether the plugin folder holds something Flash did not write.
fn foreign(home: &Path) -> Result<bool> {
    for name in [PLUGIN, MANIFEST] {
        if read(&plugin_dir(home).join(name))?.is_some_and(|text| !text.starts_with(MARKER)) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn install(home: &Path, exe: &Path) -> Result<()> {
    let dir = plugin_dir(home);
    if foreign(home)? {
        bail!(
            "{} holds a plugin Flash did not write; move it aside, then run `flash setup` again",
            dir.display()
        );
    }
    let exe = exe
        .to_str()
        .context("Flash binary path is not valid UTF-8")?;
    let path = config_path(home);
    let existing = read(&path)?.unwrap_or_default();
    // Worked out before anything is written, so a refusal changes nothing.
    let config = hermes_config::enable(&existing)?;
    fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    write_config_atomic(
        &dir.join(MANIFEST),
        format!("{MARKER}\n{MANIFEST_BODY}").as_bytes(),
    )?;
    write_config_atomic(&dir.join(PLUGIN), script(exe)?.as_bytes())?;
    if config != existing {
        write_config_atomic(&path, config.as_bytes())?;
    }
    Ok(())
}

pub(super) fn remove(home: &Path) -> Result<Option<PathBuf>> {
    // Someone else's plugin of this name stays, and stays enabled.
    if foreign(home)? {
        return Ok(None);
    }
    let dir = plugin_dir(home);
    let mut changed = None;
    let path = config_path(home);
    if let Some(existing) = read(&path)? {
        let config = hermes_config::disable(&existing)?;
        if config != existing {
            write_config_atomic(&path, config.as_bytes())?;
            changed = Some(path);
        }
    }
    let mut had_plugin = false;
    for name in [PLUGIN, MANIFEST] {
        let file = dir.join(name);
        if file.exists() {
            fs::remove_file(&file).with_context(|| format!("remove {}", file.display()))?;
            had_plugin = true;
        }
    }
    if had_plugin {
        // Python's compiled copy. A folder with other files in it stays.
        let _ = fs::remove_dir_all(dir.join("__pycache__"));
        let _ = fs::remove_dir(&dir);
        changed = changed.or(Some(dir));
    }
    Ok(changed)
}

pub(super) fn health(home: &Path, exe: &str) -> Health {
    match check(home, exe) {
        Ok(health) => health,
        Err(error) => Health::Unreadable(error.to_string()),
    }
}

fn check(home: &Path, exe: &str) -> Result<Health> {
    let doc = hermes_config::parse(&read(&config_path(home))?.unwrap_or_default())?;
    let shell_hook = hermes_config::has_shell_hook(&doc);
    let Some(installed) = read(&plugin_dir(home).join(PLUGIN))? else {
        return Ok(if shell_hook {
            Health::Outdated("the old shell hook does not see which folder a command runs in")
        } else {
            Health::Missing
        });
    };
    if foreign(home)? {
        return Ok(Health::Disabled(
            "plugins/flash holds a plugin Flash did not write".to_string(),
        ));
    }
    let literal = serde_json::to_string(exe).context("quote Flash binary path")?;
    Ok(if !installed.contains(&literal) {
        Health::Stale
    } else if installed != script(exe)? || !plugin_dir(home).join(MANIFEST).is_file() {
        Health::Outdated("the plugin differs from the one this Flash installs")
    } else if shell_hook {
        Health::Outdated("the old shell hook is still there")
    } else if hermes_config::listed(&doc, "disabled") {
        Health::Disabled("`flash` is listed under plugins.disabled; remove it there".to_string())
    } else if !hermes_config::listed(&doc, "enabled") {
        Health::Disabled("`flash` is not listed under plugins.enabled".to_string())
    } else {
        Health::Ok
    })
}

pub(super) fn preflight(home: &Path) -> Result<()> {
    if !foreign(home)?
        && let Some(existing) = read(&config_path(home))?
    {
        hermes_config::disable(&existing)?;
    }
    Ok(())
}
