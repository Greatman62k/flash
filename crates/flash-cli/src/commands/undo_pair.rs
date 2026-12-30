//! The second half of `flash undo` for a guard snapshot taken in a linked
//! worktree: the main repository's record of the worktree (`HEAD`, index and
//! rebase state), and the branch heads the command moved.
//!
//! Planning refuses, before anything is changed, whenever the pair cannot be
//! restored as recorded. `--force` turns each refusal into a reported skip.
//! The restores themselves are separate operations, not one atomic step: if a
//! later one fails, the error says exactly what had already been done.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use flash_engine::{
    ObjectId, RestorePreview, Vault, preview_restore_filtered, restore_in_place,
    restore_in_place_filtered,
};
use serde_json::{Value, json};

use crate::guard::run::read_real_git;
use crate::identity;
use crate::pair::{self, PairRecord, RefRevert};

/// What the second half of the undo will do.
pub(super) struct PairedUndo {
    record: Option<PairRecord>,
    partner: Option<Partner>,
    ref_reverts: Vec<RefRevert>,
    /// What will not be restored, and why. Empty unless `--force` was used.
    pub(super) skipped: Vec<String>,
    real_git: PathBuf,
    git_globals: Vec<OsString>,
}

struct Partner {
    vault: Vault,
    workspace: PathBuf,
    admin_path: PathBuf,
    snapshot: ObjectId,
    preview: RestorePreview,
}

/// What a finished shared-side restore changed.
pub(super) struct SharedReport {
    pub(super) refs: Vec<String>,
    pub(super) admin_restored: usize,
    pub(super) admin_removed: usize,
    pub(super) partner_pre_restore: Option<ObjectId>,
}

