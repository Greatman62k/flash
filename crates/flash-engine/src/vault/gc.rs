//! Retention and garbage collection.

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::error::{Error, Result};
use crate::history::{HistoryEntry, history};
use crate::types::{ObjectId, SnapshotKind};
use crate::vault::Vault;
use crate::vault::objects::ObjectKind;
use crate::vault::tree::{EntryKind, Tree};

/// Default retention window: seven days.
pub const DEFAULT_RETENTION_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// Snapshots the background collector keeps however old the clock says they
/// are. Age comes from the wall clock, so a forward jump (a wrong date, a
/// flat clock battery, a resumed VM) makes the whole history look expired.
pub const MIN_KEPT_SNAPSHOTS: usize = 100;

/// Days with at least one snapshot that the background collector keeps however
/// old the clock says they are. A hundred snapshots can cover only minutes of
/// busy editing, so a count alone does not protect recent work.
pub const MIN_KEPT_ACTIVE_DAYS: usize = 7;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// What a collection keeps whatever the clock says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Floor {
    /// Newest snapshots to keep.
    pub snapshots: usize,
    /// Newest distinct UTC days, in the order written, whose snapshots are kept.
    pub active_days: usize,
}

impl Floor {
    /// How many entries, newest first, this floor protects.
    fn depth(self, entries: &[HistoryEntry]) -> usize {
        let mut days = HashSet::new();
        let on_active_days = entries
            .iter()
            .take_while(|entry| {
                days.insert(entry.snapshot.time_ms / DAY_MS);
                days.len() <= self.active_days
            })
            .count();
        self.snapshots.max(on_active_days)
    }
}

/// How long a legacy pin file stays live without a lock to prove it.
///
/// Older versions pinned a snapshot with a plain `pins/<id>` file and no OS
/// lock, so a newer GC cannot tell a running restore from a crashed one. A
/// recent file is assumed live, which protects an old-version restore that is
/// still running after an upgrade. An old file is reclaimed, so a pin left by
/// a crashed process cannot hold a snapshot's objects forever.
const LEGACY_PIN_GRACE: Duration = Duration::from_secs(24 * 60 * 60);

/// Result of one garbage-collection pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GcReport {
    pub kept_snapshots: usize,
    pub removed_objects: usize,
}

/// Remove objects not needed by retained, latest, or latest-guard snapshots.
///
/// Snapshots from HEAD through the latest Guard are retained even when they
/// predate the retention window: `latest_guard_snapshot()` discovers the
/// Guard by following parent links from HEAD, so pruning an intermediate
/// snapshot would make `flash undo` lose its recovery point.
pub fn collect_garbage(vault: &Vault, now_ms: u64, retention_ms: u64) -> Result<GcReport> {
    collect_garbage_keeping(vault, now_ms, retention_ms, &[])
}

/// [`collect_garbage`], also retaining every snapshot in `keep` with its
/// trees and blobs, whether or not it is still in the HEAD chain.
///
/// A linked worktree's guarded command saves a partner snapshot in the main
/// repository's vault and records its id in the worktree's vault; that vault
/// cannot see the record, so the caller passes the ids here. An id that is
/// missing or damaged is skipped, as a stale pin is, rather than failing the
/// pass: the caller's record can outlive a snapshot that was already removed.
pub fn collect_garbage_keeping(
    vault: &Vault,
    now_ms: u64,
    retention_ms: u64,
    keep: &[ObjectId],
) -> Result<GcReport> {
    collect_garbage_with_floor(vault, now_ms, retention_ms, keep, Floor::default())
}

/// [`collect_garbage_keeping`], also retaining what `floor` protects. That
/// choice does not depend on the clock.
pub fn collect_garbage_with_floor(
    vault: &Vault,
    now_ms: u64,
    retention_ms: u64,
    keep: &[ObjectId],
    floor: Floor,
) -> Result<GcReport> {
    let _perf_fn = crate::perf::span("gc.total");
    let _lock = vault.lock()?;
    let entries = history(vault)?;
    let latest_guard = entries
        .iter()
        .position(|entry| entry.snapshot.kind == SnapshotKind::Guard);
    let protected = floor.depth(&entries);
    let mut kept = HashSet::new();
    for (index, entry) in entries.iter().enumerate() {
        let recent = entry.snapshot.time_ms.saturating_add(retention_ms) >= now_ms;
        let latest = index == 0;
        let within_floor = index < protected;
        let required_to_reach_guard = latest_guard.is_some_and(|guard_index| index <= guard_index);
        if recent || latest || within_floor || required_to_reach_guard {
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

    for id in keep {
        if kept.contains(id) {
            continue;
        }
        if mark_pinned_snapshot(vault, *id, &entries, &mut marked)? {
            kept.insert(*id);
        }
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
    let _perf_fn = crate::perf::span("gc.pin_check");
    if crate::vault::objects::pin_is_active_in_process(path) {
        return true;
    }
    if is_legacy_pin(path) && legacy_pin_is_recent(path) {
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

/// Whether `path` is named like a legacy pin: the bare snapshot id, with no
/// owner suffix. Current pins always carry one (`<id>.<pid>.<nanos>.<seq>`).
fn is_legacy_pin(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| ObjectId::from_hex(name).is_ok())
}

/// Whether a legacy pin was written within [`LEGACY_PIN_GRACE`]. Anything
/// unreadable or dated in the future counts as recent: wrongly keeping a pin
/// costs some disk until the next pass, wrongly dropping one can lose a
/// snapshot that a restore is reading.
fn legacy_pin_is_recent(path: &Path) -> bool {
    let Ok(modified) = fs::symlink_metadata(path).and_then(|metadata| metadata.modified()) else {
        return true;
    };
    SystemTime::now()
        .duration_since(modified)
        .map_or(true, |age| age < LEGACY_PIN_GRACE)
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
    let _perf_fn = crate::perf::span("gc.sweep");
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
                vault.forget_verified_object(kind, id)?;
                removed += 1;
            }
        }
    }
    if removed > 0 {
        // The verified-object file is rebuildable, so a failed write must not
        // turn a completed collection into an error.
        let _ = vault.save_verified_cache();
    }
    Ok(removed)
}
