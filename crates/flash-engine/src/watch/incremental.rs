//! Event-path reconciliation for the timeline tree.

use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::error::{Error, Result};
use crate::types::ObjectId;
use crate::vault::cache::{StatCache, now_ms};
use crate::vault::objects::BlobBatch;
use crate::vault::shared_cache;
use crate::vault::{EntryKind, Vault};
use crate::workspace::capture::{capture_file_for_checkpoint, capture_symlink_for_checkpoint};
use crate::workspace::{ScanPolicy, ScanReport, ScannedEntry};

use super::node::TreeEdit;
use super::targets::{
    Targets, forget_vanished_files, is_directory_entry, plan_targets, scan_targets,
};

/// Rebuild the previous root after changing only the requested paths.
///
/// Event paths are scanned with their whole subtree. Each immediate parent is
/// refreshed as a single entry, so a new or removed child keeps the parent's
/// directory entry and mode without rescanning its other children.
pub(crate) fn incremental_tree(
    vault: &Vault,
    workspace: &Path,
    previous_root: ObjectId,
    event_paths: &[PathBuf],
    policy: &ScanPolicy,
) -> Result<(ObjectId, Vec<PathBuf>)> {
    let targets = plan_targets(event_paths)?;
    let cache_path = vault.root().join("cache");
    let mut cache = crate::perf::time("inc.cache_checkout", || shared_cache::checkout(&cache_path));
    let saved = save_with_retries(
        vault,
        workspace,
        previous_root,
        &targets,
        policy,
        &mut cache,
    );
    // Hand the cache back even when the save failed: its entries are valid.
    // It is written to disk only when it changed and is due.
    let handed_back = crate::perf::time("inc.cache_checkin", || {
        shared_cache::checkin(&cache_path, cache, Instant::now())
    });
    let saved = saved?;
    handed_back?;
    Ok(saved)
}

fn save_with_retries(
    vault: &Vault,
    workspace: &Path,
    previous_root: ObjectId,
    targets: &Targets,
    policy: &ScanPolicy,
    cache: &mut StatCache,
) -> Result<(ObjectId, Vec<PathBuf>)> {
    let mut last_error = None;
    for attempt in 0..5 {
        match incremental_attempt(vault, workspace, previous_root, targets, policy, cache) {
            // The verified-object record is not written here: the watcher
            // flushes it on its tick, so a save pays for objects, not for a
            // rewrite of every record.
            Ok(saved) => return Ok(saved),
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
    targets: &Targets,
    policy: &ScanPolicy,
    cache: &mut StatCache,
) -> Result<(ObjectId, Vec<PathBuf>)> {
    let scan = crate::perf::time("inc.scan", || scan_targets(workspace, targets, policy))?;
    let captured = crate::perf::time("inc.capture", || capture_scan(vault, &scan, cache))?;
    let consistency = crate::perf::time("inc.rescan", || scan_targets(workspace, targets, policy))?;
    ensure_unchanged(&scan, &consistency, &captured)?;
    crate::perf::time("inc.forget_vanished", || {
        forget_vanished_files(cache, workspace, targets, &scan, policy)
    });

    let mut tree = crate::perf::time("inc.tree_load", || TreeEdit::load(vault, previous_root))?;
    let _edit = crate::perf::span("inc.tree_edit_and_write");
    for target in &targets.deep {
        tree.remove_path(target)?;
    }
    for parent in &targets.parents {
        // A parent that is still a directory keeps its other children; only a
        // file that stood in for it must go.
        if is_directory_entry(&scan, parent) {
            tree.remove_leaf(parent)?;
        } else {
            tree.remove_path(parent)?;
        }
    }
    for (entry, id) in &captured {
        tree.insert_entry(entry, *id)?;
    }
    crate::perf::time("inc.sync_blob_dir", || vault.sync_blob_dir())?;
    let root_tree = crate::perf::time("inc.tree_write", || tree.write())?;
    Ok((root_tree, scan.skipped_files))
}

fn capture_scan(
    vault: &Vault,
    scan: &ScanReport,
    cache: &mut StatCache,
) -> Result<Vec<(ScannedEntry, ObjectId)>> {
    let batch = BlobBatch::new();
    let mut captured = Vec::with_capacity(scan.entries.len());
    for entry in &scan.entries {
        let id = match entry.kind() {
            EntryKind::Directory => ObjectId::from_bytes([0; 32]),
            EntryKind::File | EntryKind::ExecutableFile => {
                capture_file_for_checkpoint(vault, entry.absolute_path(), cache, &batch, 0)?
            }
            EntryKind::Symlink => capture_symlink_for_checkpoint(vault, entry.absolute_path())?,
        };
        captured.push((entry.clone(), id));
    }
    batch.finish(vault)?;
    Ok(captured)
}

/// Compare two scans of the same targets. `captured` is in `before`'s entry
/// order, so entry `index` of each lines up without a search.
pub(super) fn ensure_unchanged(
    before: &ScanReport,
    after: &ScanReport,
    captured: &[(ScannedEntry, ObjectId)],
) -> Result<()> {
    if before.entries.len() != after.entries.len() || before.skipped_files != after.skipped_files {
        return Err(Error::WorkspaceChanged {
            path: PathBuf::from("."),
        });
    }
    let now = now_ms();
    for (index, (left, right)) in before.entries.iter().zip(&after.entries).enumerate() {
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
                .get(index)
                .filter(|(entry, _)| entry.relative_path() == left.relative_path())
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
