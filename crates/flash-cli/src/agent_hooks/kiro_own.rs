//! The agent Flash gives Kiro's V2 engine in place of the built-in default.
//!
//! V2 reads hooks only from the agent in use, and the built-in one has no file
//! to add them to. Since about CLI 2.26 a `kiro_default.json` no longer replaces
//! it (kirodotdev/Kiro#11729), so Flash writes its own agent and selects it,
//! only while no other default has been chosen.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{Map, Value, json};

use super::config::{read_json_object, write_json_object};
use super::kiro_default;

pub(super) const NAME: &str = "flash-guard";
const DESCRIPTION: &str = "Kiro's default agent with Flash's save hook. Written by `flash setup`.";

fn path(home: &Path) -> PathBuf {
    home.join(".kiro/agents").join(format!("{NAME}.json"))
}

/// What the built-in agent loads and a custom one must ask for by name.
fn template(home: &Path) -> Map<String, Value> {
    let global = home.join(".kiro").to_string_lossy().into_owned();
    let Value::Object(agent) = json!({
        "name": NAME,
        "description": DESCRIPTION,
        "tools": ["*"],
        "includeMcpJson": true,
        "resources": [
            "file://AGENTS.md",
            "file://README.md",
            "file://.kiro/steering/**/*.md",
            format!("file://{global}/steering/**/*.md"),
            "skill://.kiro/skills/**/SKILL.md",
            format!("skill://{global}/skills/**/SKILL.md"),
        ]
    }) else {
        return Map::new();
    };
    agent
}

fn written_by_flash(root: &Map<String, Value>) -> bool {
    root.get("description").and_then(Value::as_str) == Some(DESCRIPTION)
}

fn default_of(settings: &Map<String, Value>) -> Option<&str> {
    settings.get(kiro_default::KEY).and_then(Value::as_str)
}

/// Whether Kiro starts with Flash's agent.
pub(super) fn selected(home: &Path) -> bool {
    path(home).is_file()
        && kiro_default::settings(home).is_ok_and(|settings| default_of(&settings) == Some(NAME))
}

/// Write the agent and make it the default, if runs can land on V2 and would
/// start with the built-in one. The hook is added with the other agents'.
pub(super) fn install(home: &Path) -> Result<()> {
    // Unreadable settings are left alone; `flash doctor` names the file.
    let Ok(mut settings) = kiro_default::settings(home) else {
        return Ok(());
    };
    let unchosen =
        default_of(&settings).is_none_or(|name| name == NAME || kiro_default::is_built_in(name));
    if kiro_default::v3_fix(&settings).is_none() || !unchosen {
        return Ok(());
    }
    let agent = path(home);
    if !agent.exists() {
        write_json_object(&agent, &template(home))?;
    } else if !read_json_object(&agent).is_ok_and(|root| written_by_flash(&root)) {
        return Ok(());
    }
    if default_of(&settings) != Some(NAME) {
        settings.insert(kiro_default::KEY.to_string(), json!(NAME));
        write_json_object(&home.join(kiro_default::SETTINGS), &settings)?;
    }
    Ok(())
}

/// Undo `install`. An agent the user has since changed is kept and stays the
/// default; its hook is taken out with the other agents'.
pub(super) fn remove(home: &Path) -> Result<Option<PathBuf>> {
    let agent = path(home);
    if agent.exists() {
        let Ok(mut root) = read_json_object(&agent) else {
            return Ok(None);
        };
        root.remove("hooks");
        if root != template(home) {
            return Ok(None);
        }
    }
    let Ok(mut settings) = kiro_default::settings(home) else {
        return Ok(None);
    };
    // The setting first, so that it never names a file that is gone.
    if default_of(&settings) == Some(NAME) {
        settings.remove(kiro_default::KEY);
        write_json_object(&home.join(kiro_default::SETTINGS), &settings)?;
    }
    if !agent.exists() {
        return Ok(None);
    }
    fs::remove_file(&agent).with_context(|| format!("remove {}", agent.display()))?;
    Ok(Some(agent))
}
