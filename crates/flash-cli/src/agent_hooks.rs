//! Per-user pre-command hooks for coding agents.
//!
//! The Git wrapper only intercepts commands that resolve `git` through `PATH`.
//! Agents that call `/usr/bin/git` directly, or run in a clean environment, can
//! bypass it. Claude Code, Codex CLI and OpenCode all support a hook that runs
//! before a shell command; each hook calls `flash hook`, which checkpoints the
//! affected project before the agent runs the command.
//!
//! The hook files are the user's own configuration. This module merges only
//! Flash's own entries, keeps every other setting, and refuses to rewrite a
//! file that is not valid JSON or a plugin that Flash did not write.

use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

mod config;

pub(super) const CLAUDE_MARKER: &str = "hook --agent claude";
pub(super) const CODEX_MARKER: &str = "hook --agent codex";
pub(super) const OPENCODE_MARKER: &str = "// flash-agent-hook opencode";
pub(super) const OPENCODE_PLUGIN: &str = "flash-guard.js";

/// One agent whose hook Flash can install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
    OpenCode,
}

impl Agent {
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex CLI",
            Self::OpenCode => "OpenCode",
        }
    }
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

/// Agents whose config directory exists in `home`.
pub fn detect(home: &Path) -> Vec<Agent> {
    let mut agents = Vec::new();
    if home.join(".claude").is_dir() || home.join(".claude/settings.json").is_file() {
        agents.push(Agent::Claude);
    }
    if home.join(".codex").is_dir() || home.join(".codex/hooks.json").is_file() {
        agents.push(Agent::Codex);
    }
    let opencode = opencode_config_dir(home);
    if opencode.is_dir()
        || home.join(".opencode").is_dir()
        || opencode.join("plugins").join(OPENCODE_PLUGIN).is_file()
    {
        agents.push(Agent::OpenCode);
    }
    agents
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
    let command = config::hook_command(current_exe, agent)?;
    match agent {
        Agent::Claude => config::update_claude(&home.join(".claude/settings.json"), &command),
        Agent::Codex => config::update_codex(&home.join(".codex/hooks.json"), &command),
        Agent::OpenCode => config::write_opencode_plugin(home, current_exe),
    }
}

/// Remove Flash's hook for every detected agent. Returns the files changed.
pub fn remove_all(home: &Path) -> Result<Vec<PathBuf>> {
    let mut removed = Vec::new();
    for agent in detect(home) {
        if let Some(path) = remove(home, agent)? {
            removed.push(path);
        }
    }
    Ok(removed)
}

/// Remove Flash's hook for one agent, if present.
pub fn remove(home: &Path, agent: Agent) -> Result<Option<PathBuf>> {
    match agent {
        Agent::Claude => {
            config::remove_from_json(&home.join(".claude/settings.json"), CLAUDE_MARKER)
        }
        Agent::Codex => config::remove_from_json(&home.join(".codex/hooks.json"), CODEX_MARKER),
        Agent::OpenCode => config::remove_opencode_plugin(home),
    }
}

/// Problems doctor should report for detected agents.
pub fn doctor_problems(home: &Path, current_exe: &Path) -> Vec<String> {
    let exe = current_exe.to_string_lossy();
    let mut problems = Vec::new();
    for agent in detect(home) {
        let installed = match agent {
            Agent::Claude => {
                config::json_has_hook(&home.join(".claude/settings.json"), CLAUDE_MARKER, &exe)
            }
            Agent::Codex => {
                config::json_has_hook(&home.join(".codex/hooks.json"), CODEX_MARKER, &exe)
            }
            Agent::OpenCode => config::plugin_is_current(
                &opencode_config_dir(home)
                    .join("plugins")
                    .join(OPENCODE_PLUGIN),
                &exe,
            ),
        };
        if !installed {
            problems.push(format!(
                "{} hook is missing or points to another Flash binary; run `flash setup`",
                agent.name()
            ));
        }
    }
    problems
}

/// Check that Flash can read the configs it may edit before uninstalling.
pub fn preflight_remove(home: &Path) -> Result<()> {
    for agent in detect(home) {
        match agent {
            Agent::Claude => {
                let path = home.join(".claude/settings.json");
                if path.exists() {
                    let _ = config::read_json_object(&path)?;
                }
            }
            Agent::Codex => {
                let path = home.join(".codex/hooks.json");
                if path.exists() {
                    let _ = config::read_json_object(&path)?;
                }
            }
            Agent::OpenCode => {
                let path = opencode_config_dir(home)
                    .join("plugins")
                    .join(OPENCODE_PLUGIN);
                if path.exists() {
                    let _ = fs::read_to_string(&path)
                        .with_context(|| format!("read {}", path.display()))?;
                }
            }
        }
    }
    Ok(())
}
