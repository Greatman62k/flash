//! `flash hook`: the pre-command entry point called by agent hooks.

use std::io::Read;
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::agent_hooks::{Adapter, Agent, AllowStyle, Deny, Payload};
use crate::commands::run::protect_before_start;
use crate::guard::hint;
use crate::guard::hook::{HookGuard, git_invocations, refusal};
use crate::trust;

struct Blocked {
    command: String,
    error: anyhow::Error,
}

/// Run the hook. The adapter decides how to answer allow and deny: most agents
/// treat exit 2 as a block with stderr as the reason; some require a JSON
/// decision on stdout with exit 0.
pub fn run(agent: Option<String>, command: Option<String>, cwd: Option<PathBuf>) -> u8 {
    let adapter = agent
        .as_deref()
        .and_then(Agent::from_id)
        .unwrap_or(Agent::Claude)
        .adapter();
    match execute(adapter, command, cwd) {
        Ok(()) => {
            render_allow(adapter.allow);
            0
        }
        Err(Blocked { command, error }) => render_deny(adapter, &command, &error),
    }
}

fn execute(
    adapter: &Adapter,
    command: Option<String>,
    cwd_arg: Option<PathBuf>,
) -> Result<(), Blocked> {
    if let Some(command) = command {
        let cwd = cwd_arg.unwrap_or(current_dir()?);
        return guard_command(command, cwd);
    }
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| Blocked {
            command: "<hook input>".to_string(),
            error: error.into(),
        })?;
    if input.trim().is_empty() {
        return Ok(());
    }
    let value: Value = serde_json::from_str(&input).map_err(|error| Blocked {
        command: "<hook input>".to_string(),
        error: anyhow::anyhow!("invalid hook JSON: {error}"),
    })?;
    match (adapter.parse)(&value) {
        Payload::Allow => Ok(()),
        Payload::MissingCommand => Err(Blocked {
            command: "<missing command>".to_string(),
            error: anyhow::anyhow!("the hook payload has no tool_input.command"),
        }),
        Payload::Command {
            command,
            cwd: payload_cwd,
        } => {
            let cwd = payload_cwd.or(cwd_arg).unwrap_or(current_dir()?);
            guard_command(command, cwd)
        }
    }
}

fn guard_command(command: String, cwd: PathBuf) -> Result<(), Blocked> {
    let base = current_dir()?;
    let cwd = if cwd.is_absolute() {
        cwd
    } else {
        base.join(cwd)
    };
    std::env::set_current_dir(&cwd).map_err(|error| Blocked {
        command: command.clone(),
        error: anyhow::anyhow!("cannot enter working directory {}: {error}", cwd.display()),
    })?;
    if let Ok(trusted) = trust::trusted_home()
        && let Some(reason) = refusal(&command, &cwd, &trusted.path)
    {
        return Err(Blocked {
            command,
            error: anyhow::anyhow!(reason),
        });
    }
    // Enrol at the agent's first shell command, not its first guarded one, so
    // that even a plain `rm` has a snapshot behind it. This never blocks.
    if let Ok(trusted) = trust::trusted_home()
        && trust::setup_complete(&trusted.path)
        && let Err(error) = protect_before_start(&trusted.path, "agent hook")
    {
        eprintln!("flash: warning: this project is not protected yet: {error:#}");
    }
    let invocations = git_invocations(&command, &cwd);
    if invocations.is_empty() {
        return Ok(());
    }
    let mut guard = HookGuard::new();
    for invocation in invocations {
        std::env::set_current_dir(&invocation.cwd).map_err(|error| Blocked {
            command: command.clone(),
            error: anyhow::anyhow!(
                "cannot enter working directory {}: {error}",
                invocation.cwd.display()
            ),
        })?;
        guard.guard_git(&invocation.args).map_err(|error| Blocked {
            command: command.clone(),
            error,
        })?;
    }
    Ok(())
}

fn current_dir() -> Result<PathBuf, Blocked> {
    std::env::current_dir().map_err(|error| Blocked {
        command: "<hook input>".to_string(),
        error: error.into(),
    })
}

fn block_message(command: &str, error: &anyhow::Error) -> String {
    format!(
        "flash: BLOCKED {}\n  reason: {}\n  next:   {}",
        display_command(command),
        hint::reason_text(error),
        hint::block_hint(error, false)
    )
}

fn render_allow(allow: AllowStyle) {
    match allow {
        AllowStyle::Silent => {}
        AllowStyle::EmptyJson => println!("{{}}"),
        AllowStyle::Permission => println!("{}", json!({ "permission": "allow" })),
    }
}

fn render_deny(adapter: &Adapter, command: &str, error: &anyhow::Error) -> u8 {
    let message = block_message(command, error);
    match adapter.deny {
        Deny::Exit2Stderr => {
            eprintln!("{message}");
            2
        }
        Deny::CopilotJson => {
            println!(
                "{}",
                json!({
                    "permissionDecision": "deny",
                    "permissionDecisionReason": message
                })
            );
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
