//! The adapter table: one row per coding agent.
//!
//! The classifier, checkpoint logic and fail-open/fail-closed rules are shared.
//! Each row only says how to find the agent, where its hook lives, how to parse
//! its payload and how to answer "deny".

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::Value;

use super::antigravity;
use super::config::{self, NestedSpec};
use super::crush;
use super::factory;
use super::files;
use super::grok;
use super::hermes;
use super::payload::{self, Payload};
use super::plugins;
use super::{Agent, OPENCODE_PLUGIN};

pub(crate) enum Health {
    Ok,
    Missing,
    Stale,
    Disabled(String),
    Unreadable(String),
}

#[derive(Clone, Copy)]
pub(crate) enum Deny {
    Exit2Stderr,
    CopilotJson,
    CursorJson,
    AntigravityJson,
    FactoryJson,
    GrokJson,
    HermesJson,
}

#[derive(Clone, Copy)]
pub(crate) enum AllowStyle {
    Silent,
    EmptyJson,
    Permission,
}

pub(crate) struct Adapter {
    pub agent: Agent,
    pub id: &'static str,
    pub name: &'static str,
    pub docs_url: &'static str,
    pub detect: fn(&Path) -> bool,
    pub install: fn(&Path, &Path) -> Result<()>,
    pub remove: fn(&Path) -> Result<Option<PathBuf>>,
    pub health: fn(&Path, &Path) -> Health,
    pub preflight: fn(&Path) -> Result<()>,
    pub parse: fn(&Value) -> Payload,
    pub deny: Deny,
    pub allow: AllowStyle,
    pub note: Option<&'static str>,
}

pub(super) fn opencode_config_dir(home: &Path) -> PathBuf {
    plugins::opencode_config_dir(home)
}

