//! The first snapshot in two steps, so `flash on` can finish early.
//!
//! [`checkpoint_source`] saves everything the timeline saves: source, `.env`,
//! Git's files and the files Git tracks. [`backfill`] then copies the folders
//! the timeline skips, a chunk at a time so that other saves are not held up,
//! and ends with an ordinary full checkpoint.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::thread;
use std::time::Duration;

use crate::checkpoint::{
    build_snapshot_with_policy, checkpoint_locked, commit_snapshot, disk, prefetch_blobs,
};
use crate::error::{Error, Result};
use crate::platform;
use crate::types::{ObjectId, Snapshot, SnapshotKind};
use crate::vault::EntryKind;
use crate::vault::cache::StatCache;
use crate::vault::objects::BlobBatch;
use crate::vault::{Vault, quota};
use crate::watch::WatchConfig;
use crate::workspace::{ScanPolicy, ScannedEntry, scan_workspace_report};

/// Label of a Baseline that left the skipped folders for [`backfill`].
pub const SOURCE_ONLY_LABEL: &str = "on (source only)";
/// Label of the full snapshot that [`backfill`] ends with.
pub const COMPLETE_LABEL: &str = "on (complete)";

/// Most files and bytes copied while the vault lock is held once.
const CHUNK_FILES: usize = 1000;
const CHUNK_BYTES: u64 = 256 * 1024 * 1024;
/// Lets a waiting save take the lock between two chunks.
const BETWEEN_CHUNKS: Duration = Duration::from_millis(10);

/// The folder names the first step leaves out.
fn deferred_names() -> Vec<std::ffi::OsString> {
    WatchConfig::default().skip_directories
}

/// Whether `name` is a folder the first step leaves out.
fn is_deferred_name(names: &[std::ffi::OsString], name: &OsStr) -> bool {
    names.iter().any(|deferred| deferred == name)
}

/// Whether a source-only snapshot may lack this entry because of where it is.
pub(crate) fn is_deferred(relative: &Path, is_directory: bool) -> bool {
    let names = deferred_names();
    let folders = if is_directory {
        Some(relative)
    } else {
        relative.parent()
    };
    folders
        .into_iter()
        .flat_map(Path::components)
        .any(|part| matches!(part, Component::Normal(name) if is_deferred_name(&names, name)))
}

/// Whether the workspace has any folder worth leaving for later. Without one
/// a single full checkpoint is just as quick.
pub fn needs_deferral(workspace: &Path) -> bool {
    let names = deferred_names();
    let mut pending = vec![workspace.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let name = entry.file_name();
            if is_deferred_name(&names, &name) {
                return true;
            }
            if name != ".git" {
                pending.push(entry.path());
            }
        }
    }
    false
}

/// Save a Baseline without the skipped folders, except `tracked_files` in them.
/// The caller holds the vault lock, so that what it records about the missing
/// folders cannot be undone by a copy that is just finishing.
pub fn checkpoint_source_locked(
    vault: &Vault,
    workspace: &Path,
    tracked_files: Vec<PathBuf>,
) -> Result<ObjectId> {
    let policy = ScanPolicy {
        skip_directories: deferred_names(),
        tracked_files: tracked_files.into(),
        ..ScanPolicy::checkpoint()
    };
    let built = build_snapshot_with_policy(
        vault,
        workspace,
        SnapshotKind::Baseline,
        Some(SOURCE_ONLY_LABEL.to_string()),
        &policy,
    )?;
    commit_snapshot(vault, built)?;
    Ok(built)
}

/// Whether this snapshot is one that [`checkpoint_source`] made.
pub fn is_source_only(snapshot: &Snapshot) -> bool {
    snapshot.kind == SnapshotKind::Baseline && snapshot.label.as_deref() == Some(SOURCE_ONLY_LABEL)
}

/// Copy the skipped folders, then save a full snapshot. Returns `None` when
/// `keep_going` said to stop. Copies already made are kept and reused.
/// `copied` is told how many of the files still missing are done, and
/// `finished` runs under the vault lock once the full snapshot is HEAD.
pub fn backfill(
    vault: &Vault,
    workspace: &Path,
    keep_going: &dyn Fn() -> bool,
    copied: &dyn Fn(usize, usize),
    finished: &dyn Fn(),
) -> Result<Option<ObjectId>> {
    // Before the scan, as in a checkpoint, so its timestamps can be trusted.
    let flush = platform::flush_mapped_writes(workspace).map_err(|source| Error::Io {
        action: "flush pending writes in",
        path: workspace.to_path_buf(),
        source,
    })?;
    let scan = scan_workspace_report(workspace, &ScanPolicy::checkpoint())?;
    let cache = StatCache::load_or_new(&vault.root().join("cache"));
    let missing: Vec<&ScannedEntry> = scan
        .entries
        .iter()
        .filter(|entry| matches!(entry.kind(), EntryKind::File | EntryKind::ExecutableFile))
        .filter(|entry| is_deferred(entry.relative_path(), false))
        .filter(|entry| {
            cache
                .lookup_fingerprint(entry.absolute_path(), entry.fingerprint())
                .is_none()
        })
        .collect();
    drop(cache);

    let mut rest = missing.as_slice();
    copied(0, missing.len());
    while !rest.is_empty() {
        if !keep_going() {
            return Ok(None);
        }
        let (chunk, later) = rest.split_at(chunk_len(rest));
        copy_chunk(vault, chunk, |device| flush.time_for(device))?;
        rest = later;
        copied(missing.len() - rest.len(), missing.len());
        thread::sleep(BETWEEN_CHUNKS);
    }
    if !keep_going() {
        return Ok(None);
    }
    let _lock = vault.lock()?;
    let id = checkpoint_locked(
        vault,
        workspace,
        SnapshotKind::Baseline,
        Some(COMPLETE_LABEL.to_string()),
    )?;
    finished();
    Ok(Some(id))
}

/// How many of `files` to take in one chunk: at least one.
fn chunk_len(files: &[&ScannedEntry]) -> usize {
    let mut bytes = 0;
    let fitting = files
        .iter()
        .take(CHUNK_FILES)
        .take_while(|entry| {
            bytes += fs::symlink_metadata(entry.absolute_path()).map_or(0, |file| file.len());
            bytes <= CHUNK_BYTES
        })
        .count();
    fitting.max(1)
}

/// Store these files and remember them in the stat cache. A file that has
/// vanished or is changing is left for the final checkpoint.
fn copy_chunk(
    vault: &Vault,
    chunk: &[&ScannedEntry],
    flushed_ms: impl Fn(u64) -> u64,
) -> Result<()> {
    let _lock = vault.lock()?;
    disk::ensure_free_space(vault.root(), SnapshotKind::Baseline)?;
    quota::ensure_under_limit(vault)?;
    let paths: Vec<&Path> = chunk.iter().map(|entry| entry.absolute_path()).collect();
    let devices: HashMap<&Path, u64> = chunk
        .iter()
        .map(|entry| (entry.absolute_path(), entry.device()))
        .collect();
    let batch = BlobBatch::new();
    let captured = prefetch_blobs(vault, &paths, &batch);
    batch.finish(vault)?;
    let cache_path = vault.root().join("cache");
    let mut cache = StatCache::load_or_new(&cache_path);
    for (path, blob) in captured {
        let device = devices.get(path.as_path()).copied().unwrap_or_default();
        cache.insert_verified(path, blob.fingerprint, blob.id, flushed_ms(device));
    }
    cache.save_if_dirty(&cache_path)?;
    vault.save_verified_cache()
}
