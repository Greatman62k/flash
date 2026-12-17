//! Retention and garbage collection.

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::history::{HistoryEntry, history};
use crate::types::{ObjectId, SnapshotKind};
use crate::vault::Vault;
use crate::vault::objects::ObjectKind;
use crate::vault::tree::{EntryKind, Tree};

/// Default retention window: seven days.
pub const DEFAULT_RETENTION_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// Result of one garbage-collection pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GcReport {
    pub kept_snapshots: usize,
    pub removed_objects: usize,
}

/// Remove objects not needed by retained, latest, or latest-guard snapshots.
pub fn collect_garbage(vault: &Vault, now_ms: u64, retention_ms: u64) -> Result<GcReport> {
    let _lock = vault.lock()?;
    let entries = history(vault)?;
    let latest_guard = entries
        .iter()
        .position(|entry| entry.snapshot.kind == SnapshotKind::Guard);
    let mut kept = HashSet::new();
    for (index, entry) in entries.iter().enumerate() {
        let recent = entry.snapshot.time_ms.saturating_add(retention_ms) >= now_ms;
        let latest = index == 0;
        let chain_to_guard = latest_guard.is_some_and(|guard_index| index <= guard_index);
        if recent || latest || chain_to_guard {
            kept.insert(entry.id);
        }
    }

    let mut marked = HashSet::new();
    for entry in &entries {
        if !kept.contains(&entry.id) {
            continue;
        }
        marked.insert((ObjectKind::Snapshot, entry.id));
        mark_tree(vault, entry.snapshot.root, &mut marked)?;
    }

    let mut pin_paths: HashMap<ObjectId, Vec<PathBuf>> = HashMap::new();
    for (id, path) in vault.pin_entries()? {
        pin_paths.entry(id).or_default().push(path);
    }
    for (id, paths) in pin_paths {
        let mut active = false;
        for path in &paths {
            if pin_is_active(path) {
                active = true;
            } else {
                vault.remove_pin_file(path)?;
            }
        }
        if !active || kept.contains(&id) {
            continue;
        }
        if mark_pinned_snapshot(vault, id, &entries, &mut marked)? {
            kept.insert(id);
        } else {
            // The snapshot is missing or damaged. Keeping the pin would make
            // every later GC fail; remove it and let the objects be collected.
            for path in &paths {
                vault.remove_pin_file(path)?;
            }
        }
    }

    let removed_objects = remove_unmarked(vault, &marked)?;
    Ok(GcReport {
        kept_snapshots: kept.len(),
        removed_objects,
    })
}

fn pin_is_active(path: &Path) -> bool {
    if crate::vault::objects::pin_is_active_in_process(path) {
        return true;
    }
    let file = match OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Err(_) => return true,
    };
    match file.try_lock() {
        Ok(()) => false,
        Err(fs::TryLockError::WouldBlock) => true,
        Err(fs::TryLockError::Error(_)) => true,
    }
}

fn mark_pinned_snapshot(
    vault: &Vault,
    id: ObjectId,
    entries: &[HistoryEntry],
    marked: &mut HashSet<(ObjectKind, ObjectId)>,
) -> Result<bool> {
    let snapshot = match entries.iter().find(|entry| entry.id == id) {
        Some(entry) => entry.snapshot.clone(),
        None => match vault.read_snapshot(id) {
            Ok(snapshot) => snapshot,
            Err(error) if is_tolerated_pinned_error(&error) => return Ok(false),
            Err(error) => return Err(error),
        },
    };
    let mut extra = HashSet::new();
    extra.insert((ObjectKind::Snapshot, id));
    match mark_tree(vault, snapshot.root, &mut extra) {
        Ok(()) => {
            marked.extend(extra);
            Ok(true)
        }
        Err(error) if is_tolerated_pinned_error(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

fn is_tolerated_pinned_error(error: &Error) -> bool {
    match error {
        Error::CorruptObject { .. }
        | Error::MalformedSnapshot { .. }
        | Error::UnsupportedSnapshotVersion { .. }
        | Error::MalformedTree { .. }
        | Error::UnsupportedTreeVersion { .. } => true,
        Error::Io { source, .. } => source.kind() == std::io::ErrorKind::NotFound,
        _ => false,
    }
}

fn mark_tree(
    vault: &Vault,
    tree_id: ObjectId,
    marked: &mut HashSet<(ObjectKind, ObjectId)>,
) -> Result<()> {
    marked.insert((ObjectKind::Tree, tree_id));
    let bytes = vault.read_object(ObjectKind::Tree, tree_id)?;
    let tree = Tree::decode(&bytes)?;
    for entry in tree.entries() {
        match entry.kind() {
            EntryKind::Directory => mark_tree(vault, entry.id(), marked)?,
            _ => {
                marked.insert((ObjectKind::Blob, entry.id()));
            }
        }
    }
    Ok(())
}

fn remove_unmarked(vault: &Vault, marked: &HashSet<(ObjectKind, ObjectId)>) -> Result<usize> {
    let mut removed = 0;
    for kind in [ObjectKind::Blob, ObjectKind::Tree, ObjectKind::Snapshot] {
        let dir = vault.root().join("objects").join(kind.directory());
        let entries = fs::read_dir(&dir).map_err(|error| Error::Io {
            action: "read",
            path: dir.clone(),
            source: error,
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| Error::Io {
                action: "read directory entry",
                path: dir.clone(),
                source: error,
            })?;
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            let Ok(id) = ObjectId::from_hex(name) else {
                continue;
            };
            if !marked.contains(&(kind, id)) {
                let path = entry.path();
                fs::remove_file(&path).map_err(|error| Error::Io {
                    action: "remove",
                    path,
                    source: error,
                })?;
                removed += 1;
            }
        }
    }
    Ok(removed)
}
