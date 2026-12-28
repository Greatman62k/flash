//! Codex's `unified_exec_tty` setting. Text typed into a running shell
//! (`write_stdin`) runs no hook, so Flash turns the terminal off: Codex then
//! closes each command's input.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use toml_edit::{DocumentMut, Item, Table, value};

use super::config::write_config_atomic;

const FEATURES: &str = "features";
const KEY: &str = "unified_exec_tty";
/// Marks what Flash wrote, so that uninstall takes out nothing else.
const MARK: &str = "# added by Flash";

fn config_path(home: &Path) -> PathBuf {
    home.join(".codex/config.toml")
}

/// The file as text and as TOML. A missing file is empty.
fn read(path: &Path) -> Result<DocumentMut> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    text.parse()
        .with_context(|| format!("parse {}", path.display()))
}

fn setting(document: &DocumentMut) -> Option<bool> {
    document.get(FEATURES)?.get(KEY)?.as_bool()
}

/// Turn the terminal off. A value already there is the user's and is kept, as
/// is a file Flash cannot edit safely; `flash doctor` reports both.
pub(super) fn disable_typing(home: &Path) -> Result<()> {
    let path = config_path(home);
    let Ok(mut document) = read(&path) else {
        return Ok(());
    };
    let new_table = !document.contains_key(FEATURES);
    if new_table {
        let mut table = Table::new();
        table.decor_mut().set_suffix(format!(" {MARK}"));
        document.insert(FEATURES, Item::Table(table));
    }
    // An inline `features = { .. }` cannot hold the comment that marks the line.
    let Some(table) = document.get_mut(FEATURES).and_then(Item::as_table_mut) else {
        return Ok(());
    };
    if table.contains_key(KEY) {
        return Ok(());
    }
    let mut off = value(false);
    if let Some(off) = off.as_value_mut() {
        off.decor_mut().set_suffix(format!(" {MARK}"));
    }
    table.insert(KEY, off);
    write_config_atomic(&path, document.to_string().as_bytes())
}

/// Take back the line Flash added. Returns the file if it changed.
pub(super) fn restore_typing(home: &Path) -> Result<Option<PathBuf>> {
    let path = config_path(home);
    let Ok(mut document) = read(&path) else {
        return Ok(None);
    };
    let Some(table) = document.get_mut(FEATURES).and_then(Item::as_table_mut) else {
        return Ok(None);
    };
    let marked = |suffix: Option<&toml_edit::RawString>| {
        suffix
            .and_then(|text| text.as_str())
            .is_some_and(|text| text.contains(MARK))
    };
    let ours = table
        .get(KEY)
        .and_then(Item::as_value)
        .is_some_and(|off| off.as_bool() == Some(false) && marked(off.decor().suffix()));
    if !ours {
        return Ok(None);
    }
    table.remove(KEY);
    if table.is_empty() && marked(table.decor().suffix()) {
        document.remove(FEATURES);
    }
    write_config_atomic(&path, document.to_string().as_bytes())?;
    Ok(Some(path))
}

/// Why Codex can still type into a shell, from the user's settings or those of
/// the project Flash is run in.
pub(super) fn typing_allowed(home: &Path) -> Option<String> {
    let path = config_path(home);
    let user = read(&path).ok().and_then(|document| setting(&document));
    let project = std::env::current_dir().ok().and_then(|cwd| {
        cwd.ancestors()
            .map(|dir| dir.join(".codex/config.toml"))
            .filter(|file| *file != path)
            .find(|file| read(file).ok().and_then(|d| setting(&d)) == Some(true))
    });
    let fix = match project {
        Some(file) => format!("remove `{KEY} = true` from {}", file.display()),
        None if user == Some(false) => return None,
        None => format!(
            "set `{KEY} = false` under [{FEATURES}] in {}",
            path.display()
        ),
    };
    Some(format!(
        "Codex can type into a running shell, and no hook sees what it types; {fix}"
    ))
}
