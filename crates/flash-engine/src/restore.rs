//! Snapshot preview and restore.

mod fs;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::checkpoint::checkpoint;
use crate::error::{Error, Result};
use crate::types::{ObjectId, SnapshotKind};
use crate::vault::fs::hash_file;
use crate::vault::{EntryKind, ObjectKind, Tree, Vault};
use crate::workspace::{PathFilter, ScanPolicy, scan_workspace};

use fs::{
    io_error, name_to_path, path_to_bytes, prepare_new_target, remove_workspace_entry,
    should_remove_extra, write_snapshot_file,
};

/// A change that a restore would make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreAction {
    Add,
    Modify,
    Remove,
}

/// One previewed path change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreChange {
    pub path: PathBuf,
    pub action: RestoreAction,
}

/// A non-mutating restore preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorePreview {
    pub changes: Vec<RestoreChange>,
}

/// What an in-place restore changed and which snapshot protects its prior state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReport {
    pub pre_restore_snapshot: ObjectId,
    pub restored: Vec<PathBuf>,
    pub removed: Vec<PathBuf>,
}

pub(super) struct SnapshotFile {
    path: PathBuf,
    kind: EntryKind,
    id: ObjectId,
}

/// Verify every object needed by a snapshot without writing anything.
pub fn verify_snapshot(vault: &Vault, snapshot_id: ObjectId) -> Result<()> {
    let snapshot = vault.read_snapshot(snapshot_id)?;
    let mut files = Vec::new();
    collect_files(
        vault,
        snapshot.root,
        Path::new(""),
        &PathFilter::default(),
        &mut files,
    )
}

/// Preview an in-place restore of the whole workspace.
pub fn preview_restore(
    vault: &Vault,
    snapshot_id: ObjectId,
    workspace: &Path,
    exact: bool,
) -> Result<RestorePreview> {
    preview_restore_filtered(vault, snapshot_id, workspace, exact, &[])
}

/// Preview an in-place restore limited to the requested workspace paths.
pub fn preview_restore_filtered(
    vault: &Vault,
    snapshot_id: ObjectId,
    workspace: &Path,
    exact: bool,
    paths: &[PathBuf],
) -> Result<RestorePreview> {
    let filter = PathFilter::new(paths)?;
    let snapshot = vault.read_snapshot(snapshot_id)?;
    let mut files = Vec::new();
    collect_files(vault, snapshot.root, Path::new(""), &filter, &mut files)?;
    ensure_matches(snapshot_id, &filter, &files)?;
    let current = current_files(workspace)?;
    let snapshot_paths: HashSet<PathBuf> = files.iter().map(|file| file.path.clone()).collect();

    let mut changes = Vec::new();
    for file in &files {
        let action = match current.get(&file.path) {
            None => Some(RestoreAction::Add),
            Some((kind, id)) if *kind == file.kind && *id == file.id => None,
            Some(_) => Some(RestoreAction::Modify),
        };
        if let Some(action) = action {
            changes.push(RestoreChange {
                path: file.path.clone(),
                action,
            });
        }
    }
    if exact {
        for path in current.keys() {
            if !snapshot_paths.contains(path)
                && filter.matches(path)
                && should_remove_extra(path, true)
            {
                changes.push(RestoreChange {
                    path: path.clone(),
                    action: RestoreAction::Remove,
                });
            }
        }
    }
    changes.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(RestorePreview { changes })
}

/// Restore a snapshot into a new or empty directory.
pub fn restore_to_new_dir(vault: &Vault, snapshot_id: ObjectId, target: &Path) -> Result<()> {
    restore_to_new_dir_filtered(vault, snapshot_id, target, &[])
}

/// Restore the requested snapshot paths into a new or empty directory.
pub fn restore_to_new_dir_filtered(
    vault: &Vault,
    snapshot_id: ObjectId,
    target: &Path,
    paths: &[PathBuf],
) -> Result<()> {
    let filter = PathFilter::new(paths)?;
    let snapshot = vault.read_snapshot(snapshot_id)?;
    let mut files = Vec::new();
    collect_files(vault, snapshot.root, Path::new(""), &filter, &mut files)?;
    ensure_matches(snapshot_id, &filter, &files)?;
    prepare_new_target(target)?;

    for file in &files {
        write_snapshot_file(vault, target, file)?;
    }
    Ok(())
}

