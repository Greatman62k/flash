//! Whether the agents still run the hooks `flash setup` gave them.
//!
//! The hook refuses the plain ways of taking it out, but a program can rewrite
//! an agent's settings without naming them on a line. The service therefore
//! looks at the result. It remembers which agents it has seen with a working
//! hook (`AGENT_HOOKS` in the Flash home) and speaks up once when one of them
//! stops, also after a restart. An agent that never had the hook is left alone.
//! It must be stopped on two passes in a row, so an editor that replaces a file
//! while saving does not raise an alarm. This tells the user afterwards; it
//! prevents nothing, and only while the service runs.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::Alerts;
use crate::agent_hooks::{Watched, watched};
use crate::project::{self, EnrolledProject};

/// File in the Flash home: a line `id`, or `id exact`, for each agent.
pub(super) const RECORD: &str = "AGENT_HOOKS";

const TITLE: &str = "Flash agent hook was removed or turned off";

/// A settings file is small; a larger one is not read.
const LARGEST: u64 = 1024 * 1024;

#[derive(Default)]
pub(super) struct AgentHooks {
    /// The user's home folder, and the binary the hooks should run.
    watching: Option<(PathBuf, PathBuf)>,
    /// Agents seen with a working hook, and whether with Flash's own command.
    known: Option<BTreeMap<String, bool>>,
    /// Known agents found stopped on the last pass.
    missed: HashSet<&'static str>,
}

fn recorded(record: &Path) -> BTreeMap<String, bool> {
    fs::read_to_string(record)
        .unwrap_or_default()
        .lines()
        .map(|line| match line.split_once(' ') {
            Some((id, mark)) => (id.to_string(), mark == "exact"),
            None => (line.to_string(), false),
        })
        .collect()
}

/// Whether a Claude Code session in `workspace` runs no hooks at all.
fn hooks_off(workspace: &Path) -> Option<PathBuf> {
    // The local file overrides the shared one.
    ["settings.local.json", "settings.json"]
        .iter()
        .find_map(|name| {
            let file = workspace.join(".claude").join(name);
            let meta = fs::metadata(&file).ok()?;
            if !meta.is_file() || meta.len() > LARGEST {
                return None;
            }
            let settings: Value = serde_json::from_slice(&fs::read(&file).ok()?).ok()?;
            Some((settings.get("disableAllHooks")?.as_bool()?, file))
        })
        .and_then(|(off, file)| off.then_some(file))
}

impl Alerts {
    /// Also watch the agent hooks under `user_home`, which should run `exe`.
    pub fn watch_agent_hooks(&mut self, user_home: PathBuf, exe: PathBuf) {
        self.agents.watching = Some((user_home, exe));
    }

    pub(super) fn check_agent_hooks(&mut self, home: &Path, projects: &[EnrolledProject]) {
        let Some((user_home, exe)) = self.agents.watching.clone() else {
            return;
        };
        // A replaced binary, as in an upgrade, says nothing about the hooks.
        if !exe.is_file() {
            return;
        }
        let record = home.join(RECORD);
        let before = self
            .agents
            .known
            .take()
            .unwrap_or_else(|| recorded(&record));
        let mut known = before.clone();
        for (id, name, state) in watched(&user_home, &exe) {
            let was_exact = known.get(id).copied().unwrap_or(false);
            let reason = match state {
                Watched::Running { exact } if exact || !was_exact => {
                    self.agents.missed.remove(id);
                    known.insert(id.to_string(), exact);
                    continue;
                }
                Watched::Running { .. } => "its hook command was changed".to_string(),
                Watched::Stopped(reason) => reason,
            };
            // The first miss only marks the agent.
            if !known.contains_key(id) || self.agents.missed.insert(id) {
                continue;
            }
            self.agents.missed.remove(id);
            known.remove(id);
            (self.sink)(
                TITLE,
                &format!(
                    "{name}: {reason}. What it runs may get no snapshot. Run `flash setup` to put the hook back"
                ),
            );
        }
        if known != before || !record.exists() {
            let lines: Vec<String> = known
                .iter()
                .map(|(id, exact)| format!("{id}{}", if *exact { " exact" } else { "" }))
                .collect();
            // Best effort: without the record the next start learns it again.
            let _ = project::write_private_atomic(&record, lines.join("\n").as_bytes());
        }
        if known.contains_key("claude") {
            for project in projects {
                let workspace = &project.workspace;
                let problem = hooks_off(workspace).map(|file| {
                    format!(
                        "disableAllHooks is true in {}, so Claude Code runs no Flash hook there",
                        file.display()
                    )
                });
                let key = format!("agent-hooks-off:{}", workspace.display());
                self.condition(&key, TITLE, problem);
            }
        }
        self.agents.known = Some(known);
    }
}
