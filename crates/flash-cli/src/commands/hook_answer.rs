//! What `flash hook` prints back, in the form each agent reads.

use serde_json::json;

use super::Warning;
use crate::agent_hooks::{Adapter, Agent, AllowStyle, Deny};
use crate::guard::hint;

fn block_message(command: &str, error: &anyhow::Error) -> String {
    format!(
        "flash: BLOCKED {}\n  reason: {}\n  next:   {}",
        display_command(command),
        hint::reason_text(error),
        hint::block_hint(error, false)
    )
}

/// Claude Code, Codex and VS Code do not show the model the stderr of a hook
/// that allows a command. They get warnings as `systemMessage` for the user and
/// `additionalContext` for the model. Other agents get them on stderr.
///
/// `vscode` is set for Copilot's hook unless the call came from Copilot CLI.
pub(super) fn allow(adapter: &Adapter, warnings: &[Warning], vscode: bool) {
    if !warnings.is_empty() && (vscode || matches!(adapter.agent, Agent::Claude | Agent::Codex)) {
        let text = warnings
            .iter()
            .map(|warning| format!("flash: warning: {}", warning.text))
            .collect::<Vec<_>>()
            .join("\n");
        println!(
            "{}",
            json!({
                "systemMessage": text,
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "additionalContext": text
                }
            })
        );
        return;
    }
    for warning in warnings.iter().filter(|warning| !warning.said) {
        eprintln!("flash: warning: {}", warning.text);
    }
    match adapter.allow {
        AllowStyle::Silent => {}
        AllowStyle::EmptyJson => println!("{{}}"),
        AllowStyle::Permission => println!("{}", json!({ "permission": "allow" })),
        AllowStyle::Decision => println!("{}", json!({ "decision": "allow" })),
    }
}

pub(super) fn deny(adapter: &Adapter, command: &str, error: &anyhow::Error, vscode: bool) -> u8 {
    let message = block_message(command, error);
    match adapter.deny {
        Deny::Exit2Stderr => {
            eprintln!("{message}");
            2
        }
        Deny::CopilotJson => {
            let mut answer = json!({
                "permissionDecision": "deny",
                "permissionDecisionReason": message
            });
            // VS Code reads the nested form only. It is also sent when the
            // input could not be read, so that either harness refuses.
            if vscode {
                answer["hookSpecificOutput"] = json!({
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": message
                });
            }
            println!("{answer}");
            0
        }
        Deny::HermesJson => {
            println!("{}", json!({ "decision": "block", "reason": message }));
            0
        }
        Deny::GrokJson => {
            println!("{}", json!({ "decision": "deny", "reason": message }));
            0
        }
        Deny::FactoryJson => {
            println!(
                "{}",
                json!({
                    "hookSpecificOutput": {
                        "hookEventName": "PreToolUse",
                        "permissionDecision": "deny",
                        "permissionDecisionReason": message
                    }
                })
            );
            0
        }
        Deny::AntigravityJson => {
            println!("{}", json!({ "decision": "deny", "reason": message }));
            0
        }
        Deny::CursorJson => {
            println!(
                "{}",
                json!({
                    "permission": "deny",
                    "user_message": message,
                    "agent_message": message
                })
            );
            0
        }
    }
}

fn display_command(command: &str) -> String {
    let one_line: String = command
        .chars()
        .map(|ch| if ch == '\n' { ' ' } else { ch })
        .collect();
    if one_line.chars().count() > 300 {
        format!("{}…", one_line.chars().take(300).collect::<String>())
    } else {
        one_line
    }
}
