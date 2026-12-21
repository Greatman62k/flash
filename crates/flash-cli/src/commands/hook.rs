//! `flash hook`: the pre-command entry point called by agent hooks.

use std::io::Read;
use std::path::PathBuf;

use serde_json::Value;

use crate::guard::hint;
use crate::guard::hook::{HookGuard, git_invocations};

struct Blocked {
    command: String,
    error: anyhow::Error,
}

/// Run the hook. Exit 0 allows the agent command; exit 2 blocks it with a
/// reason on stderr (Claude Code and Codex both treat exit 2 as a block).
pub fn run(_agent: Option<String>, command: Option<String>, cwd: Option<PathBuf>) -> u8 {
    match execute(command, cwd) {
        Ok(()) => 0,
        Err(Blocked { command, error }) => {
            eprintln!("flash: BLOCKED {}", display_command(&command));
            eprintln!("  reason: {}", hint::reason_text(&error));
            eprintln!("  next:   {}", hint::block_hint(&error, false));
            2
        }
    }
}

fn execute(command: Option<String>, cwd: Option<PathBuf>) -> Result<(), Blocked> {
    if let Some(command) = command {
        let cwd = cwd.unwrap_or(current_dir()?);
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
    if let Some(event) = value.get("hook_event_name").and_then(Value::as_str)
        && event != "PreToolUse"
    {
        return Ok(());
    }
    let tool = value.get("tool_name").and_then(Value::as_str);
    let Some(command) = extract_command(&value) else {
        if tool.is_some_and(is_shell_tool) {
            return Err(Blocked {
                command: "<missing command>".to_string(),
                error: anyhow::anyhow!("the hook payload has no tool_input.command"),
            });
        }
        return Ok(());
    };
    let cwd = cwd
        .or_else(|| extract_cwd(&value))
        .unwrap_or(current_dir()?);
    guard_command(command, cwd)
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

fn extract_command(value: &Value) -> Option<String> {
    for pointer in [
        "/tool_input/command",
        "/tool_input/cmd",
        "/input/command",
        "/args/command",
        "/command",
    ] {
        if let Some(command) = value.pointer(pointer).and_then(Value::as_str) {
            return Some(command.to_string());
        }
    }
    value
        .get("tool_input")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

fn extract_cwd(value: &Value) -> Option<PathBuf> {
    for pointer in [
        "/cwd",
        "/tool_input/cwd",
        "/input/cwd",
        "/workspace",
        "/worktree",
    ] {
        if let Some(cwd) = value.pointer(pointer).and_then(Value::as_str) {
            return Some(PathBuf::from(cwd));
        }
    }
    None
}

fn is_shell_tool(tool: &str) -> bool {
    matches!(
        tool,
        "Bash" | "bash" | "shell" | "exec" | "exec_command" | "local_shell" | "terminal"
    )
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
