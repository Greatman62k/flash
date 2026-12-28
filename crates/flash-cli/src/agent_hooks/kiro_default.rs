//! Which Kiro runs can land on the V2 engine, and which agent they start with.
//!
//! V3 reads `~/.kiro/hooks/`. V2 (CLI 2.x, `--v2`, and `--no-interactive` runs
//! on 3.x) reads hooks only from the agent in use.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::{Map, Value};

use super::config::read_json_object;

pub(super) const SETTINGS: &str = ".kiro/settings/cli.json";
pub(super) const KEY: &str = "chat.defaultAgent";
const BUILT_IN: &str = "kiro_default";

/// The names the built-in default agent goes by.
pub(super) fn is_built_in(name: &str) -> bool {
    name == BUILT_IN || name == "default"
}

/// The folder whose `.kiro` applies in `cwd`. Home's own `.kiro` is the global one.
pub(super) fn project_root(home: &Path, cwd: &Path) -> Option<PathBuf> {
    let home = fs::canonicalize(home).ok();
    cwd.ancestors()
        .take_while(|dir| fs::canonicalize(dir).ok() != home)
        .find(|dir| dir.join(".kiro/agents").is_dir() || dir.join(SETTINGS).is_file())
        .map(Path::to_path_buf)
}

/// The settings of `root`: home, or a project.
pub(super) fn settings(root: &Path) -> Result<Map<String, Value>> {
    read_json_object(&root.join(SETTINGS))
}

/// The command that moves runs off V2, or `None` when Kiro already picks V3.
pub(super) fn v3_fix(global: &Map<String, Value>) -> Option<&'static str> {
    let engine = |key| global.get(key).and_then(Value::as_str);
    if engine("chat.agentEngine") != Some("v3") {
        return Some("kiro-cli settings chat.agentEngine v3");
    }
    // Editors connect through `kiro-cli acp`, which has a setting of its own.
    matches!(engine("acp.agentEngine"), Some(other) if other != "v3")
        .then_some("kiro-cli settings acp.agentEngine v3")
}

fn is_named(path: &Path, name: &str) -> bool {
    path.file_stem().is_some_and(|stem| stem == name)
        || read_json_object(path)
            .is_ok_and(|root| root.get("name").and_then(Value::as_str) == Some(name))
}

/// The default agent these settings pick, when no JSON file in `files` is it.
/// A file that is there is judged along with the other agents.
pub(super) fn default_without_file(
    settings: &Map<String, Value>,
    files: &[PathBuf],
) -> Option<String> {
    let name = settings
        .get(KEY)
        .and_then(Value::as_str)
        .unwrap_or(BUILT_IN);
    if files.iter().any(|path| is_named(path, name)) {
        return None;
    }
    Some(if is_built_in(name) {
        "the built-in default agent".to_string()
    } else {
        format!("the default agent `{name}` (no JSON file Flash can find)")
    })
}
