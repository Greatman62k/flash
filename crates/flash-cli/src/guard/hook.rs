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
use crate::guard::worktree_add;
use crate::project;
use crate::trust;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitInvocation {
    pub(crate) args: Vec<OsString>,
    pub(crate) cwd: PathBuf,
    /// A plain `git` in a shell under `flash run`, which finds the wrapper.
    pub(crate) wrapped: bool,
}

/// Checkpoint each guarded Git command once per workspace.
pub(crate) struct HookGuard {
    seen: HashSet<PathBuf>,
    announced: bool,
    unprotected: Vec<PathBuf>,
    notes: Vec<String>,
}

impl HookGuard {
    pub(crate) fn new() -> Self {
        Self {
            seen: HashSet::new(),
            announced: false,
            unprotected: Vec::new(),
            notes: Vec::new(),
        }
    }

    /// Whether any command so far was checkpointed.
    pub(crate) fn checkpointed(&self) -> bool {
        !self.seen.is_empty()
    }

    /// Whether this command already checkpointed the project kept in `vault`.
    pub(crate) fn saved(&self, home: &Path, vault: &Path) -> bool {
        self.seen
            .iter()
            .any(|root| project::vault_path(home, root).is_ok_and(|path| path == vault))
    }

    /// Projects where a guarded command goes ahead with protection off.
    pub(crate) fn unprotected(&self) -> &[PathBuf] {
        &self.unprotected
    }

    /// What an allowed command should be told about its new worktrees.
    pub(crate) fn notes(&self) -> &[String] {
        &self.notes
    }

    /// `wrapped` says the wrapper runs this command too, so what only the
    /// wrapper can do is left to it.
    pub(crate) fn guard_git(&mut self, args: &[OsString], wrapped: bool) -> Result<()> {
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
        let vault_path = project::vault_path(&home, &root)?;
        // Before the shortcut below: each command writes its own files.
        if matches!(resolution, Resolution::Resolved(_)) {
            crate::guard::outside::keep(&home, &real_git, &resolved_args, &root)?;
        }
        if self.seen.contains(&root) {
            // The project is saved already; a later `worktree add` still has a
            // destination of its own to check.
            worktree_add::outside_destination(&home, &globals, &root, &resolved_args)?;
            self.notes.extend(worktree_add::note(
                &home,
                &globals,
                &root,
                &vault_path,
                &resolved_args,
            ));
            return Ok(());
        }
        if !matches!(resolution, Resolution::Resolved(_)) {
            return Err(hint::unresolvable_alias());
        }
        if let crate::guard::linked_worktree::GitMetadataLayout::LinkedWorktree { .. } =
            crate::guard::linked_worktree::inspect(&real_git, &globals, &root)?
        {
            if wrapped {
                return Ok(());
            }
            bail!(
                "linked-worktree command needs the Git wrapper to record branch heads; run this command through `flash run` or the `git` wrapper"
            );
        }
        let off = project::is_disabled(&vault_path);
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
                self.notes.extend(worktree_add::note(
                    &home,
                    &globals,
                    &root,
                    &vault_path,
                    &resolved_args,
                ));
                if off {
                    self.unprotected.push(root.clone());
                }
                self.seen.insert(root);
                Ok(())
            }
            Some(_) => bail!(
                "linked-worktree command needs the Git wrapper to record branch heads; run this command through `flash run` or the `git` wrapper"
            ),
        }
    }
}

mod copy;
mod elsewhere;
mod fresh_script;
mod gather;
mod jumps;
mod live_shells;
mod make;
mod makefile;
mod package_scripts;
mod parse;
mod patch;
mod programs;
mod remote;
mod save;
mod scripts;
mod settings;
mod special;
mod stuck;
mod switch_off;
mod terminal;
mod uncovered;

pub(crate) use elsewhere::{Line, elsewhere, of_terminals};
pub(crate) use fresh_script::unread_commands;
pub(crate) use gather::{Gathered, gather, gather_files};
pub(crate) use live_shells::Live;
pub(crate) use patch::{edit_refusal, patch_targets, resolve_targets};
pub(crate) use save::{AGENT_PREFIX, label as home_label};
pub(crate) use scripts::{Script, scripts_run};
pub(crate) use special::{clears_the_way, only_clears_the_way};
pub(crate) use terminal::Terminal;
pub(crate) use uncovered::{AtRisk, at_risk_by_edit, at_risk_by_lines, at_risk_by_targets};

/// Find every Git invocation in a shell command string.
pub(crate) fn git_invocations(command: &str, cwd: &Path) -> Vec<GitInvocation> {
    parse::scan(command, cwd).git
}

/// Whether `command` may change files, Git commands included.
pub(crate) fn may_change(command: &str) -> bool {
    parse::may_change(command)
}

/// Why an agent may not run `command`: it would switch Flash off or change its
/// saved state. This reads the command text, so it stops the plain routes and
/// not a program written to get round it.
pub(crate) fn refusal(command: &str, cwd: &Path, home: &Path) -> Option<&'static str> {
    // A heredoc no shell reads is a file's or a message's text.
    if parse::runs_decoded(&fresh_script::without_text(command), cwd) {
        return Some(DECODED);
    }
    let names = |path: &Path| path.to_str().is_some_and(|path| command.contains(path));
    let edits_state = names(&home.join("projects"))
        || names(&home.join("enrolled"))
        || names(&home.join(crate::enrolled_marks::INSIDE))
        || crate::enrolled_marks::dir().is_some_and(|dir| names(&dir))
        || (names(home) && command.contains("DISABLED"));
    let takes_apart = || {
        if parse::is_read_only(command) {
            return false;
        }
        let line = switch_off::without_data(command);
        let protected = switch_off::Protected::load(home);
        switch_off::line_switches_off(&protected, &parse::scan(&line, cwd), &line)
    };
    (parse::scan(command, cwd).switches_off || edits_state || takes_apart()).then_some(PERSON_ONLY)
}

/// What a line writes and may run, each with a folder it could run in.
pub(crate) fn written_lines(command: &str, cwd: &Path) -> Vec<(String, PathBuf)> {
    parse::written_lines(command, cwd)
}

/// Why an agent may not run this program code, which is not a shell line.
pub(crate) fn code_refusal(code: &str, home: &Path) -> Option<&'static str> {
    switch_off::Protected::load(home)
        .named_in(code)
        .then_some(PERSON_ONLY)
}

const PERSON_ONLY: &str = "only a person may switch Flash off, or change its hooks and saved state; ask the user to do it";

const DECODED: &str = "this line hands decoded text to a shell, so nobody can read what would run. Decode it into a file in one command, read the file, then run it in a separate command";

#[cfg(test)]
#[path = "hook_tests.rs"]
mod tests;
