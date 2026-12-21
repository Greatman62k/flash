//! The adapter table: one row per coding agent.
//!
//! The classifier, checkpoint logic and fail-open/fail-closed rules are shared.
//! Each row only says how to find the agent, where its hook lives, how to parse
//! its payload and how to answer "deny".

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde_json::Value;

use super::Agent;
use super::agents::*;
use super::payload::{self, Payload};
use super::plugins;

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
        name: "Kiro CLI v3",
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
        docs_url: "https://docs.factory.ai/harness/hooks",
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
