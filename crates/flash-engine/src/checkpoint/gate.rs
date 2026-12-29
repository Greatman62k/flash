//! The save in front of a command, under the vault's size limit.
//!
//! The limit is checked before anything is written and again once the save is
//! stored, so the save that fills the vault does not let its command run. That
//! save is kept, as a manual one: nothing ran after it, so `flash undo` must
//! still point at the command before.

use std::collections::HashMap;
use std::path::Path;

use crate::error::{Error, Result};
use crate::types::{ObjectId, SnapshotKind};
use crate::vault::{Vault, quota};
use crate::workspace::ScanPolicy;

/// Save the state in front of a command. The caller holds the vault lock.
pub(super) fn save_before_command(
    vault: &Vault,
    workspace: &Path,
    label: Option<String>,
) -> Result<ObjectId> {
    let id = super::build_snapshot_with_modes(
        vault,
        workspace,
        SnapshotKind::Guard,
        label,
        &ScanPolicy::checkpoint(),
        &HashMap::new(),
    )?
    .built
    .snapshot_id;
    match quota::ensure_under_limit(vault) {
        Ok(()) => {
            super::commit_snapshot(vault, id)?;
            Ok(id)
        }
        Err(Error::VaultOverLimit { path, used, limit }) => Err(Error::SaveCrossedLimit {
            path,
            used,
            limit,
            snapshot: keep_as_not_run(vault, id)?,
        }),
        Err(error) => Err(error),
    }
}

fn keep_as_not_run(vault: &Vault, id: ObjectId) -> Result<ObjectId> {
    let mut snapshot = vault.read_snapshot(id)?;
    snapshot.kind = SnapshotKind::Manual;
    snapshot.label = Some(match snapshot.label.as_deref() {
        Some(label) => format!(
            "not run: {}",
            label.strip_prefix("guard: ").unwrap_or(label)
        ),
        None => "not run".to_string(),
    });
    let kept = vault.put_snapshot(&snapshot)?;
    super::commit_snapshot(vault, kept)?;
    Ok(kept)
}
