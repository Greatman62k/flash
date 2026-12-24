//! Pre-command hook support for coding agents.
//!
//! Agent hooks receive the shell command string before the agent runs it. The
//! parser below is deliberately conservative: it finds `git` invocations
//! through absolute paths, `env`, `sudo`, shells with `-c`, `eval`, command
//! chains and command substitutions, and ignores text inside quotes. False
//! positives only take an extra checkpoint; false negatives are the risk.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use crate::guard::classify::{
    Classification, Decision, Resolution, classify_resolved, is_ordinary_init_resolved,
};
use crate::guard::hint;
use crate::guard::run;
use crate::project;
use crate::trust;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitInvocation {
    pub(crate) args: Vec<OsString>,
    pub(crate) cwd: PathBuf,
}

/// Checkpoint each guarded Git command once per workspace.
pub(crate) struct HookGuard {
    seen: HashSet<PathBuf>,
    announced: bool,
}

impl HookGuard {
    pub(crate) fn new() -> Self {
        Self {
            seen: HashSet::new(),
            announced: false,
        }
    }

    pub(crate) fn guard_git(&mut self, args: &[OsString]) -> Result<()> {
        let trusted = trust::trusted_home()?;
        let home = trusted.path.clone();
        let real_git = run::read_real_git(&home)?;
        let (config, resolution, commands) = run::resolve_with_config(&real_git, args)?;
        let mut classification = match &resolution {
            Resolution::Resolved(resolved) => classify_resolved(resolved, &config, &commands),
            Resolution::ShellAlias => Classification::guard("shell alias"),
            Resolution::AliasLimit => Classification::guard("alias resolution limit"),
            Resolution::BadAlias => Classification::guard("unparseable alias"),
            Resolution::EmptyAlias => Classification::allow("empty alias"),
        };
        let resolved_args = match &resolution {
            Resolution::Resolved(resolved) => resolved.clone(),
            _ => args.to_vec(),
        };
        let globals = run::guard_context_globals(&resolved_args);
        if classification.decision == Decision::Allow
            && run::command_hook_may_run(&real_git, &globals, &resolved_args)?
        {
            classification = Classification::guard("Git hook may execute local code");
        }
        if classification.decision == Decision::Allow {
            return Ok(());
        }
        if !self.announced {
            trusted.announce_ignored();
            self.announced = true;
        }
        let root = run::find_project_root(&real_git, &globals)?;
        if root.is_none() && is_ordinary_init_resolved(&resolved_args) {
            return Ok(());
        }
        let Some(root) = root else {
            bail!("not inside a Git repository; run this command inside a repository");
        };
        if self.seen.contains(&root) {
            return Ok(());
        }
        let vault_path = project::vault_path(&home, &root)?;
        if !matches!(resolution, Resolution::Resolved(_)) {
            return Err(hint::unresolvable_alias());
        }
        if let crate::guard::linked_worktree::GitMetadataLayout::LinkedWorktree { .. } =
            crate::guard::linked_worktree::inspect(&real_git, &globals, &root)?
        {
            bail!(
                "linked-worktree command needs the Git wrapper to record branch heads; run this command through `flash run` or the `git` wrapper"
            );
        }
        match run::guarded_steps(
            &home,
            &real_git,
            &config,
            &globals,
            &resolved_args,
            &root,
            &vault_path,
            args,
        )? {
            None => {
                self.seen.insert(root);
                Ok(())
            }
            Some(_) => bail!(
                "linked-worktree command needs the Git wrapper to record branch heads; run this command through `flash run` or the `git` wrapper"
            ),
        }
    }
}

mod parse;

/// Find every Git invocation in a shell command string.
pub(crate) fn git_invocations(command: &str, cwd: &Path) -> Vec<GitInvocation> {
    parse::scan(command, cwd).git
}

/// Why an agent may not run `command`: it would switch Flash off or change its
/// saved state. This reads the command text, so it stops the plain routes and
/// not a program written to get round it.
pub(crate) fn refusal(command: &str, cwd: &Path, home: &Path) -> Option<&'static str> {
    let names = |path: &Path| path.to_str().is_some_and(|path| command.contains(path));
    let edits_state = names(&home.join("projects"))
        || names(&home.join("enrolled"))
        || (names(home) && command.contains("DISABLED"));
    (parse::scan(command, cwd).switches_off || edits_state).then_some(
        "only a person may switch Flash off or touch its saved state; ask the user to do it",
    )
}

#[cfg(test)]
#[path = "hook_tests.rs"]
mod tests;
