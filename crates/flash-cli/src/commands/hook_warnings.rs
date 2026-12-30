//! The warnings an allowed call may carry.

use std::path::{Path, PathBuf};

use crate::commands::not_protected;
use crate::commands::run::{protect_before_start, unwatched_warning};
use crate::{backfill, project, service, trust};

/// A warning to pass on with an allowed command.
pub(super) struct Warning {
    pub(super) text: String,
    /// It is on stderr already.
    pub(super) said: bool,
}

/// Why nothing may change while Flash's data folder is gone: there is nowhere
/// to save to until the user sets Flash up again or removes it.
pub(super) fn since_removal() -> Option<anyhow::Error> {
    let trusted = trust::trusted_home().ok()?;
    let removed = not_protected::removed_data(&trusted.path)?;
    Some(anyhow::anyhow!(
        "{removed}. Nothing can be saved, so only reading is allowed. Tell the user; only they can run `flash setup`, or `flash uninstall` to stop using Flash"
    ))
}

/// Enrol at the agent's first tool call, not its first guarded one, so that
/// even a plain `rm` has a snapshot behind it. This never blocks.
pub(super) fn protect_here(warnings: &mut Vec<Warning>) {
    if let Ok(trusted) = trust::trusted_home()
        && let Some(removed) = not_protected::removed_data(&trusted.path)
    {
        let text = format!("{removed}. Tell the user; that is their decision.");
        eprintln!("flash: warning: {text}");
        warnings.push(Warning { text, said: true });
    }
    if let Ok(trusted) = trust::trusted_home()
        && trust::setup_complete(&trusted.path)
        && let Err(error) = protect_before_start(&trusted.path, "agent hook")
    {
        let text = format!("this project is not protected yet: {error:#}");
        eprintln!("flash: warning: {text}");
        warnings.push(Warning { text, said: true });
    }
}

/// The service warning for the current directory.
pub(super) fn unwatched_here() -> Option<&'static str> {
    trust::trusted_home()
        .ok()
        .and_then(|trusted| unwatched_warning(&trusted.path))
}

/// The Flash home and the vault of the current directory's project.
pub(super) fn vault_here() -> Option<(PathBuf, PathBuf)> {
    let home = trust::trusted_home().ok()?.path;
    let root = project::find_workspace(&std::env::current_dir().ok()?).ok()?;
    let vault = project::vault_path(&home, &root).ok()?;
    Some((home, vault))
}

/// Says that dependencies and build output are in no snapshot yet. The agent
/// would otherwise take the project for fully saved.
pub(super) fn pending_copy(home: &Path, vault: &Path) -> Option<Warning> {
    let text = backfill::warning(vault, service::daemon_is_fresh(home))?;
    Some(Warning {
        text: format!(
            "{text}. Until they are, deleting or overwriting them without a Flash snapshot first cannot be undone."
        ),
        said: false,
    })
}

pub(super) fn off_warning(root: &Path, what: &str) -> Warning {
    Warning {
        text: format!(
            "Flash protection is OFF for {}: {what} runs with no snapshot. The user can turn it back on with `flash on`.",
            root.display()
        ),
        said: false,
    }
}
