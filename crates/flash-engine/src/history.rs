//! Snapshot history traversal.

use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};

use crate::error::{Error, Result};
use crate::types::{ObjectId, Snapshot, SnapshotKind};
use crate::vault::{EntryKind, ObjectKind, Tree, Vault};
use crate::workspace::PathFilter;

/// One snapshot in the HEAD chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: ObjectId,
    pub snapshot: Snapshot,
}

/// One file version or deletion found by a path-filtered log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathHistoryEntry {
    pub snapshot_id: ObjectId,
    pub snapshot: Snapshot,
    pub path: PathBuf,
    pub kind: Option<EntryKind>,
    pub blob: Option<ObjectId>,
}

/// Return snapshots from HEAD back to the first snapshot.
///
/// A missing parent after the first snapshot ends the walk. This is the normal
/// result of garbage collection truncating old history; it is not distinguished
/// from an accidentally missing parent snapshot object.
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

/// Return the newest snapshot whose timestamp is at or before `time_ms`.
pub fn snapshot_at_or_before(vault: &Vault, time_ms: u64) -> Result<Option<ObjectId>> {
    Ok(history(vault)?
        .into_iter()
        .find(|entry| entry.snapshot.time_ms <= time_ms)
        .map(|entry| entry.id))
}

/// Return the newest Guard snapshot in the history chain.
pub fn latest_guard_snapshot(vault: &Vault) -> Result<Option<ObjectId>> {
    Ok(history(vault)?
        .into_iter()
        .find(|entry| entry.snapshot.kind == SnapshotKind::Guard)
        .map(|entry| entry.id))
}

/// The newest snapshot holding a `.git` directory with a `HEAD` and objects.
pub fn latest_repository_snapshot(vault: &Vault) -> Result<Option<ObjectId>> {
    let mut seen = HashSet::new();
    for entry in history(vault)? {
        if seen.insert(entry.snapshot.root) && holds_repository(vault, entry.snapshot.root)? {
            return Ok(Some(entry.id));
        }
    }
    Ok(None)
}

fn holds_repository(vault: &Vault, root: ObjectId) -> Result<bool> {
    let read = |id| Tree::decode(&vault.read_object(ObjectKind::Tree, id)?);
    let root = read(root)?;
    let Some(git) = root
        .entries()
        .iter()
        .find(|entry| entry.name() == b".git" && entry.kind() == EntryKind::Directory)
    else {
        return Ok(false);
    };
    let git = read(git.id())?;
    let has = |name: &[u8]| git.entries().iter().any(|entry| entry.name() == name);
    Ok(has(b"HEAD") && has(b"objects"))
}

/// Return Guard snapshots taken shortly before `guard`, newest first.
///
/// `undo` reverses only the newest guarded command. When several risky commands
/// run back to back, the older ones stay in history; this finds those within
/// `window_ms` of `guard` so the caller can point at them. An id that is not in
/// the history chain has no earlier snapshots.
pub fn earlier_guard_snapshots(
    vault: &Vault,
    guard: ObjectId,
    window_ms: u64,
) -> Result<Vec<HistoryEntry>> {
    let entries = history(vault)?;
    let Some(position) = entries.iter().position(|entry| entry.id == guard) else {
        return Ok(Vec::new());
    };
    let floor = entries[position].snapshot.time_ms.saturating_sub(window_ms);
    Ok(entries
        .into_iter()
        .skip(position + 1)
        .take_while(|entry| entry.snapshot.time_ms >= floor)
        .filter(|entry| entry.snapshot.kind == SnapshotKind::Guard)
        .collect())
}