pub(crate) const ADAPTERS: &[Adapter] = &[
    Adapter {
        agent: Agent::Claude,
        id: "claude",
        name: "Claude Code",
        docs_url: "https://code.claude.com/docs/en/hooks",
        detect: detect_claude,
        install: install_claude,
        remove: remove_claude,
        health: health_claude,
        preflight: preflight_claude,
        parse: payload::claude,
        deny: Deny::Exit2Stderr,
        allow: AllowStyle::Silent,
        note: None,
    },
    Adapter {
        agent: Agent::Codex,
        id: "codex",
        name: "Codex CLI",
        docs_url: "https://developers.openai.com/codex/hooks/",
        detect: detect_codex,
        install: install_codex,
        remove: remove_codex,
        health: health_codex,
        preflight: preflight_codex,
        parse: payload::claude,
        deny: Deny::Exit2Stderr,
        allow: AllowStyle::Silent,
        note: Some("in Codex CLI run `/hooks` once to trust the Flash hook"),
    },
    Adapter {
        agent: Agent::Gemini,
        id: "gemini",
        name: "Gemini CLI",
        docs_url: "https://github.com/google-gemini/gemini-cli/blob/main/docs/hooks/index.md",
        detect: detect_gemini,
        install: install_gemini,
        remove: remove_gemini,
        health: health_gemini,
        preflight: preflight_gemini,
        parse: payload::gemini,
        deny: Deny::Exit2Stderr,
        allow: AllowStyle::EmptyJson,
        note: None,
    },
    Adapter {
        agent: Agent::Copilot,
        id: "copilot",
        name: "GitHub Copilot",
        docs_url: "https://docs.github.com/en/copilot/reference/hooks-reference",
        detect: detect_copilot,
        install: install_copilot,
        remove: remove_copilot,
        health: health_copilot,
        preflight: preflight_copilot,
        parse: payload::copilot,
        deny: Deny::CopilotJson,
        allow: AllowStyle::Silent,
        note: None,
    },
    Adapter {
        agent: Agent::Cursor,
        id: "cursor",
        name: "Cursor",
        docs_url: "https://cursor.com/docs/agent/hooks",
        detect: detect_cursor,
        install: install_cursor,
        remove: remove_cursor,
        health: health_cursor,
        preflight: preflight_cursor,
        parse: payload::cursor,
        deny: Deny::CursorJson,
        allow: AllowStyle::Permission,
        note: None,
    },
    Adapter {
        agent: Agent::Qwen,
        id: "qwen",
        name: "Qwen Code",
        docs_url: "https://github.com/QwenLM/qwen-code/blob/main/docs/users/features/hooks.md",
        detect: detect_qwen,
        install: install_qwen,
        remove: remove_qwen,
        health: health_qwen,
        preflight: preflight_qwen,
        parse: payload::claude,
        deny: Deny::Exit2Stderr,
        allow: AllowStyle::Silent,
        note: None,
    },
    Adapter {
        agent: Agent::Kiro,
        id: "kiro",
        name: "Kiro",
        docs_url: "https://kiro.dev/docs/hooks/",
        detect: detect_kiro,
        install: install_kiro,
        remove: remove_kiro,
        health: health_kiro,
        preflight: preflight_kiro,
        parse: payload::claude,
        deny: Deny::Exit2Stderr,
        allow: AllowStyle::Silent,
        note: None,
    },
    Adapter {
        agent: Agent::Crush,
        id: "crush",
        name: "Crush",
        docs_url: "https://crush.charm.land/integrations/hooks/reference/",
        detect: detect_crush,
        install: install_crush,
        remove: remove_crush,
        health: health_crush,
        preflight: preflight_crush,
        parse: payload::claude,
        deny: Deny::Exit2Stderr,
        allow: AllowStyle::Silent,
        note: None,
    },
    Adapter {
        agent: Agent::Antigravity,
        id: "antigravity",
        name: "Google Antigravity",
        docs_url: "https://antigravity.google/docs/hooks",
        detect: detect_antigravity,
        install: install_antigravity,
        remove: remove_antigravity,
        health: health_antigravity,
        preflight: preflight_antigravity,
        parse: payload::antigravity,
        deny: Deny::AntigravityJson,
        allow: AllowStyle::EmptyJson,
        note: None,
    },
    Adapter {
        agent: Agent::Factory,
        id: "factory",
        name: "Factory Droid",
        docs_url: "https://docs.factory.com/harness/hooks",
        detect: detect_factory,
        install: install_factory,
        remove: remove_factory,
        health: health_factory,
        preflight: preflight_factory,
        parse: payload::claude,
        deny: Deny::FactoryJson,
        allow: AllowStyle::EmptyJson,
        note: None,
    },
    Adapter {
        agent: Agent::Amp,
        id: "amp",
        name: "Amp",
        docs_url: "https://ampcode.com/docs/customize/plugins",
        detect: detect_amp,
        install: install_amp,
        remove: remove_amp,
        health: health_amp,
        preflight: preflight_amp,
        parse: payload::claude,
        deny: Deny::Exit2Stderr,
        allow: AllowStyle::Silent,
        note: Some(
            "in Amp, reload configuration (Ctrl+O) or restart the thread to load the Flash plugin",
        ),
    },
    Adapter {
        agent: Agent::Grok,
        id: "grok",
        name: "Grok",
        docs_url: "https://docs.grok.com/build/features/hooks",
        detect: detect_grok,
        install: install_grok,
        remove: remove_grok,
        health: health_grok,
        preflight: preflight_grok,
        parse: payload::grok,
        deny: Deny::GrokJson,
        allow: AllowStyle::EmptyJson,
        note: None,
    },
    Adapter {
        agent: Agent::Hermes,
        id: "hermes",
        name: "Hermes",
        docs_url: "https://hermesagent.com/docs/user-guide/features/hooks",
        detect: detect_hermes,
        install: install_hermes,
        remove: remove_hermes,
        health: health_hermes,
        preflight: preflight_hermes,
        parse: payload::hermes,
        deny: Deny::HermesJson,
        allow: AllowStyle::EmptyJson,
        note: Some(
            "in Hermes, approve the Flash hook on first use or set `hooks_auto_accept: true`",
        ),
    },
    Adapter {
        agent: Agent::OpenCode,
        id: "opencode",
        name: "OpenCode",
        docs_url: "https://opencode.ai/docs/plugins/",
        detect: detect_opencode,
        install: install_opencode,
        remove: remove_opencode,
        health: health_opencode,
        preflight: preflight_opencode,
        parse: payload::claude,
        deny: Deny::Exit2Stderr,
        allow: AllowStyle::Silent,
        note: None,
    },
];

