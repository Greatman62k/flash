//! Checkpoint construction and commit.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use crate::error::{Error, Result};
use crate::platform;
use crate::types::{ObjectId, Snapshot, SnapshotKind};
use crate::vault::cache::{StatCache, now_ms};
use crate::vault::{EntryKind, Tree, TreeEntry, Vault};
use crate::workspace::capture::{
    capture_file_for_checkpoint, capture_symlink_for_checkpoint, hash_file_nofollow,
};
use crate::workspace::{ScanPolicy, ScanReport, scan_workspace_report};

const MAX_SNAPSHOT_ATTEMPTS: usize = 5;
const SNAPSHOT_RETRY_BASE_MS: u64 = 200;

/// A snapshot built and stored but not yet made HEAD.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltSnapshot {
    pub snapshot_id: ObjectId,
    pub root_tree: ObjectId,
}

/// A built snapshot plus files the scan policy skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotBuildReport {
    pub built: BuiltSnapshot,
    pub skipped_files: Vec<PathBuf>,
}

/// A built root tree plus files the scan policy skipped, without snapshot metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeBuildReport {
    pub root_tree: ObjectId,
    pub skipped_files: Vec<PathBuf>,
}

/// Take the project lock, build a snapshot, and make it HEAD.
pub fn checkpoint(
    vault: &Vault,
    workspace: &Path,
    kind: SnapshotKind,
    label: Option<String>,
) -> Result<ObjectId> {
    let _lock = vault.lock()?;
    checkpoint_locked(vault, workspace, kind, label)
}

/// Build and commit a snapshot while the caller already holds the vault lock.
pub(crate) fn checkpoint_locked(
    vault: &Vault,
    workspace: &Path,
    kind: SnapshotKind,
    label: Option<String>,
) -> Result<ObjectId> {
    checkpoint_locked_with_modes(vault, workspace, kind, label, &HashMap::new())
}

/// Build and commit a snapshot with mode overrides while the caller holds the lock.
pub(crate) fn checkpoint_locked_with_modes(
    vault: &Vault,
    workspace: &Path,
    kind: SnapshotKind,
    label: Option<String>,
    mode_overrides: &HashMap<PathBuf, u32>,
) -> Result<ObjectId> {
    let report = build_snapshot_with_modes(
        vault,
        workspace,
        kind,
        label,
        &ScanPolicy::checkpoint(),
        mode_overrides,
    )?;
    commit_snapshot(vault, report.built.snapshot_id)?;
    Ok(report.built.snapshot_id)
}

/// Build and store a snapshot without changing HEAD.
pub fn build_snapshot(
    vault: &Vault,
    workspace: &Path,
    kind: SnapshotKind,
    label: Option<String>,
) -> Result<BuiltSnapshot> {
    Ok(build_snapshot_with_modes(
        vault,
        workspace,
        kind,
        label,
        &ScanPolicy::checkpoint(),
        &HashMap::new(),
    )?
    .built)
}

fn build_snapshot_with_modes(
    vault: &Vault,
    workspace: &Path,
    kind: SnapshotKind,
    label: Option<String>,
    policy: &ScanPolicy,
    mode_overrides: &HashMap<PathBuf, u32>,
) -> Result<SnapshotBuildReport> {
    build_snapshot_report_with_modes(vault, workspace, kind, label, policy, mode_overrides)
}

/// Build and store a snapshot with an explicit scan policy.
pub fn build_snapshot_report(
    vault: &Vault,
    workspace: &Path,
    kind: SnapshotKind,
    label: Option<String>,
    policy: &ScanPolicy,
) -> Result<SnapshotBuildReport> {
    build_snapshot_report_with_modes(vault, workspace, kind, label, policy, &HashMap::new())
}

/// Build and store a root tree without writing snapshot metadata. Callers decide
/// whether that tree represents a change worth committing.
pub(crate) fn build_tree_report(
    vault: &Vault,
    workspace: &Path,
    policy: &ScanPolicy,
) -> Result<TreeBuildReport> {
    build_tree_report_with_modes(vault, workspace, policy, &HashMap::new())
}

