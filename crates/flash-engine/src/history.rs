//! Snapshot history traversal.

use std::collections::HashSet;

use crate::error::{Error, Result};
use crate::types::{ObjectId, Snapshot, SnapshotKind};
use crate::vault::Vault;

/// One snapshot in the HEAD chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: ObjectId,
    pub snapshot: Snapshot,
}

/// Return snapshots from HEAD back to the first snapshot.
pub fn history(vault: &Vault) -> Result<Vec<HistoryEntry>> {
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    let mut current = vault.read_head()?;
    let mut first = true;

    while let Some(id) = current {
        if !seen.insert(id) {
            return Err(Error::InvalidHistory {
                reason: "snapshot chain contains a cycle",
            });
        }
        let snapshot = match vault.read_snapshot(id) {
            Ok(snapshot) => snapshot,
            Err(error) if !first && is_not_found(&error) => break,
            Err(error) => return Err(error),
        };
        first = false;
        current = snapshot.parent;
        entries.push(HistoryEntry { id, snapshot });
    }

    Ok(entries)
}

/// Return the newest Guard snapshot in the history chain.
pub fn latest_guard_snapshot(vault: &Vault) -> Result<Option<ObjectId>> {
    Ok(history(vault)?
        .into_iter()
        .find(|entry| entry.snapshot.kind == SnapshotKind::Guard)
        .map(|entry| entry.id))
}

fn is_not_found(error: &Error) -> bool {
    matches!(error, Error::Io { source, .. } if source.kind() == std::io::ErrorKind::NotFound)
}
