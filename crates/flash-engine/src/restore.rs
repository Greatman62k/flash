//! Snapshot preview and restore.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::checkpoint::checkpoint;
use crate::error::{Error, Result};
use crate::platform;
use crate::types::{ObjectId, SnapshotKind};
use crate::vault::fs::{hash_file, write_atomic_path};
use crate::vault::{EntryKind, ObjectKind, Tree, Vault};
use crate::workspace::{ScanPolicy, scan_workspace};

static NEXT_SYMLINK_TEMP: AtomicU64 = AtomicU64::new(0);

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

struct SnapshotFile {
    path: PathBuf,
    kind: EntryKind,
    id: ObjectId,
}

/// Verify every object needed by a snapshot without writing anything.
pub fn verify_snapshot(vault: &Vault, snapshot_id: ObjectId) -> Result<()> {
    let snapshot = vault.read_snapshot(snapshot_id)?;
    let mut files = Vec::new();
    collect_files(vault, snapshot.root, Path::new(""), &mut files)?;
    Ok(())
}

/// Preview an in-place restore.
pub fn preview_restore(
    vault: &Vault,
    snapshot_id: ObjectId,
    workspace: &Path,
    exact: bool,
) -> Result<RestorePreview> {
    let snapshot = vault.read_snapshot(snapshot_id)?;
    let mut files = Vec::new();
    collect_files(vault, snapshot.root, Path::new(""), &mut files)?;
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
            if !snapshot_paths.contains(path) && should_remove_extra(path, true) {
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
    let snapshot = vault.read_snapshot(snapshot_id)?;
    let mut files = Vec::new();
    collect_files(vault, snapshot.root, Path::new(""), &mut files)?;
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
    let snapshot = vault.read_snapshot(snapshot_id)?;
    let mut files = Vec::new();
    collect_files(vault, snapshot.root, Path::new(""), &mut files)?;

    let pre_restore_snapshot = checkpoint(
        vault,
        workspace,
        SnapshotKind::PreRestore,
        Some("before restore".to_string()),
    )?;

    let snapshot_paths: HashSet<PathBuf> = files.iter().map(|file| file.path.clone()).collect();
    let current = scan_workspace(workspace, &ScanPolicy::checkpoint())?;
    let mut removed = Vec::new();
    for entry in current {
        let path = entry.relative_path().to_path_buf();
        if !snapshot_paths.contains(&path) && should_remove_extra(&path, exact) {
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

fn collect_files(
    vault: &Vault,
    tree_id: ObjectId,
    prefix: &Path,
    files: &mut Vec<SnapshotFile>,
) -> Result<()> {
    let bytes = vault.read_object(ObjectKind::Tree, tree_id)?;
    let tree = Tree::decode(&bytes)?;
    for entry in tree.entries() {
        let path = prefix.join(name_to_path(entry.name())?);
        match entry.kind() {
            EntryKind::Directory => collect_files(vault, entry.id(), &path, files)?,
            kind => {
                vault.verify_object(ObjectKind::Blob, entry.id())?;
                files.push(SnapshotFile {
                    path,
                    kind,
                    id: entry.id(),
                });
            }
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
                let target = fs::read_link(entry.absolute_path())
                    .map_err(|error| io_error("read symlink", entry.absolute_path(), error))?;
                ObjectId::from_content(&path_to_bytes(&target))
            }
            EntryKind::Directory => continue,
        };
        files.insert(entry.relative_path().to_path_buf(), (entry.kind(), id));
    }
    Ok(files)
}

fn prepare_new_target(target: &Path) -> Result<()> {
    match fs::metadata(target) {
        Ok(metadata) if metadata.is_dir() => {
            let mut entries =
                fs::read_dir(target).map_err(|error| io_error("read", target, error))?;
            if entries.next().is_some() {
                return Err(Error::TargetNotEmpty {
                    path: target.to_path_buf(),
                });
            }
        }
        Ok(_) => {
            return Err(Error::InvalidTarget {
                path: target.to_path_buf(),
                reason: "target is not a directory",
            });
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(target).map_err(|error| io_error("create", target, error))?;
        }
        Err(error) => return Err(io_error("stat", target, error)),
    }
    Ok(())
}

fn write_snapshot_file(vault: &Vault, root: &Path, file: &SnapshotFile) -> Result<()> {
    let target = root.join(&file.path);
    if let Some(parent) = file.path.parent() {
        create_parent_dirs(root, parent)?;
    }
    let bytes = vault.read_object(ObjectKind::Blob, file.id)?;
    match file.kind {
        EntryKind::File | EntryKind::ExecutableFile => {
            write_atomic_path(&target, &bytes)?;
            set_file_mode(&target, file.kind == EntryKind::ExecutableFile)?;
        }
        EntryKind::Symlink => {
            let link_target = path_from_bytes(&bytes)?;
            write_symlink_atomic(&target, &link_target)?;
        }
        EntryKind::Directory => {}
    }
    Ok(())
}

fn create_parent_dirs(root: &Path, relative: &Path) -> Result<()> {
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(Error::InvalidWorkspace {
                path: root.join(relative),
                reason: "parent path contains a non-normal component",
            });
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(Error::InvalidWorkspace {
                    path: current,
                    reason: "refusing to follow a symlink",
                });
            }
            Ok(_) => {
                return Err(Error::InvalidWorkspace {
                    path: current,
                    reason: "parent is not a directory",
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&current).map_err(|error| io_error("create", &current, error))?;
            }
            Err(error) => return Err(io_error("stat", &current, error)),
        }
    }
    Ok(())
}

fn remove_workspace_entry(root: &Path, relative: &Path) -> Result<()> {
    if let Some(parent) = relative.parent() {
        create_parent_dirs(root, parent)?;
    }
    let path = root.join(relative);
    fs::remove_file(&path).map_err(|error| io_error("remove", &path, error))
}

fn should_remove_extra(path: &Path, exact: bool) -> bool {
    if is_git_objects(path) {
        return false;
    }
    exact || is_git_metadata(path)
}

fn is_git_objects(path: &Path) -> bool {
    let mut components = path.components();
    matches!(components.next(), Some(Component::Normal(name)) if name == std::ffi::OsStr::new(".git"))
        && matches!(components.next(), Some(Component::Normal(name)) if name == std::ffi::OsStr::new("objects"))
}

fn is_git_metadata(path: &Path) -> bool {
    let mut components = path.components();
    matches!(components.next(), Some(Component::Normal(name)) if name == std::ffi::OsStr::new(".git"))
        && !is_git_objects(path)
}

#[cfg(unix)]
fn set_file_mode(path: &Path, executable: bool) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mode = if executable { 0o755 } else { 0o644 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|error| io_error("set permissions on", path, error))
}

