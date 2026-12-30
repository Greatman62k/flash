//! `flash hook`: the pre-command entry point called by agent hooks.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::agent_hooks::{Adapter, Agent, Payload};
use crate::guard::hook::{
    HookGuard, Terminal, at_risk_by_edit, code_refusal, edit_refusal, git_invocations, may_change,
    only_clears_the_way, patch_targets, refusal, resolve_targets, unread_commands,
};
use crate::trust;
use warnings::{
    Warning, off_warning, pending_copy, protect_here, since_removal, unwatched_here, vault_here,
};

#[path = "hook_answer.rs"]
mod answer;
#[path = "hook_deadline.rs"]
mod deadline;
#[path = "hook_home.rs"]
mod home;
#[path = "hook_reach.rs"]
mod reach;
#[path = "hook_warnings.rs"]
mod warnings;
#[path = "hook_worker.rs"]
mod worker;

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
    // Only an agent sends the call on stdin. Noted before any worker starts.
    if command.is_none() {
        remember_agent();
    }
    if let Some(code) = worker::hand_over(adapter) {
        return code;
    }
    deadline::start(adapter);
    // Cleared once the input shows that Copilot CLI sent it.
    let mut vscode = adapter.agent == Agent::Copilot;
    let result = execute(adapter, command, cwd, &mut vscode);
    // Only one answer may be printed: this one, or the deadline's.
    deadline::claim_answer();
    match result {
        Ok(warnings) => {
            answer::allow(adapter, &warnings, vscode);
            0
        }
        Err(Blocked { command, error }) => answer::deny(adapter, &command, &error, vscode),
    }
}

/// A failure here must not block the agent's command.
fn remember_agent() {
    let noted = trust::trusted_home().and_then(|home| crate::agent_process::remember(&home.path));
    if let Err(error) = noted {
        eprintln!("flash: warning: {error:#}");
    }
}

