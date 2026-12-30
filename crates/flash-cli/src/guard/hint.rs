//! The reason and next step printed under a BLOCKED line.
//!
//! A caller with no terminal is usually an agent. It must learn why Git was
//! blocked, but it must not be handed a way round Flash: `allow-once`, `off`
//! and running the real tool directly are for a person to decide.

use std::fmt;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Error;

/// Git keeps this repository's data outside the project directory (a linked
/// worktree or a submodule), so a checkpoint of the project cannot cover it.
#[derive(Debug)]
pub(super) struct ExternalGitMetadata {
    pub(super) root: PathBuf,
    pub(super) git_dir: PathBuf,
    pub(super) main_workspace: Option<PathBuf>,
}

impl fmt::Display for ExternalGitMetadata {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(main_workspace) = &self.main_workspace {
            write!(
                f,
                "Git metadata for linked worktree {} lives outside the project at {} and is shared with main repository {}; Flash cannot checkpoint this command in a linked worktree (it can delete objects or other branches, or is not one Flash can undo there)",
                self.root.display(),
                self.git_dir.display(),
                main_workspace.display()
            )
        } else {
            write!(
                f,
                "Git metadata for {} lives outside the project at {}; Flash cannot checkpoint linked worktrees or submodules yet",
                self.root.display(),
                self.git_dir.display()
            )
        }
    }
}

impl std::error::Error for ExternalGitMetadata {}

/// A guarded command in a linked worktree needs the main repository protected
/// too (the pair is two snapshots), and it is not. The guard never enrols it:
/// that would create a vault, a watched tree and a record for a directory the
/// person never ran Flash in, and would override a main repository that was
/// switched off on purpose.
#[derive(Debug)]
pub(super) struct PartnerUnavailable {
    pub(super) root: PathBuf,
    pub(super) main_workspace: PathBuf,
    pub(super) off: bool,
}

impl fmt::Display for PartnerUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = if self.off {
            "has Flash protection switched off"
        } else {
            "is not protected by Flash"
        };
        write!(
            f,
            "linked worktree {} shares its Git data with main repository {}, which {state}; a command here is only recoverable when both are checkpointed",
            self.root.display(),
            self.main_workspace.display()
        )
    }
}

impl std::error::Error for PartnerUnavailable {}

/// Flash enrolled this project, but its vault is gone. Enrolling it again would
/// run the command with the earlier checkpoints lost, so the command is blocked.
#[derive(Debug)]
pub(crate) struct VaultMissing {
    pub(crate) root: PathBuf,
    pub(crate) vault: PathBuf,
}

impl fmt::Display for VaultMissing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} was protected by Flash, but its vault {} is gone, so the earlier history is lost",
            self.root.display(),
            self.vault.display()
        )
    }
}

impl std::error::Error for VaultMissing {}

/// The hook was still working when its own deadline passed.
#[derive(Debug)]
pub(crate) struct TooSlow {
    pub(crate) after: Duration,
    pub(crate) folder: PathBuf,
}

impl fmt::Display for TooSlow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Flash was still working in {} after {} s; the agent would soon stop waiting and could run this unsaved",
            self.folder.display(),
            self.after.as_secs()
        )
    }
}

impl std::error::Error for TooSlow {}

/// An alias that cannot be resolved to a known Git command.
pub(super) fn unresolvable_alias() -> Error {
    anyhow::anyhow!("alias cannot be resolved safely, so Flash cannot checkpoint this command")
}

/// The whole error chain on one line: the outer context, then every cause.
pub(crate) fn reason_text(error: &Error) -> String {
    format!("{error:#}")
}

/// A person is at a terminal only when both stdin and stderr are terminals and
/// `flash allow-once` could ask them (a controlling terminal exists). A caller
/// holding a terminal as stdin and stderr but with no controlling terminal would
/// be refused by `allow-once`, so it is not offered.
pub(crate) fn caller_is_interactive() -> bool {
    // `allow-once` would refuse an agent, terminal or not.
    !crate::confirm::agent_session()
        && is_interactive(
            std::io::stdin().is_terminal(),
            std::io::stderr().is_terminal(),
            crate::confirm::terminal_available,
        )
}

fn is_interactive(stdin_tty: bool, stderr_tty: bool, can_confirm: impl FnOnce() -> bool) -> bool {
    stdin_tty && stderr_tty && can_confirm()
}