/// Return distinct file versions and deletions under `path`, newest first.
pub fn history_for_path(vault: &Vault, path: &Path) -> Result<Vec<PathHistoryEntry>> {
    let filter = PathFilter::new(&[path.to_path_buf()])?;
    let snapshots = history(vault)?;
    let mut out = Vec::new();
    let mut current: Option<BTreeMap<PathBuf, (EntryKind, ObjectId)>> = None;

    // Keep only the current and immediately older snapshot maps in memory.
    for (index, entry) in snapshots.iter().enumerate() {
        let current_map = match current.take() {
            Some(map) => map,
            None => snapshot_files(vault, entry.snapshot.root, &filter)?,
        };
        let older = if index + 1 < snapshots.len() {
            Some(snapshot_files(
                vault,
                snapshots[index + 1].snapshot.root,
                &filter,
            )?)
        } else {
            None
        };

        let mut changes = Vec::new();
        for (path, (kind, blob)) in &current_map {
            let older_value = older.as_ref().and_then(|map| map.get(path));
            if older_value != Some(&(*kind, *blob)) {
                changes.push(PathHistoryEntry {
                    snapshot_id: entry.id,
                    snapshot: entry.snapshot.clone(),
                    path: path.clone(),
                    kind: Some(*kind),
                    blob: Some(*blob),
                });
            }
        }
        if let Some(older_map) = &older {
            for path in older_map.keys() {
                if !current_map.contains_key(path) {
                    changes.push(PathHistoryEntry {
                        snapshot_id: entry.id,
                        snapshot: entry.snapshot.clone(),
                        path: path.clone(),
                        kind: None,
                        blob: None,
                    });
                }
            }
        }
        changes.sort_by(|left, right| left.path.cmp(&right.path));
        out.extend(changes);
        current = older;
    }
    Ok(out)
}

fn snapshot_files(
    vault: &Vault,
    root: ObjectId,
    filter: &PathFilter,
) -> Result<BTreeMap<PathBuf, (EntryKind, ObjectId)>> {
    let mut files = BTreeMap::new();
    if filter.is_empty() {
        collect_all(vault, root, Path::new(""), &mut files)?;
    } else {
        for path in filter.paths() {
            collect_under(vault, root, path, &mut files)?;
        }
    }
    Ok(files)
}

fn collect_under(
    vault: &Vault,
    root: ObjectId,
    path: &Path,
    files: &mut BTreeMap<PathBuf, (EntryKind, ObjectId)>,
) -> Result<()> {
    let components: Vec<Vec<u8>> = path
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(component_bytes(name)),
            _ => None,
        })
        .collect();
    collect_at(vault, root, Path::new(""), &components, files)
}

fn collect_at(
    vault: &Vault,
    tree_id: ObjectId,
    prefix: &Path,
    components: &[Vec<u8>],
    files: &mut BTreeMap<PathBuf, (EntryKind, ObjectId)>,
) -> Result<()> {
    let Some((first, rest)) = components.split_first() else {
        return collect_all(vault, tree_id, prefix, files);
    };
    let tree = read_tree(vault, tree_id)?;
    for entry in tree.entries() {
        if entry.name() != first.as_slice() {
            continue;
        }
        let path = prefix.join(name_to_path(entry.name())?);
        return match entry.kind() {
            EntryKind::Directory if rest.is_empty() => collect_all(vault, entry.id(), &path, files),
            EntryKind::Directory => collect_at(vault, entry.id(), &path, rest, files),
            kind if rest.is_empty() => {
                files.insert(path, (kind, entry.id()));
                Ok(())
            }
            _ => Ok(()),
        };
    }
    Ok(())
}

fn collect_all(
    vault: &Vault,
    tree_id: ObjectId,
    prefix: &Path,
    files: &mut BTreeMap<PathBuf, (EntryKind, ObjectId)>,
) -> Result<()> {
    let tree = read_tree(vault, tree_id)?;
    for entry in tree.entries() {
        let path = prefix.join(name_to_path(entry.name())?);
        match entry.kind() {
            EntryKind::Directory => collect_all(vault, entry.id(), &path, files)?,
            kind => {
                files.insert(path, (kind, entry.id()));
            }
        }
    }
    Ok(())
}

fn read_tree(vault: &Vault, tree_id: ObjectId) -> Result<Tree> {
    let bytes = vault.read_object(ObjectKind::Tree, tree_id)?;
    Tree::decode(&bytes)
}

fn is_not_found(error: &Error) -> bool {
    matches!(error, Error::Io { source, .. } if source.kind() == std::io::ErrorKind::NotFound)
}

#[cfg(unix)]
fn component_bytes(name: &std::ffi::OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;

    name.as_bytes().to_vec()
}

#[cfg(not(unix))]
fn component_bytes(name: &std::ffi::OsStr) -> Vec<u8> {
    name.to_string_lossy().as_bytes().to_vec()
}

#[cfg(unix)]
fn name_to_path(name: &[u8]) -> Result<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    Ok(PathBuf::from(OsString::from_vec(name.to_vec())))
}

#[cfg(not(unix))]
fn name_to_path(name: &[u8]) -> Result<PathBuf> {
    String::from_utf8(name.to_vec())
        .map(PathBuf::from)
        .map_err(|_| Error::InvalidWorkspace {
            path: PathBuf::from("."),
            reason: "tree name is not valid UTF-8",
        })
}