pub(crate) fn adapter(agent: Agent) -> &'static Adapter {
    ADAPTERS
        .iter()
        .find(|adapter| adapter.agent == agent)
        .expect("adapter table covers every agent")
}

fn detect_claude(home: &Path) -> bool {
    home.join(".claude").is_dir() || home.join(".claude/settings.json").is_file()
}

fn detect_codex(home: &Path) -> bool {
    home.join(".codex").is_dir() || home.join(".codex/hooks.json").is_file()
}

fn detect_gemini(home: &Path) -> bool {
    let dir = home.join(".gemini");
    if home.join(".gemini/settings.json").is_file() {
        return true;
    }
    if !dir.is_dir() {
        return false;
    }
    // Antigravity also keeps state under ~/.gemini; do not treat its directory
    // alone as a Gemini CLI install.
    !dir.join("config").is_dir()
        && !dir.join("antigravity").exists()
        && !dir.join("antigravity-cli").exists()
        && !dir.join("antigravity-ide").exists()
}

fn detect_copilot(home: &Path) -> bool {
    let dir = files::copilot_config_dir(home);
    dir.is_dir()
        || dir.join("hooks").join(files::COPILOT_PLUGIN).is_file()
        || dir.join("settings.json").is_file()
}

fn detect_cursor(home: &Path) -> bool {
    home.join(".cursor").is_dir() || home.join(".cursor/hooks.json").is_file()
}

fn detect_qwen(home: &Path) -> bool {
    home.join(".qwen").is_dir() || home.join(".qwen/settings.json").is_file()
}

fn detect_kiro(home: &Path) -> bool {
    home.join(".kiro").is_dir() || home.join(".kiro/hooks").is_dir()
}

fn detect_crush(home: &Path) -> bool {
    let dir = crush::crush_config_dir(home);
    dir.is_dir() || crush::crushrc_path(home).is_file()
}

fn detect_antigravity(home: &Path) -> bool {
    let dir = home.join(".gemini");
    dir.join("config").is_dir()
        || dir.join("antigravity").is_dir()
        || dir.join("antigravity-cli").is_dir()
        || dir.join("antigravity-ide").is_dir()
}

fn detect_factory(home: &Path) -> bool {
    home.join(".factory").is_dir() || home.join(".factory/hooks.json").is_file()
}

fn detect_amp(home: &Path) -> bool {
    let dir = plugins::amp_config_dir(home);
    dir.is_dir() || dir.join("plugins").join(plugins::AMP_PLUGIN).is_file()
}

fn detect_grok(home: &Path) -> bool {
    home.join(".grok").is_dir() || home.join(".grok/hooks").is_dir()
}

fn detect_hermes(home: &Path) -> bool {
    home.join(".hermes").is_dir() || home.join(".hermes/config.yaml").is_file()
}

fn detect_opencode(home: &Path) -> bool {
    let opencode = opencode_config_dir(home);
    opencode.is_dir()
        || home.join(".opencode").is_dir()
        || opencode.join("plugins").join(OPENCODE_PLUGIN).is_file()
}

fn install_claude(home: &Path, exe: &Path) -> Result<()> {
    install_nested(&config::claude_spec(home), home, exe, Agent::Claude)
}

fn install_codex(home: &Path, exe: &Path) -> Result<()> {
    install_nested(&config::codex_spec(home), home, exe, Agent::Codex)
}

fn install_gemini(home: &Path, exe: &Path) -> Result<()> {
    install_nested(&config::gemini_spec(home), home, exe, Agent::Gemini)
}

fn install_copilot(home: &Path, exe: &Path) -> Result<()> {
    let command = config::hook_command(exe, Agent::Copilot)?;
    files::install_copilot(home, &command)
}