fn build_snapshot_report_with_modes(
    vault: &Vault,
    workspace: &Path,
    kind: SnapshotKind,
    label: Option<String>,
    policy: &ScanPolicy,
    mode_overrides: &HashMap<PathBuf, u32>,
) -> Result<SnapshotBuildReport> {
    ensure_free_space(vault.root())?;
    let cache_path = vault.root().join("cache");
    let mut cache = match StatCache::load(&cache_path) {
        Ok(cache) => cache,
        Err(_) => StatCache::new(),
    };

    let mut last_error = None;
    for attempt in 0..MAX_SNAPSHOT_ATTEMPTS {
        match build_snapshot_attempt(
            vault,
            workspace,
            kind,
            label.clone(),
            policy,
            &mut cache,
            mode_overrides,
        ) {
            Ok(report) => {
                cache.save(&cache_path)?;
                vault.save_verified_cache()?;
                return Ok(report);
            }
            Err(error)
                if matches!(error, Error::WorkspaceChanged { .. })
                    && attempt + 1 < MAX_SNAPSHOT_ATTEMPTS =>
            {
                last_error = Some(error);
                std::thread::sleep(retry_delay(attempt));
            }
            Err(error) => return Err(error),
        }
    }
    match last_error {
        Some(error) => Err(error),
        None => Err(Error::WorkspaceChanged {
            path: workspace.to_path_buf(),
        }),
    }
}

fn build_snapshot_attempt(
    vault: &Vault,
    workspace: &Path,
    kind: SnapshotKind,
    label: Option<String>,
    policy: &ScanPolicy,
    cache: &mut StatCache,
    mode_overrides: &HashMap<PathBuf, u32>,
) -> Result<SnapshotBuildReport> {
    let (root_tree, skipped_files) =
        build_tree_parts(vault, workspace, policy, cache, mode_overrides)?;
    let snapshot = Snapshot {
        root: root_tree,
        parent: vault.read_head()?,
        time_ms: now_ms(),
        kind,
        label,
    };
    let snapshot_id = vault.put_snapshot(&snapshot)?;
    Ok(SnapshotBuildReport {
        built: BuiltSnapshot {
            snapshot_id,
            root_tree,
        },
        skipped_files,
    })
}

fn build_tree_report_with_modes(
    vault: &Vault,
    workspace: &Path,
    policy: &ScanPolicy,
    mode_overrides: &HashMap<PathBuf, u32>,
) -> Result<TreeBuildReport> {
    let cache_path = vault.root().join("cache");
    let mut cache = match StatCache::load(&cache_path) {
        Ok(cache) => cache,
        Err(_) => StatCache::new(),
    };
    let mut last_error = None;
    for attempt in 0..MAX_SNAPSHOT_ATTEMPTS {
        match build_tree_parts(vault, workspace, policy, &mut cache, mode_overrides) {
            Ok((root_tree, skipped_files)) => {
                cache.save(&cache_path)?;
                vault.save_verified_cache()?;
                return Ok(TreeBuildReport {
                    root_tree,
                    skipped_files,
                });
            }
            Err(error)
                if matches!(error, Error::WorkspaceChanged { .. })
                    && attempt + 1 < MAX_SNAPSHOT_ATTEMPTS =>
            {
                last_error = Some(error);
                std::thread::sleep(retry_delay(attempt));
            }
            Err(error) => return Err(error),
        }
    }
    match last_error {
        Some(error) => Err(error),
        None => Err(Error::WorkspaceChanged {
            path: workspace.to_path_buf(),
        }),
    }
}

fn build_tree_parts(
    vault: &Vault,
    workspace: &Path,
    policy: &ScanPolicy,
    cache: &mut StatCache,
    mode_overrides: &HashMap<PathBuf, u32>,
) -> Result<(ObjectId, Vec<PathBuf>)> {
    let scan = scan_workspace_report(workspace, policy)?;
    let mut root = Node::Directory {
        children: BTreeMap::new(),
        mode: 0o755,
    };
    let mut captured: HashMap<PathBuf, ObjectId> = HashMap::new();
    for entry in &scan.entries {
        let (kind, id) = match entry.kind() {
            EntryKind::Directory => (EntryKind::Directory, ObjectId::from_bytes([0; 32])),
            EntryKind::File | EntryKind::ExecutableFile => {
                let id = capture_file_for_checkpoint(vault, entry.absolute_path(), cache)?;
                captured.insert(entry.relative_path().to_path_buf(), id);
                (entry.kind(), id)
            }
            EntryKind::Symlink => (
                EntryKind::Symlink,
                capture_symlink_for_checkpoint(vault, entry.absolute_path())?,
            ),
        };
        let mode = mode_overrides
            .get(entry.relative_path())
            .copied()
            .unwrap_or_else(|| entry.mode());
        insert_node(
            &mut root,
            &path_components(entry.relative_path())?,
            kind,
            mode,
            id,
            entry.relative_path(),
        )?;
    }

    let after = scan_workspace_report(workspace, policy)?;
    ensure_unchanged(&scan, &after, &captured)?;

    let root_tree = write_tree(vault, &root)?;
    Ok((root_tree, scan.skipped_large_files))
}

