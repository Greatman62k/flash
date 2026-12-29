//! Checkpoint construction and commit.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::error::{Error, Result};
use crate::platform;
use crate::progress;
use crate::types::{ObjectId, Snapshot, SnapshotKind};
use crate::vault::cache::{StatCache, now_ms};
use crate::vault::objects::{BlobBatch, CapturedBlob};
use crate::vault::{EntryKind, Tree, TreeEntry, Vault};
use crate::workspace::capture::{
    capture_file_for_checkpoint, capture_symlink_for_checkpoint, hash_file_nofollow,
};
use crate::workspace::{
    ScanPolicy, ScanReport, ScannedEntry, scan_workspace_consistency, scan_workspace_report,
};

const MAX_SNAPSHOT_ATTEMPTS: usize = 5;
const SNAPSHOT_RETRY_BASE_MS: u64 = 200;
const CAPTURE_THREADS: usize = 16;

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
///
/// A [`SnapshotKind::Guard`] save is the one in front of a command: it fails,
/// and the command must not run, if it takes the vault to its size limit.
pub fn checkpoint(
    vault: &Vault,
    workspace: &Path,
    kind: SnapshotKind,
    label: Option<String>,
) -> Result<ObjectId> {
    let _lock = vault.lock()?;
    let _perf = crate::perf::span("checkpoint.total");
    if kind == SnapshotKind::Guard {
        return gate::save_before_command(vault, workspace, label);
    }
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
    crate::perf::time("checkpoint.free_space", || {
        disk::ensure_free_space(vault.root(), kind)
    })?;
    // The limit stops history from growing through new saves. It must not stop
    // anyone from using the history already saved, so a restore's safety copy
    // is not refused: the save that crossed the limit is the one to restore.
    if kind != SnapshotKind::PreRestore {
        crate::perf::time("checkpoint.quota", || {
            crate::vault::quota::ensure_under_limit(vault)
        })?;
    }
    let cache_path = vault.root().join("cache");
    let mut cache = crate::perf::time("checkpoint.statcache_load", || {
        StatCache::load_or_new(&cache_path)
    });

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
                crate::perf::time("checkpoint.statcache_save", || {
                    cache.save_if_dirty(&cache_path)
                })?;
                crate::perf::time("checkpoint.verified_save", || vault.save_verified_cache())?;
                return Ok(report);
            }
            Err(error)
                if matches!(error, Error::WorkspaceChanged { .. })
                    && attempt + 1 < MAX_SNAPSHOT_ATTEMPTS =>
            {
                crate::perf::add("checkpoint.retries", 1);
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
    let snapshot_id =
        crate::perf::time("checkpoint.put_snapshot", || vault.put_snapshot(&snapshot))?;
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
    let mut cache = crate::perf::time("checkpoint.statcache_load", || {
        StatCache::load_or_new(&cache_path)
    });
    let mut last_error = None;
    for attempt in 0..MAX_SNAPSHOT_ATTEMPTS {
        match build_tree_parts(vault, workspace, policy, &mut cache, mode_overrides) {
            Ok((root_tree, skipped_files)) => {
                crate::perf::time("checkpoint.statcache_save", || {
                    cache.save_if_dirty(&cache_path)
                })?;
                crate::perf::time("checkpoint.verified_save", || vault.save_verified_cache())?;
                return Ok(TreeBuildReport {
                    root_tree,
                    skipped_files,
                });
            }
            Err(error)
                if matches!(error, Error::WorkspaceChanged { .. })
                    && attempt + 1 < MAX_SNAPSHOT_ATTEMPTS =>
            {
                crate::perf::add("checkpoint.retries", 1);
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
    // Before the scan, so that every timestamp it reads can be trusted later.
    let flush = crate::perf::time("tree.flush_syncfs", || {
        platform::flush_mapped_writes(workspace)
    })
    .map_err(|source| Error::Io {
        action: "flush pending writes in",
        path: workspace.to_path_buf(),
        source,
    })?;
    let scan = crate::perf::time("tree.scan", || scan_workspace_report(workspace, policy))?;
    crate::perf::add("tree.entries", scan.entries.len() as u64);
    let mut root = Node::Directory {
        children: BTreeMap::new(),
        mode: 0o755,
    };
    let mut captured: HashMap<PathBuf, ObjectId> = HashMap::new();
    let batch = BlobBatch::new();
    let (cached_ids, misses) =
        crate::perf::time("tree.cache_lookup", || look_up_cached(&scan, cache));
    let mut prefetched = crate::perf::time("tree.prefetch_capture", || {
        prefetch_blobs(vault, &misses, &batch)
    });
    let mut cached_hits: Vec<Option<ObjectId>> = vec![None; scan.entries.len()];
    let ids: Vec<ObjectId> = cached_ids.iter().map(|(_, id)| *id).collect();
    crate::perf::add("tree.cache_hits", ids.len() as u64);
    let verified = crate::perf::time("tree.verify_cached", || {
        vault.verify_blobs_cached_optional(&ids)
    })?;
    let phase = crate::perf::span("tree.assemble");
    for ((index, id), exists) in cached_ids.into_iter().zip(verified) {
        if exists {
            cached_hits[index] = Some(id);
        }
    }
    let racy_now = now_ms();
    for (index, entry) in scan.entries.iter().enumerate() {
        let (kind, id) = match entry.kind() {
            EntryKind::Directory => (EntryKind::Directory, ObjectId::from_bytes([0; 32])),
            EntryKind::File | EntryKind::ExecutableFile => {
                let id = match prefetched.remove(entry.absolute_path()) {
                    Some(blob) => {
                        let path = entry.absolute_path().to_path_buf();
                        let flushed_ms = flush.time_for(entry.device());
                        cache.insert_verified(path, blob.fingerprint, blob.id, flushed_ms);
                        blob.id
                    }
                    None => match cached_hits[index] {
                        Some(id) => id,
                        None => capture_file_for_checkpoint(
                            vault,
                            entry.absolute_path(),
                            cache,
                            &batch,
                            flush.time_for(entry.device()),
                        )?,
                    },
                };
                if entry.fingerprint().is_racy(racy_now) {
                    captured.insert(entry.relative_path().to_path_buf(), id);
                }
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

    drop(phase);
    let after = crate::perf::time("tree.consistency_scan", || {
        scan_workspace_consistency(workspace, &scan, policy)
    })?;
    crate::perf::time("tree.ensure_unchanged", || {
        ensure_unchanged(&scan, &after, &captured)
    })?;
    crate::perf::time("tree.forget_vanished", || {
        forget_vanished_files(cache, workspace, &scan, policy)
    });

    crate::perf::time("tree.batch_finish", || batch.finish(vault))?;
    let root_tree = crate::perf::time("tree.write_trees", || write_trees(vault, &root))?;
    Ok((root_tree, scan.skipped_files))
}

/// Drop cache entries below the workspace that the scan no longer finds, so
/// deleted files do not accumulate in the cache forever.
fn forget_vanished_files(
    cache: &mut StatCache,
    workspace: &Path,
    scan: &ScanReport,
    policy: &ScanPolicy,
) {
    // Only files are cached, and every scanned one is by now, so equal counts
    // leave nothing to drop. Counting folders too never matched.
    let files = scan
        .entries
        .iter()
        .filter(|entry| matches!(entry.kind(), EntryKind::File | EntryKind::ExecutableFile))
        .count();
    if cache.len() == files {
        return;
    }
    let mut present: HashSet<&Path> = HashSet::with_capacity(scan.entries.len());
    present.extend(scan.entries.iter().map(ScannedEntry::absolute_path));
    // A file the policy did not look at is not gone. Dropping its entry would
    // make the next full checkpoint copy it all over again.
    cache.retain(|path| match path.strip_prefix(workspace) {
        Ok(relative) => present.contains(path) || policy.may_omit(relative),
        Err(_) => true,
    });
}

/// Split the scanned files into those the cache knows, by position in the
/// scan, and the paths of those that must be read.
///
/// One lookup per file, against the fingerprint the scan already recorded, so
/// nothing is stat-ed here. The answer can be stale if a file changed after the
/// scan. That is harmless: the consistency check rejects a workspace that moved.
fn look_up_cached<'scan>(
    scan: &'scan ScanReport,
    cache: &StatCache,
) -> (Vec<(usize, ObjectId)>, Vec<&'scan Path>) {
    let mut hits = Vec::new();
    let mut misses = Vec::new();
    for (index, entry) in scan.entries.iter().enumerate() {
        if matches!(entry.kind(), EntryKind::File | EntryKind::ExecutableFile) {
            match cache.lookup_fingerprint(entry.absolute_path(), entry.fingerprint()) {
                Some(id) => hits.push((index, id)),
                None => misses.push(entry.absolute_path()),
            }
        }
    }
    (hits, misses)
}

/// Capture uncached files concurrently so the filesystem can group their syncs.
/// Failures are left out: the sequential pass retries them and reports the error.
pub(crate) fn prefetch_blobs(
    vault: &Vault,
    misses: &[&Path],
    batch: &BlobBatch,
) -> HashMap<PathBuf, CapturedBlob> {
    progress::expect_files(misses.len());
    let next = AtomicUsize::new(0);
    let done = Mutex::new(HashMap::with_capacity(misses.len()));
    std::thread::scope(|scope| {
        for _ in 0..CAPTURE_THREADS.min(misses.len()) {
            let progress = progress::current();
            let (next, done) = (&next, &done);
            scope.spawn(move || {
                let _counting = progress.install();
                while let Some(path) = misses.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if let Ok(blob) = vault.put_blob_from_file_deferred_batch(path, Some(batch))
                        && let Ok(mut done) = done.lock()
                    {
                        done.insert(path.to_path_buf(), blob);
                    }
                    progress::file_done();
                }
            });
        }
    });
    done.into_inner().unwrap_or_default()
}

fn retry_delay(attempt: usize) -> Duration {
    let exponent = attempt.min(3) as u32;
    Duration::from_millis(SNAPSHOT_RETRY_BASE_MS.saturating_mul(1u64 << exponent))
}

/// Build and store a snapshot under `policy`, without making it HEAD. The
/// caller holds the vault lock.
pub(crate) fn build_snapshot_with_policy(
    vault: &Vault,
    workspace: &Path,
    kind: SnapshotKind,
    label: Option<String>,
    policy: &ScanPolicy,
) -> Result<ObjectId> {
    let report =
        build_snapshot_report_with_modes(vault, workspace, kind, label, policy, &HashMap::new())?;
    Ok(report.built.snapshot_id)
}

/// Make a built snapshot the new HEAD.
pub fn commit_snapshot(vault: &Vault, snapshot_id: ObjectId) -> Result<()> {
    crate::perf::time("commit.write_head", || vault.write_head(snapshot_id))
}

pub(crate) enum Node {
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

pub(crate) fn insert_node(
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

/// Store every folder record, synced as one batch. They are all durable and in
/// place when this returns, so a snapshot may then refer to them.
pub(crate) fn write_trees(vault: &Vault, root: &Node) -> Result<ObjectId> {
    let batch = BlobBatch::for_trees();
    let id = write_tree(vault, root, &batch)?;
    batch.finish(vault)?;
    Ok(id)
}

fn write_tree(vault: &Vault, node: &Node, batch: &BlobBatch) -> Result<ObjectId> {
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
                let id = write_tree(vault, child, batch)?;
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
    vault.put_tree_batched(&tree, batch)
}

/// Check that nothing the snapshot captured moved while it was built.
///
/// Entries are compared by path, kind and mode. Files and symlinks are also
/// compared by their metadata, files by their bytes inside the racy window,
/// and symlinks by target. A directory is compared by path and mode only. Its timestamps move whenever
/// anything inside it is made or removed, so a swap file or temp file that
/// appears and goes again would fail a save whose entries are all unchanged,
/// and what the directory holds is already compared entry by entry: an entry
/// added or removed shows up in the list, and one replaced or rewritten shows
/// up in its own metadata.
fn ensure_unchanged(
    before: &ScanReport,
    after: &ScanReport,
    captured: &HashMap<PathBuf, ObjectId>,
) -> Result<()> {
    if before.entries.len() != after.entries.len() || before.skipped_files != after.skipped_files {
        return Err(Error::WorkspaceChanged {
            path: first_difference(before, after),
        });
    }
    let now = now_ms();
    for (left, right) in before.entries.iter().zip(&after.entries) {
        if left.relative_path() != right.relative_path()
            || left.kind() != right.kind()
            || left.mode() != right.mode()
        {
            return Err(Error::WorkspaceChanged {
                path: left.relative_path().to_path_buf(),
            });
        }
        match left.kind() {
            EntryKind::Symlink => {
                if left.fingerprint() != right.fingerprint()
                    || left.symlink_target() != right.symlink_target()
                {
                    return Err(Error::WorkspaceChanged {
                        path: left.relative_path().to_path_buf(),
                    });
                }
            }
            EntryKind::File | EntryKind::ExecutableFile => {
                if left.fingerprint() != right.fingerprint() {
                    return Err(Error::WorkspaceChanged {
                        path: left.relative_path().to_path_buf(),
                    });
                }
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

pub(crate) fn path_components(path: &Path) -> Result<Vec<Vec<u8>>> {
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

pub(crate) mod disk;
mod gate;
pub use disk::ensure_restore_possible;
#[cfg(test)]
mod consistency_tests;

#[cfg(test)]
mod prefetch_tests;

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
            skipped_files: Vec::new(),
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
            skipped_files: Vec::new(),
        };
        let after = ScanReport {
            entries: vec![right],
            skipped_files: Vec::new(),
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