fn execute(
    adapter: &Adapter,
    command: Option<String>,
    cwd_arg: Option<PathBuf>,
    vscode: &mut bool,
) -> Result<Vec<Warning>, Blocked> {
    if let Some(command) = command {
        let cwd = cwd_arg.unwrap_or(current_dir()?);
        return guard_command(command, cwd, None);
    }
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| Blocked {
            command: "<hook input>".to_string(),
            error: error.into(),
        })?;
    worker::crash_if_asked();
    // Cursor can start its payload with a byte order mark, which is not JSON.
    let input = input.trim_start_matches('\u{feff}');
    if input.trim().is_empty() {
        return Ok(Vec::new());
    }
    let value: Value = serde_json::from_str(input).map_err(|error| Blocked {
        command: "<hook input>".to_string(),
        error: anyhow::anyhow!("invalid hook JSON: {error}"),
    })?;
    *vscode &= value.get("toolName").is_none();
    deadline::sent_by_vscode(*vscode);
    let terminal = terminal_of(adapter, &value);
    match (adapter.parse)(&value) {
        Payload::Allow => Ok(Vec::new()),
        Payload::MissingCommand => Err(Blocked {
            command: "<missing command>".to_string(),
            error: anyhow::anyhow!("the hook payload has no tool_input.command"),
        }),
        Payload::Unclear {
            label,
            input,
            cwd: payload_cwd,
        } => {
            let cwd = payload_cwd.or(cwd_arg).unwrap_or(current_dir()?);
            let cwd = enter(&label, cwd)?;
            // Typed text and program code can switch Flash off as well as a
            // command can.
            let code = value
                .pointer("/tool_input/code")
                .or_else(|| value.pointer("/toolCall/args/Script"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            if let Ok(trusted) = trust::trusted_home()
                && let Some(reason) = refusal(&input, &cwd, &trusted.path)
                    .or_else(|| code_refusal(code, &trusted.path))
            {
                return Err(Blocked {
                    command: label,
                    error: anyhow::anyhow!(reason),
                });
            }
            guard_edit(&[], "", cwd, &label)
        }
        Payload::Command {
            command,
            cwd: payload_cwd,
        } => {
            let cwd = payload_cwd.or(cwd_arg).unwrap_or(current_dir()?);
            guard_command(command, cwd, terminal)
        }
        Payload::SaveThenCommand {
            files,
            command,
            cwd: payload_cwd,
        } => {
            let cwd = payload_cwd.or(cwd_arg).unwrap_or(current_dir()?);
            save_then_guard(&files, command, cwd, terminal)
        }
        Payload::Roots { roots } => {
            let mut warnings = Vec::new();
            for root in roots {
                warnings.extend(guard_edit(&[], input, root, "edit")?);
            }
            Ok(warnings)
        }
        Payload::Patch {
            patch,
            cwd: payload_cwd,
        } => {
            let cwd = payload_cwd.or(cwd_arg).unwrap_or(current_dir()?);
            guard_edit(&patch_targets(&patch), input, cwd, "edit")
        }
        Payload::Edit {
            files,
            cwd: payload_cwd,
        } => {
            let cwd = payload_cwd.or(cwd_arg).unwrap_or(current_dir()?);
            guard_edit(&files, input, cwd, "edit")
        }
    }
}

/// Save before a call that must be saved whatever its command does, then check
/// the command like any other.
fn save_then_guard(
    files: &[PathBuf],
    command: String,
    cwd: PathBuf,
    terminal: Option<Terminal>,
) -> Result<Vec<Warning>, Blocked> {
    let cwd = enter(&command, cwd)?;
    let mut warnings = guard_edit(files, "", cwd.clone(), &command)?;
    for warning in guard_command(command, cwd, terminal)? {
        if !warnings.iter().any(|seen| seen.text == warning.text) {
            warnings.push(warning);
        }
    }
    Ok(warnings)
}

/// Move to the directory the agent's tool runs in.
fn enter(label: &str, cwd: PathBuf) -> Result<PathBuf, Blocked> {
    deadline::working_on(label);
    let base = current_dir()?;
    let cwd = if cwd.is_absolute() {
        cwd
    } else {
        base.join(cwd)
    };
    std::env::set_current_dir(&cwd).map_err(|error| Blocked {
        command: label.to_string(),
        error: anyhow::anyhow!("cannot enter working directory {}: {error}", cwd.display()),
    })?;
    Ok(cwd)
}

/// Save the projects an edit tool is about to write in.
fn guard_edit(
    files: &[PathBuf],
    written: &str,
    cwd: PathBuf,
    what: &str,
) -> Result<Vec<Warning>, Blocked> {
    let cwd = enter("this file edit", cwd)?;
    let targets = resolve_targets(files, &cwd);
    let line = match targets.as_slice() {
        [] => what.to_string(),
        [first, rest @ ..] => {
            let name = first.strip_prefix(&cwd).unwrap_or(first).display();
            match rest.len() {
                0 => format!("edit {name}"),
                more => format!("edit {name} and {more} more"),
            }
        }
    };
    deadline::working_on(&line);
    let blocked = |error| Blocked {
        command: line.clone(),
        error,
    };
    if let Ok(trusted) = trust::trusted_home()
        && let Some(reason) = edit_refusal(&targets, written, &trusted.path)
    {
        return Err(blocked(anyhow::anyhow!(reason)));
    }
    if let Some(error) = since_removal() {
        return Err(blocked(error));
    }
    let mut warnings = Vec::new();
    protect_here(&mut warnings);
    let unwatched = unwatched_here();
    let here = vault_here();
    let mut guard = HookGuard::new();
    let off = guard
        .save_before_edit(&targets, &cwd, &line)
        .map_err(blocked)?;
    warnings.extend(off.iter().map(|root| off_warning(root, "this edit")));
    let copied = home::keep(|flash| at_risk_by_edit(&targets, &cwd, flash), &line);
    warnings.extend(copied.map_err(|error| Blocked {
        command: line.clone(),
        error,
    })?);
    warnings.extend(unwatched.map(|text| Warning {
        text: text.to_string(),
        said: false,
    }));
    warnings.extend(
        here.filter(|(home, vault)| !guard.saved(home, vault))
            .and_then(|(home, vault)| pending_copy(&home, &vault)),
    );
    Ok(warnings)
}

/// The shell of a Copilot or VS Code call. It keeps its folder from one call to
/// the next, and the payload does not say which folder that is.
fn terminal_of(adapter: &Adapter, value: &Value) -> Option<Terminal> {
    let field = |a: &str, b: &str| value.get(a).or_else(|| value.get(b))?.as_str();
    // A task starts in its workspace folder, not in the shared shell.
    if adapter.agent != Agent::Copilot
        || field("tool_name", "toolName") == Some("create_and_run_task")
    {
        return None;
    }
    let home = trust::trusted_home().ok()?.path;
    // Copilot CLI names its fields in camel case and runs its own shell.
    let vscode = value.get("toolName").is_none();
    Some(Terminal::open(
        &home,
        field("session_id", "sessionId"),
        vscode,
    ))
}

fn guard_command(
    command: String,
    cwd: PathBuf,
    terminal: Option<Terminal>,
) -> Result<Vec<Warning>, Blocked> {
    let _perf_fn = flash_engine::perf::span("hook.guard_command");
    let cwd = enter(&command, cwd)?;
    if let Some(error) = unsaveable(&command) {
        return Err(Blocked { command, error });
    }
    if let Ok(trusted) = trust::trusted_home()
        && let Some(reason) = refusal(&command, &cwd, &trusted.path)
    {
        return Err(Blocked {
            command,
            error: anyhow::anyhow!(reason),
        });
    }
    // Loses nothing, and no save can succeed until it has run.
    if only_clears_the_way(&command, &cwd) {
        return Ok(Vec::new());
    }
    let mut warnings = Vec::new();
    protect_here(&mut warnings);
    // Asked here, while still in the command's own directory.
    let unwatched = unwatched_here();
    let here = vault_here();
    let mut guard = guard_invocations(&command, &cwd)?;
    // Only the guard has already said its warnings on stderr.
    let guard_spoke = guard.checkpointed();
    let off = reach::save_and_copy(&mut guard, &command, &cwd, terminal, &mut warnings)?;
    warnings.extend(unread_commands(&command, &cwd).map(|text| Warning {
        text: text.to_string(),
        said: false,
    }));
    warnings.extend(off.iter().map(|root| off_warning(root, "this command")));
    warnings.extend(guard.unprotected().iter().map(|root| Warning {
        text: format!(
            "Flash protection is OFF for {}: this Git command runs with no checkpoint. The user can turn it back on with `flash on`.",
            root.display()
        ),
        said: true,
    }));
    warnings.extend(guard.notes().iter().map(|text| Warning {
        text: text.clone(),
        said: false,
    }));
    warnings.extend(unwatched.map(|text| Warning {
        text: text.to_string(),
        said: guard_spoke,
    }));
    // A checkpoint taken just now holds everything, copied or not.
    warnings.extend(
        here.filter(|(home, vault)| !guard.saved(home, vault))
            .and_then(|(home, vault)| pending_copy(&home, &vault)),
    );
    Ok(warnings)
}

/// Why no save could cover `command`.
fn unsaveable(command: &str) -> Option<anyhow::Error> {
    may_change(command).then(since_removal).flatten()
}

/// Checkpoint before each Git invocation in the command that needs it. Lines
/// that may change files some other way are saved afterwards.
fn guard_invocations(command: &str, cwd: &Path) -> Result<HookGuard, Blocked> {
    let invocations = flash_engine::perf::time("hook.parse", || git_invocations(command, cwd));
    let mut guard = HookGuard::new();
    for invocation in invocations {
        std::env::set_current_dir(&invocation.cwd).map_err(|error| Blocked {
            command: command.to_string(),
            error: anyhow::anyhow!(
                "cannot enter working directory {}: {error}",
                invocation.cwd.display()
            ),
        })?;
        guard
            .guard_git(&invocation.args, invocation.wrapped)
            .map_err(|error| Blocked {
                command: command.to_string(),
                error,
            })?;
    }
    Ok(guard)
}

fn current_dir() -> Result<PathBuf, Blocked> {
    std::env::current_dir().map_err(|error| Blocked {
        command: "<hook input>".to_string(),
        error: error.into(),
    })
}