#[cfg(not(unix))]
fn set_file_mode(_path: &Path, _executable: bool) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn write_symlink_atomic(target: &Path, link_target: &Path) -> Result<()> {
    let parent = target.parent().ok_or(Error::InvalidTarget {
        path: target.to_path_buf(),
        reason: "target has no parent",
    })?;
    let sequence = NEXT_SYMLINK_TEMP.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(".flash-link-{}-{sequence}", std::process::id()));
    std::os::unix::fs::symlink(link_target, &temp)
        .map_err(|error| io_error("create symlink", &temp, error))?;
    if let Err(error) = fs::rename(&temp, target) {
        let _ = fs::remove_file(&temp);
        return Err(io_error("rename symlink", target, error));
    }
    platform::sync_dir(parent).map_err(|error| io_error("sync directory", parent, error))
}

#[cfg(not(unix))]
fn write_symlink_atomic(target: &Path, _link_target: &Path) -> Result<()> {
    Err(Error::InvalidTarget {
        path: target.to_path_buf(),
        reason: "symlink restore is not supported on this platform",
    })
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

#[cfg(unix)]
fn path_to_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;

    path.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn path_to_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().as_bytes().to_vec()
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    Ok(PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    String::from_utf8(bytes.to_vec())
        .map(PathBuf::from)
        .map_err(|_| Error::InvalidWorkspace {
            path: PathBuf::from("."),
            reason: "symlink target is not valid UTF-8",
        })
}

fn io_error(action: &'static str, path: &Path, source: std::io::Error) -> Error {
    Error::Io {
        action,
        path: path.to_path_buf(),
        source,
    }
}