/// What to do next, worded for whoever is reading the block.
pub(crate) fn block_hint(error: &Error, interactive: bool) -> &'static str {
    match (kind_of(error), interactive) {
        (Kind::LowDisk, true) => "free space, or run `flash allow-once`",
        (Kind::LowDisk, false) => {
            "free disk space and retry; if it keeps failing, tell the user why it was blocked and let them decide"
        }
        (Kind::VaultLimit, true) => {
            "raise or remove the limit with `flash limit` (it is MAX_BYTES in the vault directory), or run `flash allow-once` to run this command once without a checkpoint"
        }
        (Kind::VaultLimit, false) => {
            "tell the user this project's Flash vault is at its size limit (MAX_BYTES in the vault directory); they can raise or remove it with `flash limit`, which is their decision. Do not work around Flash"
        }
        (Kind::Unsaveable, true) => {
            "move the file out of the project, or fix its size or permissions, or run `flash allow-once` to run this command once without a checkpoint"
        }
        (Kind::Unsaveable, false) => {
            "tell the user which project file cannot be saved; if they agree, `mv -n FILE NEW_NAME` out of the project on the same disk may run; a locked folder is theirs to unlock. Do not work around Flash"
        }
        (Kind::ExternalMetadata, true) => {
            "Flash cannot checkpoint this command in linked worktrees or submodules; run it from the main repository, or run `flash allow-once` to run it once without a checkpoint"
        }
        (Kind::ExternalMetadata, false) => {
            "Flash cannot checkpoint this command in linked worktrees or submodules, so this stays blocked; tell the user and let them decide. Do not work around Flash"
        }
        (Kind::PartnerUnavailable, true) => {
            "run `flash on` in the main repository, or run `flash allow-once` here to run this command once without a checkpoint"
        }
        (Kind::PartnerUnavailable, false) => {
            "tell the user the main repository this worktree belongs to is not protected by Flash; `flash on` there would fix it, and that is their decision. Do not work around Flash"
        }
        (Kind::VaultMissing, true) => {
            "run `flash on` to start a new vault; the earlier history is lost and cannot be recovered"
        }
        (Kind::VaultMissing, false) => {
            "tell the user this project's Flash vault was deleted and its earlier history is lost; `flash on` would start a new vault, and that is their decision. Do not work around Flash"
        }
        (Kind::WorkspaceChanging, true) => {
            "something is still writing to the project; pause the build, dev server or watcher and retry, or run `flash allow-once`"
        }
        (Kind::WorkspaceChanging, false) => {
            "something is still writing to the project; pause the build, dev server or watcher and retry; if it keeps failing, tell the user why it was blocked"
        }
        (Kind::TooSlow, true) => {
            "run `flash on` in the project, which has no time limit, then retry"
        }
        (Kind::TooSlow, false) => {
            "retry once; if it is refused again, ask the user to run `flash on` in that folder from a terminal, which has no time limit. Do not work around Flash"
        }
        (Kind::Other, true) => "fix the problem and retry, or run `flash allow-once`",
        (Kind::Other, false) => {
            "fix the problem and retry; if it keeps failing, tell the user why it was blocked and let them decide. Do not work around Flash"
        }
    }
}

/// What to do next for a blocked `rm` or `mv` under `flash run`.
pub(crate) fn shim_hint(interactive: bool) -> &'static str {
    if interactive {
        "fix the problem or run the real tool directly"
    } else {
        "fix the problem and retry; if it keeps failing, tell the user why it was blocked and let them decide. Do not work around Flash"
    }
}

enum Kind {
    LowDisk,
    VaultLimit,
    Unsaveable,
    ExternalMetadata,
    PartnerUnavailable,
    VaultMissing,
    WorkspaceChanging,
    TooSlow,
    Other,
}

fn kind_of(error: &Error) -> Kind {
    for cause in error.chain() {
        if let Some(engine) = cause.downcast_ref::<flash_engine::Error>() {
            match engine {
                flash_engine::Error::LowDiskSpace { .. } => return Kind::LowDisk,
                flash_engine::Error::VaultOverLimit { .. }
                | flash_engine::Error::SaveCrossedLimit { .. }
                | flash_engine::Error::InvalidVaultLimit { .. } => return Kind::VaultLimit,
                flash_engine::Error::SparseFile { .. } => return Kind::Unsaveable,
                flash_engine::Error::WorkspaceChanged { .. } => return Kind::WorkspaceChanging,
                error if error.is_denied() => return Kind::Unsaveable,
                _ => {}
            }
        }
        if cause.downcast_ref::<ExternalGitMetadata>().is_some() {
            return Kind::ExternalMetadata;
        }
        if cause.downcast_ref::<PartnerUnavailable>().is_some() {
            return Kind::PartnerUnavailable;
        }
        if cause.downcast_ref::<TooSlow>().is_some() {
            return Kind::TooSlow;
        }
        if cause.downcast_ref::<VaultMissing>().is_some() {
            return Kind::VaultMissing;
        }
    }
    Kind::Other
}

#[cfg(test)]
mod tests {
    use super::*;

    fn external() -> Error {
        Error::from(ExternalGitMetadata {
            root: PathBuf::from("/work/wt"),
            git_dir: PathBuf::from("/work/main/.git/worktrees/wt"),
            main_workspace: None,
        })
    }