fn install_cursor(home: &Path, exe: &Path) -> Result<()> {
    let command = config::hook_command(exe, Agent::Cursor)?;
    files::install_cursor(home, &command)
}

fn install_qwen(home: &Path, exe: &Path) -> Result<()> {
    install_nested(&config::qwen_spec(home), home, exe, Agent::Qwen)
}

fn install_kiro(home: &Path, exe: &Path) -> Result<()> {
    let command = config::hook_command(exe, Agent::Kiro)?;
    files::install_kiro(home, &command)
}

fn install_crush(home: &Path, exe: &Path) -> Result<()> {
    let command = config::hook_command(exe, Agent::Crush)?;
    crush::install_crush(home, &command)
}

fn install_antigravity(home: &Path, exe: &Path) -> Result<()> {
    let command = config::hook_command(exe, Agent::Antigravity)?;
    antigravity::install(home, &command)
}

fn install_factory(home: &Path, exe: &Path) -> Result<()> {
    let command = config::hook_command(exe, Agent::Factory)?;
    factory::install(home, &command)
}

fn install_amp(home: &Path, exe: &Path) -> Result<()> {
    plugins::write_amp_plugin(home, exe)
}

fn install_grok(home: &Path, exe: &Path) -> Result<()> {
    let command = config::hook_command(exe, Agent::Grok)?;
    grok::install(home, &command)
}

fn install_hermes(home: &Path, exe: &Path) -> Result<()> {
    let command = config::hook_command(exe, Agent::Hermes)?;
    hermes::install(home, &command)
}

fn install_opencode(home: &Path, exe: &Path) -> Result<()> {
    plugins::write_opencode_plugin(home, exe)
}

fn install_nested(spec: &NestedSpec, _home: &Path, exe: &Path, agent: Agent) -> Result<()> {
    let command = config::hook_command(exe, agent)?;
    config::install_nested(spec, &command)
}

fn remove_claude(home: &Path) -> Result<Option<PathBuf>> {
    config::remove_nested(&config::claude_spec(home))
}

fn remove_codex(home: &Path) -> Result<Option<PathBuf>> {
    config::remove_nested(&config::codex_spec(home))
}

fn remove_gemini(home: &Path) -> Result<Option<PathBuf>> {
    config::remove_nested(&config::gemini_spec(home))
}

fn remove_copilot(home: &Path) -> Result<Option<PathBuf>> {
    files::remove_copilot(home)
}

fn remove_cursor(home: &Path) -> Result<Option<PathBuf>> {
    files::remove_cursor(home)
}

fn remove_qwen(home: &Path) -> Result<Option<PathBuf>> {
    config::remove_nested(&config::qwen_spec(home))
}

fn remove_kiro(home: &Path) -> Result<Option<PathBuf>> {
    files::remove_kiro(home)
}

fn remove_crush(home: &Path) -> Result<Option<PathBuf>> {
    crush::remove_crush(home)
}

fn remove_antigravity(home: &Path) -> Result<Option<PathBuf>> {
    antigravity::remove(home)
}

fn remove_factory(home: &Path) -> Result<Option<PathBuf>> {
    factory::remove(home)
}

fn remove_amp(home: &Path) -> Result<Option<PathBuf>> {
    plugins::remove_amp_plugin(home)
}

fn remove_grok(home: &Path) -> Result<Option<PathBuf>> {
    grok::remove(home)
}

fn remove_hermes(home: &Path) -> Result<Option<PathBuf>> {
    hermes::remove(home)
}

fn remove_opencode(home: &Path) -> Result<Option<PathBuf>> {
    plugins::remove_opencode_plugin(home)
}

fn health_claude(home: &Path, exe: &Path) -> Health {
    config::health_nested(&config::claude_spec(home), &exe.to_string_lossy())
}

fn health_codex(home: &Path, exe: &Path) -> Health {
    let health = config::health_nested(&config::codex_spec(home), &exe.to_string_lossy());
    match health {
        Health::Ok => match config::codex_config_disabled(home) {
            Some(reason) => Health::Disabled(reason),
            None => Health::Ok,
        },
        other => other,
    }
}

