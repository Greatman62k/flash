//! How an agent's hook stands, for the service that watches it.
//!
//! This looks at what is in the files, so it does not matter which program
//! changed them.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::adapters::{ADAPTERS, Adapter, Health};
use super::{config, copilot, guarded};

pub(crate) enum Watched {
    /// The agent runs the hook. `exact`: with the command Flash wrote.
    Running {
        exact: bool,
    },
    Stopped(String),
}

/// Each agent's id and name, and how its hook stands.
pub(crate) fn watched(home: &Path, exe: &Path) -> Vec<(&'static str, &'static str, Watched)> {
    ADAPTERS
        .iter()
        .map(|adapter| (adapter.id, adapter.name, state(adapter, home, exe)))
        .collect()
}

fn state(adapter: &Adapter, home: &Path, exe: &Path) -> Watched {
    let files = files(home, adapter.id);
    // Reading a FIFO or a device would stall the service.
    let special = |file: &&PathBuf| match fs::metadata(file) {
        Ok(meta) => !meta.is_file(),
        Err(error) => error.kind() != ErrorKind::NotFound,
    };
    if let Some(file) = files.iter().find(special) {
        return Watched::Stopped(format!("{} is not a readable file", file.display()));
    }
    let reason = match (adapter.health)(home, exe) {
        Health::Ok => {
            return Watched::Running {
                exact: exact(adapter, exe, &files),
            };
        }
        Health::Missing => "its hook is gone".to_string(),
        Health::Stale => "its hook no longer runs this Flash".to_string(),
        Health::Outdated(reason) => reason.to_string(),
        Health::Disabled(reason) | Health::Gap(reason) | Health::Unreadable(reason) => reason,
    };
    Watched::Stopped(reason)
}

/// The files that decide whether `id`'s hook runs.
fn files(home: &Path, id: &str) -> Vec<PathBuf> {
    let mut files = guarded::marked_files(home, id);
    match id {
        "codex" => files.push(home.join(".codex/config.toml")),
        "copilot" => files.push(copilot::copilot_config_dir(home).join("settings.json")),
        "hermes" => files.extend([
            home.join(".hermes/config.yaml"),
            home.join(".hermes/plugins/flash/__init__.py"),
        ]),
        _ => {}
    }
    files
}

/// Whether a JSON file holds the command `flash setup` writes, and no other in
/// its place.
fn exact(adapter: &Adapter, exe: &Path, files: &[PathBuf]) -> bool {
    let Ok(command) = config::hook_command(exe, adapter.agent) else {
        return false;
    };
    files
        .iter()
        .filter_map(|file| serde_json::from_slice::<Value>(&fs::read(file).ok()?).ok())
        .any(|value| holds(&value, &command))
}

fn holds(value: &Value, command: &str) -> bool {
    match value {
        Value::String(text) => text == command,
        Value::Array(items) => items.iter().any(|item| holds(item, command)),
        Value::Object(map) => map.values().any(|item| holds(item, command)),
        _ => false,
    }
}