/// Restore the newest Guard snapshot in place.
pub fn undo_in_place(vault: &Vault, workspace: &Path) -> Result<RestoreReport> {
    let guard = crate::history::latest_guard_snapshot(vault)?.ok_or(Error::NoGuardSnapshot)?;
    restore_in_place(vault, guard, workspace, false)
}

/// Restore a snapshot in place after saving a pre-restore snapshot.
pub fn restore_in_place(
    vault: &Vault,
    snapshot_id: ObjectId,
    workspace: &Path,
    exact: bool,
) -> Result<RestoreReport> {
    restore_in_place_filtered(vault, snapshot_id, workspace, exact, &[])
}

/// Restore selected snapshot paths in place after saving a pre-restore snapshot.
pub fn restore_in_place_filtered(
    vault: &Vault,
    snapshot_id: ObjectId,
    workspace: &Path,
    exact: bool,
    paths: &[PathBuf],
) -> Result<RestoreReport> {
    let filter = PathFilter::new(paths)?;
    let snapshot = vault.read_snapshot(snapshot_id)?;
    let mut files = Vec::new();
    collect_files(vault, snapshot.root, Path::new(""), &filter, &mut files)?;
    ensure_matches(snapshot_id, &filter, &files)?;

    let pre_restore_snapshot = checkpoint(
        vault,
        workspace,
        SnapshotKind::PreRestore,
        Some("before restore".to_string()),
    )?;
    verify_snapshot(vault, pre_restore_snapshot)?;

    let snapshot_paths: HashSet<PathBuf> = files.iter().map(|file| file.path.clone()).collect();
    let current = scan_workspace(workspace, &ScanPolicy::checkpoint())?;
    let mut removed = Vec::new();
    for entry in current {
        let path = entry.relative_path().to_path_buf();
        if !snapshot_paths.contains(&path)
            && filter.matches(&path)
            && should_remove_extra(&path, exact)
        {
            remove_workspace_entry(workspace, &path)?;
            removed.push(path);
        }
    }

    let mut restored = Vec::new();
    for file in &files {
        write_snapshot_file(vault, workspace, file)?;
        restored.push(file.path.clone());
    }
    Ok(RestoreReport {
        pre_restore_snapshot,
        restored,
        removed,
    })
}

fn ensure_matches(
    snapshot_id: ObjectId,
    filter: &PathFilter,
    files: &[SnapshotFile],
) -> Result<()> {
    if !filter.is_empty() && files.is_empty() {
        return Err(Error::NoMatchingPaths {
            snapshot: snapshot_id,
        });
    }
    Ok(())
}

fn collect_files(
    vault: &Vault,
    tree_id: ObjectId,
    prefix: &Path,
    filter: &PathFilter,
    files: &mut Vec<SnapshotFile>,
) -> Result<()> {
    let bytes = vault.read_object(ObjectKind::Tree, tree_id)?;
    let tree = Tree::decode(&bytes)?;
    for entry in tree.entries() {
        let path = prefix.join(name_to_path(entry.name())?);
        match entry.kind() {
            EntryKind::Directory => collect_files(vault, entry.id(), &path, filter, files)?,
            kind if filter.matches(&path) => {
                vault.verify_object(ObjectKind::Blob, entry.id())?;
                files.push(SnapshotFile {
                    path,
                    kind,
                    id: entry.id(),
                });
            }
            _ => {}
        }
    }
    Ok(())
}

fn current_files(workspace: &Path) -> Result<HashMap<PathBuf, (EntryKind, ObjectId)>> {
    let mut files = HashMap::new();
    for entry in scan_workspace(workspace, &ScanPolicy::checkpoint())? {
        let id = match entry.kind() {
            EntryKind::File | EntryKind::ExecutableFile => hash_file(entry.absolute_path())?,
            EntryKind::Symlink => {
                let target = std::fs::read_link(entry.absolute_path())
                    .map_err(|error| io_error("read symlink", entry.absolute_path(), error))?;
                ObjectId::from_content(&path_to_bytes(&target))
            }
            EntryKind::Directory => continue,
        };
        files.insert(entry.relative_path().to_path_buf(), (entry.kind(), id));
    }
    Ok(files)
}