fn retry_delay(attempt: usize) -> Duration {
    let exponent = attempt.min(3) as u32;
    Duration::from_millis(SNAPSHOT_RETRY_BASE_MS.saturating_mul(1u64 << exponent))
}

/// Make a built snapshot the new HEAD.
pub fn commit_snapshot(vault: &Vault, snapshot_id: ObjectId) -> Result<()> {
    vault.write_head(snapshot_id)
}

enum Node {
    Directory {
        children: BTreeMap<Vec<u8>, Node>,
        mode: u32,
    },
    File {
        kind: EntryKind,
        mode: u32,
        id: ObjectId,
    },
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
        return Err(Error::InvalidWorkspace {
            path: path.to_path_buf(),
            reason: "empty relative path",
        });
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
                Some(Node::Directory {
                    mode: existing_mode,
                    ..
                }) => {
                    *existing_mode = mode;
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
        children.insert(first.clone(), Node::File { kind, mode, id });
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
            Node::File { kind, mode, id } => {
                entries.push(TreeEntry::with_mode(name.clone(), *kind, *mode, *id));
            }
        }
    }
    let tree = Tree::new(entries)?;
    vault.put_tree(&tree)
}

fn ensure_unchanged(
    before: &ScanReport,
    after: &ScanReport,
    captured: &HashMap<PathBuf, ObjectId>,
) -> Result<()> {
    if before.entries.len() != after.entries.len()
        || before.skipped_large_files != after.skipped_large_files
    {
        return Err(Error::WorkspaceChanged {
            path: first_difference(before, after),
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
        match left.kind() {
            EntryKind::Symlink => {
                if left.symlink_target() != right.symlink_target() {
                    return Err(Error::WorkspaceChanged {
                        path: left.relative_path().to_path_buf(),
                    });
                }
            }
            EntryKind::File | EntryKind::ExecutableFile => {
                // Metadata alone is not enough when the timestamps are inside
                // the filesystem clock tick. Verify the captured bytes match.
                if left.fingerprint().is_racy(now) || right.fingerprint().is_racy(now) {
                    let expected = captured.get(left.relative_path()).ok_or_else(|| {
                        Error::WorkspaceChanged {
                            path: left.relative_path().to_path_buf(),
                        }
                    })?;
                    let actual = match hash_file_nofollow(right.absolute_path()) {
                        Ok(actual) => actual,
                        Err(Error::NotRegularFile { .. }) => {
                            return Err(Error::WorkspaceChanged {
                                path: left.relative_path().to_path_buf(),
                            });
                        }
                        Err(error) => return Err(error),
                    };
                    if actual != *expected {
                        return Err(Error::WorkspaceChanged {
                            path: left.relative_path().to_path_buf(),
                        });
                    }
                }
            }
            EntryKind::Directory => {}
        }
    }
    Ok(())
}

fn first_difference(before: &ScanReport, after: &ScanReport) -> PathBuf {
    for (left, right) in before.entries.iter().zip(&after.entries) {
        if left.relative_path() != right.relative_path() {
            return left.relative_path().to_path_buf();
        }
    }
    before
        .entries
        .get(after.entries.len())
        .or_else(|| after.entries.get(before.entries.len()))
        .map(|entry| entry.relative_path().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn path_components(path: &Path) -> Result<Vec<Vec<u8>>> {
    let mut components = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => components.push(component_bytes(name)),
            _ => {
                return Err(Error::InvalidWorkspace {
                    path: path.to_path_buf(),
                    reason: "path contains a non-normal component",
                });
            }
        }
    }
    Ok(components)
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

fn ensure_free_space(path: &Path) -> Result<()> {
    let available = platform::available_bytes(path).map_err(|error| Error::Io {
        action: "check free space at",
        path: path.to_path_buf(),
        source: error,
    })?;
    if available < platform::FREE_SPACE_FLOOR {
        return Err(Error::LowDiskSpace {
            path: path.to_path_buf(),
            available,
            required: platform::FREE_SPACE_FLOOR,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;
    use crate::workspace::scan::set_before_stat_hook;

    #[test]
    fn ensure_unchanged_rejects_changes_between_scan_passes() {
        let temp = tempfile::tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::write(workspace.join("a.txt"), b"a").expect("write a");
        fs::write(workspace.join("b.txt"), b"b").expect("write b");
        let policy = ScanPolicy::checkpoint();
        let before = scan_workspace_report(&workspace, &policy).expect("first scan");
        fs::write(workspace.join("a.txt"), b"a changed").expect("change a");
        fs::write(workspace.join("b.txt"), b"b changed").expect("change b");
        let after = scan_workspace_report(&workspace, &policy).expect("second scan");
        assert!(matches!(
            ensure_unchanged(&before, &after, &HashMap::new()),
            Err(Error::WorkspaceChanged { .. })
        ));
    }

    #[test]
    fn ensure_unchanged_verifies_racy_metadata_against_captured_bytes() {
        use crate::vault::EntryKind;
        use crate::vault::cache::FileFingerprint;
        use crate::workspace::ScannedEntry;

        let temp = tempfile::tempdir().expect("temp dir");
        let path = temp.path().join("file.txt");
        std::fs::write(&path, b"new content").expect("write file");
        let fingerprint = FileFingerprint::new_for_test(11, i128::from(now_ms()) * 1_000_000, 0, 1);
        let entry = ScannedEntry::new_for_test(
            PathBuf::from("file.txt"),
            path.clone(),
            EntryKind::File,
            0o644,
            fingerprint,
            None,
        );
        let report = ScanReport {
            entries: vec![entry.clone()],
            skipped_large_files: Vec::new(),
        };
        let mut captured = HashMap::new();
        captured.insert(
            PathBuf::from("file.txt"),
            ObjectId::from_content(b"old content"),
        );
        assert!(matches!(
            ensure_unchanged(&report, &report, &captured),
            Err(Error::WorkspaceChanged { .. })
        ));
    }

    #[test]
    fn ensure_unchanged_compares_scan_time_symlink_targets() {
        use crate::vault::EntryKind;
        use crate::vault::cache::FileFingerprint;
        use crate::workspace::ScannedEntry;

        let fingerprint = FileFingerprint::new_for_test(0, 0, 0, 1);
        let left = ScannedEntry::new_for_test(
            PathBuf::from("link"),
            PathBuf::from("link"),
            EntryKind::Symlink,
            0o777,
            fingerprint,
            Some(PathBuf::from("a")),
        );
        let right = ScannedEntry::new_for_test(
            PathBuf::from("link"),
            PathBuf::from("link"),
            EntryKind::Symlink,
            0o777,
            fingerprint,
            Some(PathBuf::from("b")),
        );
        let before = ScanReport {
            entries: vec![left],
            skipped_large_files: Vec::new(),
        };
        let after = ScanReport {
            entries: vec![right],
            skipped_large_files: Vec::new(),
        };
        assert!(matches!(
            ensure_unchanged(&before, &after, &HashMap::new()),
            Err(Error::WorkspaceChanged { .. })
        ));
    }
    #[test]
    fn build_snapshot_retries_when_a_file_vanishes_during_scan() {
        let temp = tempfile::tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::write(workspace.join("vanish.txt"), b"vanish").expect("write vanish");
        fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");

        let hook_workspace = workspace.clone();
        let mut removed = false;
        set_before_stat_hook(Some(Box::new(move |relative| {
            if !removed && relative == Path::new("vanish.txt") {
                let _ = fs::remove_file(hook_workspace.join(relative));
                removed = true;
            }
        })));
        let result = build_snapshot_report(
            &vault,
            &workspace,
            SnapshotKind::Baseline,
            None,
            &ScanPolicy::checkpoint(),
        );
        set_before_stat_hook(None);

        let report = result.expect("snapshot should retry after a file vanishes");
        let restored = temp.path().join("restored");
        crate::restore::restore_to_new_dir(&vault, report.built.snapshot_id, &restored)
            .expect("restore");
        assert!(restored.join("keep.txt").is_file());
        assert!(!restored.join("vanish.txt").exists());
    }
    #[test]
    fn unchanged_checkpoint_reuses_verified_object_cache() {
        let temp = tempfile::tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        let file = workspace.join("file.txt");
        fs::write(&file, b"content").expect("write file");
        let handle = fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .expect("open file");
        handle
            .set_times(
                fs::FileTimes::new()
                    .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(10)),
            )
            .expect("set old mtime");
        drop(handle);
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("baseline");
        assert!(vault.root().join("VERIFIED").is_file());
        crate::vault::objects::clear_verified_object_cache_for_test();
        std::thread::sleep(std::time::Duration::from_millis(1_100));

        crate::vault::fs::set_hash_file_failure(true);
        let result = checkpoint(&vault, &workspace, SnapshotKind::Manual, None);
        crate::vault::fs::set_hash_file_failure(false);
        result.expect("unchanged cached object must not be rehashed");
    }
}
