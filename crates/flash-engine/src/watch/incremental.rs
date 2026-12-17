//! Event-path reconciliation for the timeline tree.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use crate::error::{Error, Result};
use crate::types::ObjectId;
use crate::vault::cache::{StatCache, now_ms};
use crate::vault::{EntryKind, ObjectKind, Tree, TreeEntry, Vault};
use crate::workspace::capture::{capture_file_for_checkpoint, capture_symlink_for_checkpoint};
use crate::workspace::{ScanPolicy, ScanReport, ScannedEntry, scan_paths_report};

/// Rebuild the previous root after changing only the requested paths.
///
/// Immediate parent directories are scanned so additions, removals and
/// type-changing entries preserve the parent directory entry and mode.
pub(crate) fn incremental_tree(
    vault: &Vault,
    workspace: &Path,
    previous_root: ObjectId,
    event_paths: &[PathBuf],
    policy: &ScanPolicy,
) -> Result<(ObjectId, Vec<PathBuf>)> {
    let targets = target_paths(event_paths)?;
    let cache_path = vault.root().join("cache");
    let mut cache = StatCache::load(&cache_path).unwrap_or_else(|_| StatCache::new());
    let mut last_error = None;
    for attempt in 0..5 {
        match incremental_attempt(
            vault,
            workspace,
            previous_root,
            &targets,
            policy,
            &mut cache,
        ) {
            Ok((root_tree, skipped)) => {
                cache.save(&cache_path)?;
                vault.save_verified_cache()?;
                return Ok((root_tree, skipped));
            }
            Err(error) if matches!(error, Error::WorkspaceChanged { .. }) && attempt < 4 => {
                last_error = Some(error);
                std::thread::sleep(std::time::Duration::from_millis(
                    200u64.saturating_mul(1u64 << attempt.min(3)),
                ));
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_error.unwrap_or(Error::WorkspaceChanged {
        path: workspace.to_path_buf(),
    }))
}

fn incremental_attempt(
    vault: &Vault,
    workspace: &Path,
    previous_root: ObjectId,
    targets: &[PathBuf],
    policy: &ScanPolicy,
    cache: &mut StatCache,
) -> Result<(ObjectId, Vec<PathBuf>)> {
    let scan = scan_paths_report(workspace, targets, policy)?;
    let captured = capture_scan(vault, &scan, cache)?;
    let consistency = scan_paths_report(workspace, targets, policy)?;
    ensure_unchanged(&scan, &consistency, &captured)?;

    let mut root = load_tree(vault, previous_root)?;
    for target in targets {
        remove_path(&mut root, target);
    }
    for (entry, id) in &captured {
        insert_entry(&mut root, entry, *id)?;
    }
    let root_tree = write_tree(vault, &root)?;
    Ok((root_tree, scan.skipped_large_files))
}

fn capture_scan(
    vault: &Vault,
    scan: &ScanReport,
    cache: &mut StatCache,
) -> Result<Vec<(ScannedEntry, ObjectId)>> {
    let mut captured = Vec::with_capacity(scan.entries.len());
    for entry in &scan.entries {
        let id = match entry.kind() {
            EntryKind::Directory => ObjectId::from_bytes([0; 32]),
            EntryKind::File | EntryKind::ExecutableFile => {
                capture_file_for_checkpoint(vault, entry.absolute_path(), cache)?
            }
            EntryKind::Symlink => capture_symlink_for_checkpoint(vault, entry.absolute_path())?,
        };
        captured.push((entry.clone(), id));
    }
    Ok(captured)
}

fn target_paths(event_paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut targets = BTreeSet::new();
    for path in event_paths {
        if path.as_os_str().is_empty() || !is_relative_normal(path) {
            return Err(Error::InvalidWorkspace {
                path: path.clone(),
                reason: "incremental event path is not a normal relative path",
            });
        }
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            targets.insert(parent.to_path_buf());
        }
        targets.insert(path.clone());
    }
    Ok(targets.into_iter().collect())
}

fn is_relative_normal(path: &Path) -> bool {
    path.components()
        .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
}

fn ensure_unchanged(
    before: &ScanReport,
    after: &ScanReport,
    captured: &[(ScannedEntry, ObjectId)],
) -> Result<()> {
    if before.entries.len() != after.entries.len()
        || before.skipped_large_files != after.skipped_large_files
    {
        return Err(Error::WorkspaceChanged {
            path: PathBuf::from("."),
        });
    }
    let now = now_ms();
    for (left, right) in before.entries.iter().zip(&after.entries) {
        if left.relative_path() != right.relative_path()
            || left.kind() != right.kind()
            || left.mode() != right.mode()
            || left.fingerprint() != right.fingerprint()
        {
            return Err(Error::WorkspaceChanged {
                path: left.relative_path().to_path_buf(),
            });
        }
        if left.kind() == EntryKind::Symlink && left.symlink_target() != right.symlink_target() {
            return Err(Error::WorkspaceChanged {
                path: left.relative_path().to_path_buf(),
            });
        }
        if matches!(left.kind(), EntryKind::File | EntryKind::ExecutableFile)
            && (left.fingerprint().is_racy(now) || right.fingerprint().is_racy(now))
        {
            let expected = captured
                .iter()
                .find(|(entry, _)| entry.relative_path() == left.relative_path())
                .map(|(_, id)| *id)
                .ok_or_else(|| Error::WorkspaceChanged {
                    path: left.relative_path().to_path_buf(),
                })?;
            if crate::workspace::capture::hash_file_nofollow(left.absolute_path())? != expected {
                return Err(Error::WorkspaceChanged {
                    path: left.relative_path().to_path_buf(),
                });
            }
        }
    }
    Ok(())
}

enum Node {
    Directory {
        children: BTreeMap<Vec<u8>, Node>,
        mode: u32,
    },
    Leaf {
        kind: EntryKind,
        mode: u32,
        id: ObjectId,
    },
}

fn load_tree(vault: &Vault, tree_id: ObjectId) -> Result<Node> {
    let bytes = vault.read_object(ObjectKind::Tree, tree_id)?;
    let tree = Tree::decode(&bytes)?;
    let mut children = BTreeMap::new();
    for entry in tree.entries() {
        let node = match entry.kind() {
            EntryKind::Directory => {
                let mut node = load_tree(vault, entry.id())?;
                if let Node::Directory { mode, .. } = &mut node {
                    *mode = entry.mode();
                }
                node
            }
            kind => Node::Leaf {
                kind,
                mode: entry.mode(),
                id: entry.id(),
            },
        };
        children.insert(entry.name().to_vec(), node);
    }
    Ok(Node::Directory {
        children,
        mode: 0o755,
    })
}

fn remove_path(root: &mut Node, path: &Path) {
    let components = path_components(path);
    let Some((first, rest)) = components.split_first() else {
        return;
    };
    let Node::Directory { children, .. } = root else {
        return;
    };
    if rest.is_empty() {
        children.remove(first);
        return;
    }
    if let Some(Node::Directory { .. }) = children.get_mut(first)
        && let Some(child) = children.get_mut(first)
    {
        remove_from_node(child, rest);
    }
}

fn remove_from_node(node: &mut Node, components: &[Vec<u8>]) {
    let Node::Directory { children, .. } = node else {
        return;
    };
    let Some((first, rest)) = components.split_first() else {
        return;
    };
    if rest.is_empty() {
        children.remove(first);
    } else if let Some(child) = children.get_mut(first) {
        remove_from_node(child, rest);
    }
}

fn insert_entry(root: &mut Node, entry: &ScannedEntry, id: ObjectId) -> Result<()> {
    let components = path_components(entry.relative_path());
    insert_node(
        root,
        &components,
        entry.kind(),
        entry.mode(),
        id,
        entry.relative_path(),
    )
}

fn insert_node(
    node: &mut Node,
    components: &[Vec<u8>],
    kind: EntryKind,
    mode: u32,
    id: ObjectId,
    path: &Path,
) -> Result<()> {
    let Some((first, rest)) = components.split_first() else {
        return Ok(());
    };
    let Node::Directory { children, .. } = node else {
        return Err(Error::InvalidWorkspace {
            path: path.to_path_buf(),
            reason: "path collides with a file",
        });
    };
    if rest.is_empty() {
        if kind == EntryKind::Directory {
            match children.get_mut(first) {
                Some(Node::Directory { mode: existing, .. }) => {
                    *existing = mode;
                    return Ok(());
                }
                Some(_) => {
                    return Err(Error::InvalidWorkspace {
                        path: path.to_path_buf(),
                        reason: "path collides with a file",
                    });
                }
                None => {
                    children.insert(
                        first.clone(),
                        Node::Directory {
                            children: BTreeMap::new(),
                            mode,
                        },
                    );
                    return Ok(());
                }
            }
        }
        if children.contains_key(first) {
            return Err(Error::InvalidWorkspace {
                path: path.to_path_buf(),
                reason: "duplicate workspace path",
            });
        }
        children.insert(first.clone(), Node::Leaf { kind, mode, id });
        return Ok(());
    }
    let child = children
        .entry(first.clone())
        .or_insert_with(|| Node::Directory {
            children: BTreeMap::new(),
            mode: 0o755,
        });
    insert_node(child, rest, kind, mode, id, path)
}

fn write_tree(vault: &Vault, node: &Node) -> Result<ObjectId> {
    let Node::Directory { children, .. } = node else {
        return Err(Error::InvalidWorkspace {
            path: PathBuf::from("."),
            reason: "root is not a directory",
        });
    };
    let mut entries = Vec::with_capacity(children.len());
    for (name, child) in children {
        match child {
            Node::Directory { mode, .. } => {
                let id = write_tree(vault, child)?;
                entries.push(TreeEntry::with_mode(
                    name.clone(),
                    EntryKind::Directory,
                    *mode,
                    id,
                ));
            }
            Node::Leaf { kind, mode, id } => {
                entries.push(TreeEntry::with_mode(name.clone(), *kind, *mode, *id));
            }
        }
    }
    vault.put_tree(&Tree::new(entries)?)
}

fn path_components(path: &Path) -> Vec<Vec<u8>> {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(path_bytes(name)),
            _ => None,
        })
        .collect()
}

#[cfg(unix)]
fn path_bytes(value: &std::ffi::OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    value.as_bytes().to_vec()
}

#[cfg(not(unix))]
fn path_bytes(value: &std::ffi::OsStr) -> Vec<u8> {
    value.to_string_lossy().as_bytes().to_vec()
}
