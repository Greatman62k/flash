//! Per-user pre-command hooks for coding agents.
//!
//! The Git wrapper only intercepts commands that resolve `git` through `PATH`.
//! Agents that call `/usr/bin/git` directly, or run in a clean environment, can
//! bypass it. Agents with a pre-command hook call `flash hook` before a shell
//! command runs; `flash hook` checkpoints the affected project first.
//!
//! Each agent is one row in `adapters::ADAPTERS`: how to detect it, where its
//! hook config lives, how to merge and remove Flash's entry, how to parse its
//! payload and how to answer "deny". The hook files are the user's own
//! configuration. This module merges only Flash's own entries, keeps every
//! other setting, and refuses to rewrite invalid JSON, TOML or YAML.

use std::path::Path;

use anyhow::Result;

mod adapters;
mod agents;
mod amp_payload;
mod antigravity;
mod antigravity_payload;
mod claude_settings;
mod codex_config;
mod config;
mod copilot;
mod copilot_payload;
mod crush;
mod factory;
mod files;
mod grok;
mod grok_payload;
mod guarded;
mod hermes;
mod hermes_config;
mod hermes_payload;
mod kiro_agents;
mod kiro_default;
mod kiro_own;
mod kiro_payload;
mod payload;
mod plugins;
mod vscode;
mod vscode_payload;
mod watched;

pub(crate) use adapters::{Adapter, AllowStyle, Deny, Health};
pub(crate) use guarded::{Format, Switch, hook_files, settings_files, switches};
pub(crate) use payload::Payload;
pub(crate) use watched::{Watched, watched};

pub(super) const OPENCODE_MARKER: &str = "// flash-agent-hook opencode";
pub(super) const OPENCODE_PLUGIN: &str = "flash-guard.js";

/// One agent whose hook Flash can install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
    OpenCode,
    Gemini,
    Copilot,
    Cursor,
    Qwen,
    Kiro,
    Crush,
    Antigravity,
    Factory,
    Amp,
    Grok,
    Hermes,
}

impl Agent {
    pub fn name(self) -> &'static str {
        self.adapter().name
    }

    pub fn id(self) -> &'static str {
        self.adapter().id
    }

    pub fn docs_url(self) -> &'static str {
        self.adapter().docs_url
    }

    pub fn from_id(id: &str) -> Option<Self> {
        adapters::ADAPTERS
            .iter()
            .find(|adapter| adapter.id == id)
            .map(|adapter| adapter.agent)
    }

    pub(crate) fn adapter(self) -> &'static Adapter {
        adapters::adapter(self)
    }
}

/// Agents whose config directory exists in `home`.
pub fn detect(home: &Path) -> Vec<Agent> {
    adapters::ADAPTERS
        .iter()
        .filter(|adapter| (adapter.detect)(home))
        .map(|adapter| adapter.agent)
        .collect()
}

/// Install Flash's hook for every detected agent. Returns the agents updated.
pub fn install_all(home: &Path, current_exe: &Path) -> Result<Vec<Agent>> {
    let mut installed = Vec::new();
    for agent in detect(home) {
        install(home, current_exe, agent)?;
        installed.push(agent);
    }
    Ok(installed)
}

/// Install or refresh Flash's hook for one agent.
pub fn install(home: &Path, current_exe: &Path, agent: Agent) -> Result<()> {
    (agent.adapter().install)(home, current_exe)
}

/// Remove Flash's hook for every detected agent. Returns the files changed.
pub fn remove_all(home: &Path) -> Result<Vec<std::path::PathBuf>> {
    let mut removed = Vec::new();
    for agent in detect(home) {
        if let Some(path) = remove(home, agent)? {
            removed.push(path);
        }
    }
    Ok(removed)
}

/// Remove Flash's hook for one agent, if present.
pub fn remove(home: &Path, agent: Agent) -> Result<Option<std::path::PathBuf>> {
    (agent.adapter().remove)(home)
}

/// What setup must tell the user about a change to how an agent starts.
pub fn started_with(home: &Path, agent: Agent) -> Option<String> {
    (agent == Agent::Kiro && kiro_own::selected(home)).then(|| {
        format!(
            "Kiro CLI now starts with the `{}` agent (`chat.defaultAgent`), so that its V2 engine runs Flash's hook; `flash uninstall` undoes this",
            kiro_own::NAME
        )
    })
}

/// Hook the agents a project keeps for itself. Returns the files changed.
pub fn hook_project(home: &Path, workspace: &Path, exe: &Path) -> Result<Vec<std::path::PathBuf>> {
    // Home's own `.kiro` is the global one.
    let is_home = std::fs::canonicalize(home).ok() == std::fs::canonicalize(workspace).ok();
    // Project files are touched only while runs can still land on V2.
    let on_v2 = kiro_default::settings(home)
        .map_or(true, |settings| kiro_default::v3_fix(&settings).is_some());
    if is_home || !on_v2 || !agents::detect_kiro(home) {
        return Ok(Vec::new());
    }
    kiro_agents::install_project(workspace, exe)
}

/// Undo `hook_project`.
pub fn unhook_project(workspace: &Path) -> Result<Vec<std::path::PathBuf>> {
    kiro_agents::remove_project(workspace)
}

/// Problems doctor should report for detected agents.
pub fn doctor_problems(home: &Path, current_exe: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    for agent in detect(home) {
        let adapter = agent.adapter();
        match (adapter.health)(home, current_exe) {
            Health::Ok => {}
            Health::Missing => problems.push(format!(
                "{} hook is missing; run `flash setup`",
                adapter.name
            )),
            Health::Stale => problems.push(format!(
                "{} hook points to another Flash binary; run `flash setup`",
                adapter.name
            )),
            Health::Outdated(reason) => problems.push(format!(
                "{} hook is out of date: {reason}; run `flash setup`",
                adapter.name
            )),
            Health::Disabled(reason) => problems.push(format!(
                "{} hook is disabled or untrusted: {reason}; re-enable it or run `flash setup`",
                adapter.name
            )),
            Health::Gap(reason) => problems.push(format!("{}: {reason}", adapter.name)),
            Health::Unreadable(reason) => problems.push(format!(
                "{} hook config could not be read: {reason}",
                adapter.name
            )),
        }
    }
    problems
}

/// Check that Flash can read the configs it may edit before uninstalling.
pub fn preflight_remove(home: &Path) -> Result<()> {
    for agent in detect(home) {
        (agent.adapter().preflight)(home)?;
    }
    Ok(())
}
