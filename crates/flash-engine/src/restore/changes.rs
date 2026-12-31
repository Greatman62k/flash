//! What has been lost since a snapshot: files deleted or moved, and lines cut.
//! Read-only. Additions alone are not losses and are not reported.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use similar::{ChangeTag, TextDiff};

use super::{CurrentEntry, SnapshotFile, collect_files, current_entries_map, timeline};
use crate::error::Result;
use crate::types::ObjectId;
use crate::vault::{EntryKind, ObjectKind, StatCache, Vault};
use crate::workspace::{PathFilter, ScanPolicy, ScannedEntry, scan_workspace};

/// Larger files are reported as changed without a line diff.
const LINE_DIFF_LIMIT: u64 = 2 * 1024 * 1024;
const LINE_DIFF_TIMEOUT: Duration = Duration::from_secs(2);

/// How a saved file differs from what is on disk now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Loss {
    /// Nothing is at the path any more.
    Deleted,
    /// The same content is now at another path.
    Moved(PathBuf),
    /// Text lines were removed or rewritten.
    Lines { removed: Vec<String>, added: usize },
    /// The file contents stayed the same, but its saved permission mode changed.
    PermissionsChanged { saved: u32, current: u32 },
    /// Changed, and not comparable line by line (binary, large or a new type).
    Rewritten,
    /// Something is there, but the scan did not read it.
    NotChecked,
}

/// One saved path that lost something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    pub path: PathBuf,
    pub loss: Loss,
}

/// Compare `snapshot_id` with `workspace`, ordered by path.
pub fn removals_since(
    vault: &Vault,
    snapshot_id: ObjectId,
    workspace: &Path,
) -> Result<Vec<Removal>> {
    let _pin = vault.pin_snapshot(snapshot_id)?;
    let saved = saved_files(vault, snapshot_id, workspace)?;
    let scanned = scan_workspace(workspace, &ScanPolicy::checkpoint())?;
    let cache = StatCache::load_or_new(&vault.root().join("cache"));
    let current = current_entries_map(&scanned, &cache)?;
    let on_disk: HashMap<&Path, &ScannedEntry> = scanned
        .iter()
        .map(|entry| (entry.relative_path(), entry))
        .collect();
    let mut new_paths = new_files_by_content(&saved, &current);

    let mut found = Vec::new();
    for file in &saved {
        let loss = match current.get(&file.path) {
            Some(now) if now.kind == file.kind && now.id == file.id && now.mode == file.mode => {
                None
            }
            Some(now)
                if plain_file(file.kind)
                    && plain_file(now.kind)
                    && now.id == file.id
                    && now.mode != file.mode =>
            {
                Some(Loss::PermissionsChanged {
                    saved: file.mode,
                    current: now.mode,
                })
            }
            Some(_) => on_disk
                .get(file.path.as_path())
                .and_then(|entry| changed(vault, file, entry)),
            None if still_there(workspace, &file.path) => Some(Loss::NotChecked),
            None => Some(match new_paths.get_mut(&file.id).and_then(Vec::pop) {
                Some(to) => Loss::Moved(to),
                None => Loss::Deleted,
            }),
        };
        if let Some(loss) = loss {
            found.push(Removal {
                path: file.path.clone(),
                loss,
            });
        }
    }
    found.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(found)
}

/// The snapshot's files and links, without Git's own data.
fn saved_files(vault: &Vault, id: ObjectId, workspace: &Path) -> Result<Vec<SnapshotFile>> {
    let filter = PathFilter::new(&[])?;
    let snapshot = vault.read_snapshot(id)?;
    let mut files = Vec::new();
    collect_files(vault, snapshot.root, Path::new(""), &filter, &mut files)?;
    timeline::keep_live_repositories(&mut files, snapshot.kind, workspace, &filter);
    files.retain(|file| file.kind != EntryKind::Directory && !in_git(&file.path));
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

fn in_git(path: &Path) -> bool {
    path.components().any(|part| part.as_os_str() == ".git")
}

/// Files that were not in the snapshot, by content: where a move may have gone.
/// Empty files all look alike, so they are never matched.
fn new_files_by_content(
    saved: &[SnapshotFile],
    current: &HashMap<PathBuf, CurrentEntry>,
) -> BTreeMap<ObjectId, Vec<PathBuf>> {
    let known: std::collections::HashSet<&Path> =
        saved.iter().map(|file| file.path.as_path()).collect();
    let empty = ObjectId::from_content(&[]);
    let mut found: BTreeMap<ObjectId, Vec<PathBuf>> = BTreeMap::new();
    for (path, entry) in current {
        if entry.kind != EntryKind::Directory
            && entry.id != empty
            && !known.contains(path.as_path())
            && !in_git(path)
        {
            found.entry(entry.id).or_default().push(path.clone());
        }
    }
    for paths in found.values_mut() {
        paths.sort_by(|left, right| right.cmp(left));
    }
    found
}

/// Whether a file or link is at `path`, reached without following a link.
fn still_there(workspace: &Path, path: &Path) -> bool {
    let linked_parent = path
        .ancestors()
        .skip(1)
        .filter(|parent| !parent.as_os_str().is_empty())
        .any(|parent| fs::symlink_metadata(workspace.join(parent)).is_ok_and(|m| m.is_symlink()));
    !linked_parent && fs::symlink_metadata(workspace.join(path)).is_ok_and(|m| !m.is_dir())
}

/// What a file whose content or type differs has lost, if anything.
fn changed(vault: &Vault, file: &SnapshotFile, entry: &ScannedEntry) -> Option<Loss> {
    if !plain_file(file.kind) || !plain_file(entry.kind()) {
        return Some(Loss::Rewritten);
    }
    match (
        saved_text(vault, file.id),
        current_text(entry.absolute_path()),
    ) {
        (Some(old), Some(new)) => cut_lines(&old, &new),
        _ => Some(Loss::Rewritten),
    }
}

fn plain_file(kind: EntryKind) -> bool {
    matches!(kind, EntryKind::File | EntryKind::ExecutableFile)
}

fn saved_text(vault: &Vault, id: ObjectId) -> Option<String> {
    let size = fs::metadata(vault.object_path(ObjectKind::Blob, id))
        .ok()?
        .len();
    if size > LINE_DIFF_LIMIT {
        return None;
    }
    text(vault.read_object(ObjectKind::Blob, id).ok()?)
}

fn current_text(path: &Path) -> Option<String> {
    if fs::symlink_metadata(path).ok()?.len() > LINE_DIFF_LIMIT {
        return None;
    }
    text(fs::read(path).ok()?)
}

fn text(bytes: Vec<u8>) -> Option<String> {
    if bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// `None` when lines were only added.
fn cut_lines(old: &str, new: &str) -> Option<Loss> {
    let diff = TextDiff::configure()
        .timeout(LINE_DIFF_TIMEOUT)
        .diff_lines(old, new);
    let mut removed = Vec::new();
    let mut added = 0;
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Delete => removed.push(change.value().trim_end_matches('\n').to_owned()),
            ChangeTag::Insert => added += 1,
            ChangeTag::Equal => {}
        }
    }
    (!removed.is_empty()).then_some(Loss::Lines { removed, added })
}