impl PairedUndo {
    /// `None` when `guard` is not a paired snapshot.
    pub(super) fn plan(
        home: &Path,
        vault: &Vault,
        workspace: &Path,
        guard: ObjectId,
        force: bool,
    ) -> Result<Option<Self>> {
        let snapshot = vault.read_snapshot(guard)?;
        let labelled = pair::is_paired_label(snapshot.label.as_deref());
        let record = match pair::read(vault.root(), guard) {
            Ok(record) => record,
            Err(error) if force => {
                return Ok(Some(Self::without_record(
                    home,
                    workspace,
                    format!(
                        "the pair record is unreadable ({error:#}), so the main repository's side and the branch heads were not restored"
                    ),
                )?));
            }
            Err(error) => {
                bail!(
                    "{error:#}; this snapshot has a pair, so a restore of only this worktree would be half an undo. `flash undo --force` restores only this worktree's files"
                );
            }
        };
        let Some(record) = record else {
            if !labelled {
                return Ok(None);
            }
            let message = "the pair record for this snapshot is missing";
            if !force {
                bail!(
                    "{message}, so the main repository's side and the branch heads cannot be restored; `flash undo --force` restores only this worktree's files"
                );
            }
            return Ok(Some(Self::without_record(
                home,
                workspace,
                format!(
                    "{message}, so the main repository's side and the branch heads were not restored"
                ),
            )?));
        };

        let real_git = read_real_git(home)?;
        let git_globals = vec![OsString::from("-C"), workspace.as_os_str().to_os_string()];
        let mut skipped = Vec::new();

        let partner = match open_partner(home, &record) {
            Ok(partner) => Some(partner),
            Err(error) if force => {
                skipped.push(format!(
                    "the main repository's record of this worktree was not restored: {error:#}"
                ));
                None
            }
            Err(error) => bail!(
                "{error:#}; the main repository's side of this undo is unavailable. `flash undo --force` restores the rest and says what it skipped"
            ),
        };

        let mut ref_reverts = Vec::new();
        match &record.refs_after {
            None => {
                let message = "the branch heads this command left were never recorded (Git may still have been running)";
                if !force {
                    bail!(
                        "{message}, so Flash cannot tell which branches to put back. `flash undo --force` skips the branches"
                    );
                }
                skipped.push(format!("branches were not restored: {message}"));
            }
            Some(after) => {
                let current = pair::snapshot_refs(&real_git, &git_globals)?;
                let plan = pair::plan_ref_reverts(
                    &record.refs_before,
                    after,
                    &current,
                    record.scope.as_deref(),
                );
                if !plan.moved.is_empty() {
                    let moved = plan
                        .moved
                        .iter()
                        .map(|(name, expected, found)| {
                            format!(
                                "{name} (command left {}, now {})",
                                expected.as_deref().map_or("absent".to_string(), short),
                                found.as_deref().map_or("absent".to_string(), short)
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    if !force {
                        bail!(
                            "these branches moved after the guarded command, so Flash will not move them back: {moved}. `flash undo --force` leaves them and restores the rest"
                        );
                    }
                    skipped.push(format!(
                        "branches that moved since were left alone: {moved}"
                    ));
                }
                ref_reverts = plan.reverts;
            }
        }

        Ok(Some(Self {
            record: Some(record),
            partner,
            ref_reverts,
            skipped,
            real_git,
            git_globals,
        }))
    }

    fn without_record(home: &Path, workspace: &Path, skipped: String) -> Result<Self> {
        Ok(Self {
            record: None,
            partner: None,
            ref_reverts: Vec::new(),
            skipped: vec![skipped],
            real_git: read_real_git(home)?,
            git_globals: vec![OsString::from("-C"), workspace.as_os_str().to_os_string()],
        })
    }

    /// Nothing for the second half to do and nothing skipped.
    pub(super) fn is_noop(&self) -> bool {
        self.ref_reverts.is_empty()
            && self.skipped.is_empty()
            && self
                .partner
                .as_ref()
                .is_none_or(|partner| partner.preview.changes.is_empty())
    }

    pub(super) fn ref_lines(&self) -> Vec<String> {
        self.ref_reverts.iter().map(RefRevert::describe).collect()
    }

    /// Branches of the main repository that the second half would delete.
    pub(super) fn deleted_branches(&self) -> impl Iterator<Item = &str> {
        self.ref_reverts.iter().filter_map(|revert| match revert {
            RefRevert::Delete { name, .. } => {
                Some(name.strip_prefix("refs/heads/").unwrap_or(name))
            }
            _ => None,
        })
    }

    pub(super) fn admin_change_count(&self) -> usize {
        self.partner
            .as_ref()
            .map_or(0, |partner| partner.preview.changes.len())
    }

    pub(super) fn partner_snapshot(&self) -> Option<ObjectId> {
        self.partner.as_ref().map(|partner| partner.snapshot)
    }

    /// The main repository's vault can take the safety copy its side needs.
    pub(super) fn ensure_restore_possible(&self) -> Result<()> {
        if let Some(partner) = &self.partner {
            flash_engine::ensure_restore_possible(&partner.vault).map_err(|error| {
                anyhow::anyhow!(
                    "nothing was restored: the main repository's vault cannot take its safety copy: {error}"
                )
            })?;
        }
        Ok(())
    }

    /// Branch heads first (one Git transaction, checked against what the
    /// command left), then the main repository's record of the worktree.
    pub(super) fn restore_shared_side(&self) -> Result<SharedReport> {
        let mut done = Vec::new();
        if let Err(error) =
            pair::apply_ref_reverts(&self.real_git, &self.git_globals, &self.ref_reverts)
        {
            bail!("{error:#}; nothing was restored");
        }
        if !self.ref_reverts.is_empty() {
            done.push(format!(
                "{} branch head(s) put back",
                self.ref_reverts.len()
            ));
        }
        let mut report = SharedReport {
            refs: self.ref_lines(),
            admin_restored: 0,
            admin_removed: 0,
            partner_pre_restore: None,
        };
        if let Some(partner) = &self.partner {
            let restored = restore_in_place_filtered(
                &partner.vault,
                partner.snapshot,
                &partner.workspace,
                true,
                std::slice::from_ref(&partner.admin_path),
            );
            match restored {
                Ok(restored) => {
                    report.admin_restored = restored.restored.len();
                    report.admin_removed = restored.removed.len();
                    report.partner_pre_restore = Some(restored.pre_restore_snapshot);
                }
                Err(error) => {
                    let so_far = if done.is_empty() {
                        "no branch was changed".to_string()
                    } else {
                        done.join(", ")
                    };
                    return Err(error).with_context(|| {
                        format!(
                            "restoring the main repository's record of this worktree failed ({so_far}); this worktree's files were not restored"
                        )
                    });
                }
            }
        }
        Ok(report)
    }

    pub(super) fn add_to_json(&self, object: &mut Value, shared: Option<&SharedReport>) {
        let partner = self.partner.as_ref();
        let pair_value = json!({
            "partner_snapshot": partner.map(|p| p.snapshot.to_hex()),
            "command": self.record.as_ref().map(|record| record.command.clone()),
            "refs": self.ref_lines(),
            "admin_changes": self.admin_change_count(),
            "skipped": self.skipped,
            "partner_pre_restore_snapshot": shared
                .and_then(|report| report.partner_pre_restore)
                .map(|id| id.to_hex()),
        });
        if let Value::Object(map) = object {
            map.insert("pair".to_string(), pair_value);
        }
    }
}

fn open_partner(home: &Path, record: &PairRecord) -> Result<Partner> {
    let vault_path = pair::partner_vault(home, record)?;
    let vault = Vault::open(&vault_path).with_context(|| {
        format!(
            "open the vault of main repository {}",
            record.partner_workspace.display()
        )
    })?;
    let admin_path = record.admin_path();
    let preview = preview_restore_filtered(
        &vault,
        record.partner_snapshot,
        &record.partner_workspace,
        true,
        std::slice::from_ref(&admin_path),
    )
    .context("read the main repository's snapshot of this worktree")?;
    Ok(Partner {
        vault,
        workspace: record.partner_workspace.clone(),
        admin_path,
        snapshot: record.partner_snapshot,
        preview,
    })
}

fn short(oid: &str) -> String {
    oid.chars().take(9).collect()
}

/// Restore the shared side of a pair (branch heads, the main repository's
/// record of the worktree), then this worktree's files. Two operations, not
/// one: a failure of the second says the first was done.
pub(super) fn restore_both(
    vault: &Vault,
    guard: ObjectId,
    workspace: &std::path::Path,
    paired: Option<&PairedUndo>,
) -> Result<(flash_engine::RestoreReport, Option<SharedReport>)> {
    if let Some(paired) = paired {
        // Checked before a branch moves: refused later, the undo is half done.
        flash_engine::ensure_restore_possible(vault)
            .map_err(|error| anyhow::anyhow!("nothing was restored: {error}"))?;
        paired.ensure_restore_possible()?;
    }
    let shared = paired.map(PairedUndo::restore_shared_side).transpose()?;
    let restored = identity::keep_git_link(workspace, || {
        restore_in_place(vault, guard, workspace, true)
    })?;
    match restored {
        Ok(report) => Ok((report, shared)),
        Err(error) => match &shared {
            None => Err(error.into()),
            Some(shared) => {
                let cause = error.to_string();
                Err(anyhow::Error::new(error).context(format!(
                "this worktree's files were not restored ({cause}), but the shared side already was ({} branch head(s), {} path(s) of the main repository's record{}); the two checkouts may now disagree. Fix the cause, then run `flash undo --force` to finish",
                shared.refs.len(),
                shared.admin_restored + shared.admin_removed,
                shared
                    .partner_pre_restore
                    .map(|id| format!("; main repository pre-restore snapshot {id}"))
                    .unwrap_or_default()
            )))
            }
        },
    }
}
