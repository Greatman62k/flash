//! Per-agent detection, install, remove, doctor and preflight functions.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;

use super::adapters::{Health, opencode_config_dir};
use super::config::{self, NestedSpec};
use super::plugins;
use super::{Agent, OPENCODE_PLUGIN};
use super::{
    antigravity, claude_settings, codex_config, copilot, crush, factory, files, grok, hermes,
    kiro_agents, vscode,
};

pub(super) fn detect_claude(home: &Path) -> bool {
    home.join(".claude").is_dir() || home.join(".claude/settings.json").is_file()
}

pub(super) fn detect_codex(home: &Path) -> bool {
    home.join(".codex").is_dir() || home.join(".codex/hooks.json").is_file()
}

pub(super) fn detect_gemini(home: &Path) -> bool {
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

pub(super) fn detect_copilot(home: &Path) -> bool {
    let dir = copilot::copilot_config_dir(home);
    dir.is_dir()
        || dir.join("hooks").join(copilot::COPILOT_PLUGIN).is_file()
        || dir.join("settings.json").is_file()
        || vscode::installed(home)
}

pub(super) fn detect_cursor(home: &Path) -> bool {
    home.join(".cursor").is_dir() || home.join(".cursor/hooks.json").is_file()
}

pub(super) fn detect_qwen(home: &Path) -> bool {
    home.join(".qwen").is_dir() || home.join(".qwen/settings.json").is_file()
}

pub(super) fn detect_kiro(home: &Path) -> bool {
    home.join(".kiro").is_dir() || home.join(".kiro/hooks").is_dir()
}

pub(super) fn detect_crush(home: &Path) -> bool {
    let dir = crush::crush_config_dir(home);
    dir.is_dir() || crush::crushrc_path(home).is_file()
}

pub(super) fn detect_antigravity(home: &Path) -> bool {
    let dir = home.join(".gemini");
    dir.join("config").is_dir()
        || dir.join("antigravity").is_dir()
        || dir.join("antigravity-cli").is_dir()
        || dir.join("antigravity-ide").is_dir()
}

pub(super) fn detect_factory(home: &Path) -> bool {
    home.join(".factory").is_dir() || home.join(".factory/hooks.json").is_file()
}

pub(super) fn detect_amp(home: &Path) -> bool {
    let dir = plugins::amp_config_dir(home);
    dir.is_dir() || dir.join("plugins").join(plugins::AMP_PLUGIN).is_file()
}

pub(super) fn detect_grok(home: &Path) -> bool {
    home.join(".grok").is_dir() || home.join(".grok/hooks").is_dir()
}

pub(super) fn detect_hermes(home: &Path) -> bool {
    home.join(".hermes").is_dir() || home.join(".hermes/config.yaml").is_file()
}

pub(super) fn detect_opencode(home: &Path) -> bool {
    let opencode = opencode_config_dir(home);
    opencode.is_dir()
        || home.join(".opencode").is_dir()
        || opencode.join("plugins").join(OPENCODE_PLUGIN).is_file()
}

pub(super) fn install_claude(home: &Path, exe: &Path) -> Result<()> {
    install_nested(&config::claude_spec(home), home, exe, Agent::Claude)
}

pub(super) fn install_codex(home: &Path, exe: &Path) -> Result<()> {
    install_nested(&config::codex_spec(home), home, exe, Agent::Codex)?;
    codex_config::disable_typing(home)
}

pub(super) fn install_gemini(home: &Path, exe: &Path) -> Result<()> {
    install_nested(&config::gemini_spec(home), home, exe, Agent::Gemini)
}

pub(super) fn install_copilot(home: &Path, exe: &Path) -> Result<()> {
    let command = config::hook_command(exe, Agent::Copilot)?;
    copilot::install_copilot(home, &command)
}

pub(super) fn install_cursor(home: &Path, exe: &Path) -> Result<()> {
    let command = config::hook_command(exe, Agent::Cursor)?;
    files::install_cursor(home, &command)
}

pub(super) fn install_qwen(home: &Path, exe: &Path) -> Result<()> {
    install_nested(&config::qwen_spec(home), home, exe, Agent::Qwen)
}

pub(super) fn install_kiro(home: &Path, exe: &Path) -> Result<()> {
    let command = config::hook_command(exe, Agent::Kiro)?;
    kiro_agents::install(home, &command)
}

pub(super) fn install_crush(home: &Path, exe: &Path) -> Result<()> {
    let command = config::hook_command(exe, Agent::Crush)?;
    crush::install_crush(home, &command)
}

pub(super) fn install_antigravity(home: &Path, exe: &Path) -> Result<()> {
    let command = config::hook_command(exe, Agent::Antigravity)?;
    antigravity::install(home, &command)
}

pub(super) fn install_factory(home: &Path, exe: &Path) -> Result<()> {
    let command = config::hook_command(exe, Agent::Factory)?;
    factory::install(home, &command)
}

pub(super) fn install_amp(home: &Path, exe: &Path) -> Result<()> {
    plugins::write_amp_plugin(home, exe)
}

pub(super) fn install_grok(home: &Path, exe: &Path) -> Result<()> {
    let command = config::hook_command(exe, Agent::Grok)?;
    grok::install(home, &command)
}

pub(super) fn install_hermes(home: &Path, exe: &Path) -> Result<()> {
    hermes::install(home, exe)
}

pub(super) fn install_opencode(home: &Path, exe: &Path) -> Result<()> {
    plugins::write_opencode_plugin(home, exe)
}

pub(super) fn install_nested(
    spec: &NestedSpec,
    _home: &Path,
    exe: &Path,
    agent: Agent,
) -> Result<()> {
    let command = config::hook_command(exe, agent)?;
    config::install_nested(spec, &command)
}

pub(super) fn remove_claude(home: &Path) -> Result<Option<PathBuf>> {
    config::remove_nested(&config::claude_spec(home))
}

pub(super) fn remove_codex(home: &Path) -> Result<Option<PathBuf>> {
    let hooks = config::remove_nested(&config::codex_spec(home))?;
    let settings = codex_config::restore_typing(home)?;
    Ok(hooks.or(settings))
}

pub(super) fn remove_gemini(home: &Path) -> Result<Option<PathBuf>> {
    config::remove_nested(&config::gemini_spec(home))
}

pub(super) fn remove_copilot(home: &Path) -> Result<Option<PathBuf>> {
    copilot::remove_copilot(home)
}

pub(super) fn remove_cursor(home: &Path) -> Result<Option<PathBuf>> {
    files::remove_cursor(home)
}

pub(super) fn remove_qwen(home: &Path) -> Result<Option<PathBuf>> {
    config::remove_nested(&config::qwen_spec(home))
}

pub(super) fn remove_kiro(home: &Path) -> Result<Option<PathBuf>> {
    kiro_agents::remove(home)
}

pub(super) fn remove_crush(home: &Path) -> Result<Option<PathBuf>> {
    crush::remove_crush(home)
}

pub(super) fn remove_antigravity(home: &Path) -> Result<Option<PathBuf>> {
    antigravity::remove(home)
}

pub(super) fn remove_factory(home: &Path) -> Result<Option<PathBuf>> {
    factory::remove(home)
}

pub(super) fn remove_amp(home: &Path) -> Result<Option<PathBuf>> {
    plugins::remove_amp_plugin(home)
}

pub(super) fn remove_grok(home: &Path) -> Result<Option<PathBuf>> {
    grok::remove(home)
}

pub(super) fn remove_hermes(home: &Path) -> Result<Option<PathBuf>> {
    hermes::remove(home)
}

pub(super) fn remove_opencode(home: &Path) -> Result<Option<PathBuf>> {
    plugins::remove_opencode_plugin(home)
}

pub(super) fn health_claude(home: &Path, exe: &Path) -> Health {
    match config::health_nested(&config::claude_spec(home), &exe.to_string_lossy()) {
        health @ (Health::Ok | Health::Outdated(_)) => {
            claude_settings::blocking(home).unwrap_or(health)
        }
        health => health,
    }
}

pub(super) fn health_codex(home: &Path, exe: &Path) -> Health {
    let health = config::health_nested(&config::codex_spec(home), &exe.to_string_lossy());
    match health {
        Health::Ok => match config::codex_config_disabled(home) {
            Some(reason) => Health::Disabled(reason),
            None => match codex_config::typing_allowed(home) {
                Some(reason) => Health::Gap(reason),
                None => Health::Ok,
            },
        },
        other => other,
    }
}

pub(super) fn health_gemini(home: &Path, exe: &Path) -> Health {
    config::health_nested(&config::gemini_spec(home), &exe.to_string_lossy())
}

pub(super) fn health_copilot(home: &Path, exe: &Path) -> Health {
    copilot::health_copilot(home, &exe.to_string_lossy())
}

pub(super) fn health_cursor(home: &Path, exe: &Path) -> Health {
    files::health_cursor(home, &exe.to_string_lossy())
}

pub(super) fn health_qwen(home: &Path, exe: &Path) -> Health {
    config::health_nested(&config::qwen_spec(home), &exe.to_string_lossy())
}

pub(super) fn health_kiro(home: &Path, exe: &Path) -> Health {
    kiro_agents::health(home, &exe.to_string_lossy())
}

pub(super) fn health_crush(home: &Path, exe: &Path) -> Health {
    crush::health_crush(home, &exe.to_string_lossy())
}

pub(super) fn health_antigravity(home: &Path, exe: &Path) -> Health {
    antigravity::health(home, &exe.to_string_lossy())
}

pub(super) fn health_factory(home: &Path, exe: &Path) -> Health {
    factory::health(home, &exe.to_string_lossy())
}

pub(super) fn health_amp(home: &Path, exe: &Path) -> Health {
    let path = plugins::amp_config_dir(home)
        .join("plugins")
        .join(plugins::AMP_PLUGIN);
    if !path.exists() {
        return Health::Missing;
    }
    plugins::amp_health(&path, &exe.to_string_lossy())
}

pub(super) fn health_grok(home: &Path, exe: &Path) -> Health {
    grok::health(home, &exe.to_string_lossy())
}

pub(super) fn health_hermes(home: &Path, exe: &Path) -> Health {
    hermes::health(home, &exe.to_string_lossy())
}

pub(super) fn health_opencode(home: &Path, exe: &Path) -> Health {
    let path = opencode_config_dir(home)
        .join("plugins")
        .join(OPENCODE_PLUGIN);
    if !path.exists() {
        return Health::Missing;
    }
    plugins::opencode_health(&path, &exe.to_string_lossy())
}

pub(super) fn preflight_claude(home: &Path) -> Result<()> {
    config::preflight_json(&home.join(".claude/settings.json"))
}

pub(super) fn preflight_codex(home: &Path) -> Result<()> {
    config::preflight_json(&home.join(".codex/hooks.json"))
}

pub(super) fn preflight_gemini(home: &Path) -> Result<()> {
    config::preflight_json(&home.join(".gemini/settings.json"))
}

pub(super) fn preflight_copilot(home: &Path) -> Result<()> {
    copilot::preflight_copilot(home)
}

pub(super) fn preflight_cursor(home: &Path) -> Result<()> {
    files::preflight_cursor(home)
}

pub(super) fn preflight_qwen(home: &Path) -> Result<()> {
    config::preflight_json(&home.join(".qwen/settings.json"))
}

pub(super) fn preflight_kiro(home: &Path) -> Result<()> {
    files::preflight_kiro_v3(home)
}

pub(super) fn preflight_crush(home: &Path) -> Result<()> {
    crush::preflight_crush(home)
}

pub(super) fn preflight_antigravity(home: &Path) -> Result<()> {
    antigravity::preflight(home)
}

pub(super) fn preflight_factory(home: &Path) -> Result<()> {
    factory::preflight(home)
}

pub(super) fn preflight_amp(home: &Path) -> Result<()> {
    let path = plugins::amp_config_dir(home)
        .join("plugins")
        .join(plugins::AMP_PLUGIN);
    if path.exists() {
        let _ = fs::read_to_string(&path)?;
    }
    Ok(())
}

pub(super) fn preflight_grok(home: &Path) -> Result<()> {
    grok::preflight(home)
}

pub(super) fn preflight_hermes(home: &Path) -> Result<()> {
    hermes::preflight(home)
}

pub(super) fn preflight_opencode(home: &Path) -> Result<()> {
    let path = opencode_config_dir(home)
        .join("plugins")
        .join(OPENCODE_PLUGIN);
    if path.exists() {
        let _ = fs::read_to_string(&path)?;
    }
    Ok(())
}
