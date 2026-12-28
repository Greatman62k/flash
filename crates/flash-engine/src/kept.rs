//! Single files kept from outside every project, such as the home folder.
//!
//! A snapshot here holds only the files one call was about to change. It must
//! never be restored as a whole tree, which would remove everything else:
//! [`put_back`] writes its files and removes nothing.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::checkpoint::{Node, disk, insert_node, path_components, write_trees};
use crate::error::{Error, Result};
use crate::types::{ObjectId, Snapshot, SnapshotKind};
use crate::vault::cache::{StatCache, now_ms};
use crate::vault::objects::BlobBatch;
use crate::vault::{EntryKind, Vault};
use crate::workspace::capture::{capture_file_for_checkpoint, capture_symlink_for_checkpoint};

mod put_back;

pub use put_back::{PutBack, put_back};

/// What one save of single files holds.
#[derive(Debug)]
pub struct KeptSet {
    /// The snapshot holding them, if any file could be read.
    pub snapshot: Option<ObjectId>,
    /// Files that are in the snapshot.
    pub kept: Vec<PathBuf>,
    /// Files that could not be read, with the reason.
    pub unreadable: Vec<(PathBuf, String)>,
}

/// One file of a kept snapshot, by its path under the base folder.
#[derive(Debug, Clone)]
pub struct KeptFile {
    pub path: PathBuf,
    pub kind: EntryKind,
    pub mode: u32,
    pub id: ObjectId,
    /// The modes of the folders above it, from the top one down.
    pub folder_modes: Vec<u32>,
}

/// Save `files`, given relative to `base`, as one snapshot. A file that cannot
/// be read is reported; a failure of the vault itself is an error.
pub fn keep_files(vault: &Vault, base: &Path, files: &[PathBuf], label: &str) -> Result<KeptSet> {
    let _lock = vault.lock()?;
    disk::ensure_free_space(vault.root(), SnapshotKind::Guard)?;
    crate::vault::quota::ensure_under_limit(vault)?;
    keep_locked(vault, base, files, label)
}

fn keep_locked(vault: &Vault, base: &Path, files: &[PathBuf], label: &str) -> Result<KeptSet> {
    let cache_path = vault.root().join("cache");
    let mut cache = StatCache::load_or_new(&cache_path);
    let batch = BlobBatch::new();
    let mut root = Node::Directory {
        children: BTreeMap::new(),
        mode: 0o755,
    };
    let mut kept: Vec<PathBuf> = Vec::new();
    let mut unreadable = Vec::new();
    for relative in files {
        if kept.contains(relative) {
            continue;
        }
        match capture(vault, &base.join(relative), &mut cache, &batch) {
            Ok((kind, mode, id)) => {
                add_folders(&mut root, base, relative)?;
                let parts = path_components(relative)?;
                insert_node(&mut root, &parts, kind, mode, id, relative)?;
                kept.push(relative.clone());
            }
            Err(error) if of_the_file(&error, vault.root()) => {
                unreadable.push((relative.clone(), error.to_string()));
            }
            Err(error) => return Err(error),
        }
    }
    if kept.is_empty() {
        return Ok(KeptSet {
            snapshot: None,
            kept,
            unreadable,
        });
    }
    batch.finish(vault)?;
    let tree = write_trees(vault, &root)?;
    let snapshot = commit(vault, tree, label)?;
    cache.save_if_dirty(&cache_path)?;
    vault.save_verified_cache()?;
    Ok(KeptSet {
        snapshot: Some(snapshot),
        kept,
        unreadable,
    })
}

/// Make `tree` the newest snapshot, unless it already is.
fn commit(vault: &Vault, tree: ObjectId, label: &str) -> Result<ObjectId> {
    let head = vault.read_head()?;
    // The same files with the same content need no second snapshot.
    if let Some(id) = head
        && vault.read_snapshot(id)?.root == tree
    {
        return Ok(id);
    }
    let id = vault.put_snapshot(&Snapshot {
        root: tree,
        parent: head,
        time_ms: now_ms(),
        kind: SnapshotKind::Guard,
        label: Some(label.to_string()),
    })?;
    vault.write_head(id)?;
    Ok(id)
}

fn capture(
    vault: &Vault,
    path: &Path,
    cache: &mut StatCache,
    batch: &BlobBatch,
) -> Result<(EntryKind, u32, ObjectId)> {
    let meta = fs::symlink_metadata(path).map_err(|source| Error::Io {
        action: "read",
        path: path.to_path_buf(),
        source,
    })?;
    let mode = meta.permissions().mode() & 0o777;
    if meta.file_type().is_symlink() {
        let id = capture_symlink_for_checkpoint(vault, path)?;
        return Ok((EntryKind::Symlink, mode, id));
    }
    // Opening a pipe or a device could block for good.
    if !meta.is_file() {
        return Err(Error::NotRegularFile {
            path: path.to_path_buf(),
        });
    }
    let kind = if mode & 0o111 == 0 {
        EntryKind::File
    } else {
        EntryKind::ExecutableFile
    };
    let id = capture_file_for_checkpoint(vault, path, cache, batch, 0)?;
    Ok((kind, mode, id))
}

/// Record the mode of each folder above `relative`, for putting it back.
fn add_folders(root: &mut Node, base: &Path, relative: &Path) -> Result<()> {
    let mut above: Vec<&Path> = relative
        .ancestors()
        .skip(1)
        .filter(|dir| !dir.as_os_str().is_empty())
        .collect();
    above.reverse();
    for dir in above {
        let mode = fs::metadata(base.join(dir)).map_or(0o700, |meta| meta.permissions().mode());
        let parts = path_components(dir)?;
        let unused = ObjectId::from_bytes([0; 32]);
        insert_node(
            root,
            &parts,
            EntryKind::Directory,
            mode & 0o777,
            unused,
            dir,
        )?;
    }
    Ok(())
}

/// Whether the failure is about one file being saved, not about the vault.
fn of_the_file(error: &Error, vault: &Path) -> bool {
    match error {
        Error::UnstableFile { .. }
        | Error::NotRegularFile { .. }
        | Error::SparseFile { .. }
        | Error::WorkspaceChanged { .. } => true,
        Error::Io { path, .. } => !path.starts_with(vault),
        _ => false,
    }
}

/// Every file of a kept snapshot, in path order.
pub fn kept_files(vault: &Vault, snapshot: ObjectId) -> Result<Vec<KeptFile>> {
    let root = vault.read_snapshot(snapshot)?.root;
    let mut files = Vec::new();
    walk(vault, root, &PathBuf::new(), &mut Vec::new(), &mut files)?;
    Ok(files)
}

fn walk(
    vault: &Vault,
    tree: ObjectId,
    under: &Path,
    modes: &mut Vec<u32>,
    files: &mut Vec<KeptFile>,
) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = vault.read_object(crate::vault::ObjectKind::Tree, tree)?;
    for entry in crate::vault::Tree::decode(&bytes)?.entries() {
        let path = under.join(std::ffi::OsStr::from_bytes(entry.name()));
        if entry.kind() == EntryKind::Directory {
            modes.push(entry.mode());
            walk(vault, entry.id(), &path, modes, files)?;
            modes.pop();
        } else {
            files.push(KeptFile {
                path,
                kind: entry.kind(),
                mode: entry.mode(),
                id: entry.id(),
                folder_modes: modes.clone(),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "kept_tests.rs"]
mod tests;