    fn partner_unavailable() -> Error {
        Error::from(PartnerUnavailable {
            root: PathBuf::from("/work/wt"),
            main_workspace: PathBuf::from("/work/main"),
            off: true,
        })
    }

    #[test]
    fn an_unprotected_main_repository_names_both_checkouts_and_the_fix() {
        let reason = reason_text(&partner_unavailable().context("outer"));
        assert!(reason.contains("/work/wt"), "{reason}");
        assert!(reason.contains("/work/main"), "{reason}");
        assert!(reason.contains("switched off"), "{reason}");
        assert!(block_hint(&partner_unavailable(), true).contains("flash on"));
        assert!(block_hint(&partner_unavailable(), false).contains("flash on"));
    }

    fn vault_missing() -> Error {
        Error::from(VaultMissing {
            root: PathBuf::from("/work/repo"),
            vault: PathBuf::from("/home/u/flash/projects/abc"),
        })
    }

    #[test]
    fn a_missing_vault_names_the_path_and_the_lost_history() {
        let reason = reason_text(&vault_missing().context("outer"));
        assert!(reason.contains("/home/u/flash/projects/abc"), "{reason}");
        assert!(reason.contains("earlier history is lost"), "{reason}");
    }

    #[test]
    fn a_missing_vault_never_offers_allow_once() {
        for interactive in [true, false] {
            let hint = block_hint(&vault_missing(), interactive);
            assert!(!hint.contains("allow-once"), "{hint}");
            assert!(hint.contains("flash on"), "{hint}");
            assert!(hint.contains("lost"), "{hint}");
        }
    }

    #[test]
    fn the_reason_shows_the_outer_context_and_the_cause() {
        let error = Error::from(flash_engine::Error::UnsupportedFileType {
            path: PathBuf::from("/work/pipe"),
            kind: "FIFO",
        })
        .context("checkpoint failed; Git was not run");
        let reason = reason_text(&error);
        assert!(
            reason.starts_with("checkpoint failed; Git was not run"),
            "{reason}"
        );
        assert!(reason.contains("/work/pipe"), "{reason}");
        assert!(reason.contains("FIFO"), "{reason}");
    }

    #[test]
    fn a_checkpoint_that_kept_seeing_changes_says_what_to_do() {
        let error = Error::from(flash_engine::Error::WorkspaceChanged {
            path: PathBuf::from("target/out/a.o"),
        })
        .context("checkpoint failed; Git was not run");
        let hint = block_hint(&error, true);
        assert!(hint.contains("still writing"), "{hint}");
        assert!(hint.contains("flash allow-once"), "{hint}");
    }

    #[test]
    fn other_failures_keep_the_general_hint_for_a_person() {
        let error = anyhow::anyhow!("something else broke");
        assert_eq!(
            block_hint(&error, true),
            "fix the problem and retry, or run `flash allow-once`"
        );
    }

    #[test]
    fn external_git_metadata_is_found_through_context_layers() {
        let error = external().context("outer");
        assert!(block_hint(&error, true).contains("linked worktrees or submodules"));
        assert!(block_hint(&error, false).contains("linked worktrees or submodules"));
    }

    #[test]
    fn external_git_metadata_reason_keeps_the_wording_other_tools_rely_on() {
        let reason = reason_text(&external());
        assert!(reason.contains("outside the project"), "{reason}");
        assert!(
            reason.contains("linked worktrees or submodules"),
            "{reason}"
        );
        assert!(!reason.contains("does not guard"), "{reason}");
    }

    #[test]
    fn no_hint_for_a_non_terminal_caller_offers_a_way_round_flash() {
        let errors = [
            Error::from(flash_engine::Error::WorkspaceChanged {
                path: PathBuf::from("a"),
            }),
            external(),
            vault_missing(),
            partner_unavailable(),
            anyhow::anyhow!("something else broke"),
            unresolvable_alias(),
        ];
        for error in &errors {
            let hint = block_hint(error, false);
            assert!(!hint.contains("allow-once"), "{hint}");
            assert!(!hint.contains("flash off"), "{hint}");
            assert!(!hint.contains("real"), "{hint}");
            assert!(hint.contains("tell the user"), "{hint}");
        }
        assert!(!shim_hint(false).contains("directly"));
        assert!(shim_hint(false).contains("tell the user"));
    }

    #[test]
    fn a_caller_is_interactive_only_if_allow_once_could_ask_it() {
        assert!(is_interactive(true, true, || true));
        assert!(!is_interactive(true, true, || false));
        assert!(!is_interactive(false, true, || true));
        assert!(!is_interactive(true, false, || true));
        // The terminal is only probed when both streams are terminals.
        assert!(!is_interactive(false, false, || panic!("probed")));
    }

    #[test]
    fn the_alias_error_does_not_suggest_running_real_git() {
        let reason = reason_text(&unresolvable_alias());
        assert!(!reason.contains("real Git"), "{reason}");
        assert!(!reason.contains("flash off"), "{reason}");
    }
}