fn health_gemini(home: &Path, exe: &Path) -> Health {
    config::health_nested(&config::gemini_spec(home), &exe.to_string_lossy())
}

fn health_copilot(home: &Path, exe: &Path) -> Health {
    files::health_copilot(home, &exe.to_string_lossy())
}

fn health_cursor(home: &Path, exe: &Path) -> Health {
    files::health_cursor(home, &exe.to_string_lossy())
}

fn health_qwen(home: &Path, exe: &Path) -> Health {
    config::health_nested(&config::qwen_spec(home), &exe.to_string_lossy())
}

fn health_kiro(home: &Path, exe: &Path) -> Health {
    files::health_kiro(home, &exe.to_string_lossy())
}

fn health_crush(home: &Path, exe: &Path) -> Health {
    crush::health_crush(home, &exe.to_string_lossy())
}

fn health_antigravity(home: &Path, exe: &Path) -> Health {
    antigravity::health(home, &exe.to_string_lossy())
}

fn health_factory(home: &Path, exe: &Path) -> Health {
    factory::health(home, &exe.to_string_lossy())
}

fn health_amp(home: &Path, exe: &Path) -> Health {
    let path = plugins::amp_config_dir(home)
        .join("plugins")
        .join(plugins::AMP_PLUGIN);
    if !path.exists() {
        return Health::Missing;
    }
    if plugins::amp_plugin_is_current(&path, &exe.to_string_lossy()) {
        Health::Ok
    } else {
        Health::Stale
    }
}

fn health_grok(home: &Path, exe: &Path) -> Health {
    grok::health(home, &exe.to_string_lossy())
}

fn health_hermes(home: &Path, exe: &Path) -> Health {
    hermes::health(home, &exe.to_string_lossy())
}

fn health_opencode(home: &Path, exe: &Path) -> Health {
    let path = opencode_config_dir(home)
        .join("plugins")
        .join(OPENCODE_PLUGIN);
    if !path.exists() {
        return Health::Missing;
    }
    if plugins::plugin_is_current(&path, &exe.to_string_lossy()) {
        Health::Ok
    } else {
        Health::Stale
    }
}

fn preflight_claude(home: &Path) -> Result<()> {
    config::preflight_json(&home.join(".claude/settings.json"))
}

fn preflight_codex(home: &Path) -> Result<()> {
    config::preflight_json(&home.join(".codex/hooks.json"))
}

fn preflight_gemini(home: &Path) -> Result<()> {
    config::preflight_json(&home.join(".gemini/settings.json"))
}

fn preflight_copilot(home: &Path) -> Result<()> {
    files::preflight_copilot(home)
}

fn preflight_cursor(home: &Path) -> Result<()> {
    files::preflight_cursor(home)
}

fn preflight_qwen(home: &Path) -> Result<()> {
    config::preflight_json(&home.join(".qwen/settings.json"))
}

fn preflight_kiro(home: &Path) -> Result<()> {
    files::preflight_kiro(home)
}

fn preflight_crush(home: &Path) -> Result<()> {
    crush::preflight_crush(home)
}

fn preflight_antigravity(home: &Path) -> Result<()> {
    antigravity::preflight(home)
}

fn preflight_factory(home: &Path) -> Result<()> {
    factory::preflight(home)
}

fn preflight_amp(home: &Path) -> Result<()> {
    let path = plugins::amp_config_dir(home)
        .join("plugins")
        .join(plugins::AMP_PLUGIN);
    if path.exists() {
        let _ = fs::read_to_string(&path)?;
    }
    Ok(())
}

fn preflight_grok(home: &Path) -> Result<()> {
    grok::preflight(home)
}

fn preflight_hermes(home: &Path) -> Result<()> {
    hermes::preflight(home)
}

fn preflight_opencode(home: &Path) -> Result<()> {
    let path = opencode_config_dir(home)
        .join("plugins")
        .join(OPENCODE_PLUGIN);
    if path.exists() {
        let _ = fs::read_to_string(&path)?;
    }
    Ok(())
}
