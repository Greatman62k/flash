//! Snapshot preview and restore.

mod changes;
mod fs;
mod timeline;

pub use changes::{Loss, Removal, removals_since};

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs as std_fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::checkpoint::checkpoint_locked_with_modes;
use crate::error::{Error, Result};
use crate::platform;
use crate::types::{ObjectId, SnapshotKind};
use crate::vault::cache::{FileFingerprint, StatCache, now_ms};
use crate::vault::{EntryKind, ObjectKind, Tree, Vault};
use crate::workspace::capture::hash_file_nofollow;
use crate::workspace::{PathFilter, ScanPolicy, ScannedEntry, scan_workspace};

use fs::{
    RelaxedModes, apply_directory_modes, apply_final_directory_modes, io_error, name_to_path,
    path_to_bytes, prepare_new_target, relax_unreadable_directories, remove_stale_restore_temps,
    remove_workspace_entry, should_remove_extra,
};
#[cfg(not(unix))]
use fs::{write_snapshot_file, write_snapshot_file_deferred};

const GIT_LOCK_WAIT: Duration = Duration::from_secs(5);
const GIT_LOCK_POLL: Duration = Duration::from_millis(100);
static NEXT_PIN: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    static RESTORE_WRITES: std::cell::RefCell<Vec<PathBuf>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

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
    /// Always `false`: a preview does not hash the stored blobs. A restore
    /// verifies every blob it is about to write before it changes anything.
    pub blobs_verified: bool,
}

/// What an in-place restore changed and which snapshot protects its prior state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReport {
    pub pre_restore_snapshot: ObjectId,
    pub restored: Vec<PathBuf>,
    pub removed: Vec<PathBuf>,
}

pub(super) struct SnapshotFile {
    pub(super) path: PathBuf,
    pub(super) kind: EntryKind,
    pub(super) id: ObjectId,
    pub(super) mode: u32,
}

struct LockedPin {
    path: PathBuf,
    _file: std_fs::File,
}

impl Drop for LockedPin {
    fn drop(&mut self) {
        let _ = std_fs::remove_file(&self.path);
    }
}

/// Verify every object needed by a snapshot without writing anything.
pub fn verify_snapshot(vault: &Vault, snapshot_id: ObjectId) -> Result<()> {
    let _perf_fn = crate::perf::span("restore.verify_snapshot_full");
    verify_snapshot_with(vault, snapshot_id, false)
}

/// Like `verify_snapshot`, but a blob whose stored metadata is unchanged since
/// it was last verified is not hashed again. This is the trust model the
/// checkpoint already uses for cache hits.
fn verify_snapshot_cached(vault: &Vault, snapshot_id: ObjectId) -> Result<()> {
    let _perf_fn = crate::perf::span("restore.verify_snapshot_cached");
    verify_snapshot_with(vault, snapshot_id, true)
}

fn verify_snapshot_with(vault: &Vault, snapshot_id: ObjectId, cached: bool) -> Result<()> {
    let snapshot = vault.read_snapshot(snapshot_id)?;
    let mut files = Vec::new();
    collect_files(
        vault,
        snapshot.root,
        Path::new(""),
        &PathFilter::default(),
        &mut files,
    )?;
    verify_blobs(vault, files.iter(), cached)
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
    let _perf_fn = crate::perf::span("restore.preview");
    let filter = PathFilter::new(paths)?;
    let snapshot = vault.read_snapshot(snapshot_id)?;
    let mut files = Vec::new();
    collect_files(vault, snapshot.root, Path::new(""), &filter, &mut files)?;
    ensure_matches(snapshot_id, &filter, &files)?;
    timeline::keep_live_repositories(&mut files, snapshot.kind, workspace, &filter);
    let snapshot_kinds: HashMap<PathBuf, EntryKind> = files
        .iter()
        .map(|file| (file.path.clone(), file.kind))
        .collect();
    let snapshot_has_git = files.iter().any(|file| is_git_path(&file.path));
    let current_entries = scan_workspace(workspace, &ScanPolicy::checkpoint())?;
    let cache = StatCache::load_or_new(&vault.root().join("cache"));
    let current = current_entries_map(&current_entries, &cache)?;
    let plan = removal_plan(
        &current_entries,
        &snapshot_kinds,
        &filter,
        exact,
        snapshot_has_git,
        crate::backfill::is_source_only(&snapshot),
    );

    let mut changes = Vec::new();
    for file in &files {
        let action = match current.get(&file.path) {
            None => Some(RestoreAction::Add),
            Some(current)
                if current.kind == file.kind
                    && current.id == file.id
                    && current.mode == file.mode =>
            {
                None
            }
            Some(_) => Some(RestoreAction::Modify),
        };
        if let Some(action) = action {
            changes.push(RestoreChange {
                path: file.path.clone(),
                action,
            });
        }
    }
    for path in plan {
        if !snapshot_kinds.contains_key(&path) {
            changes.push(RestoreChange {
                path,
                action: RestoreAction::Remove,
            });
        }
    }
    changes.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(RestorePreview {
        changes,
        blobs_verified: false,
    })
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
    let _perf_fn = crate::perf::span("restore.to_new_dir");
    let _pin = vault.pin_snapshot(snapshot_id)?;
    let filter = PathFilter::new(paths)?;
    let snapshot = vault.read_snapshot(snapshot_id)?;
    let mut files = Vec::new();
    collect_files(vault, snapshot.root, Path::new(""), &filter, &mut files)?;
    ensure_matches(snapshot_id, &filter, &files)?;
    verify_blobs(vault, files.iter(), false)?;
    let target = prepare_new_target(target)?;

    #[cfg(unix)]
    {
        let mut batch = fs::RestoreBatch::new(&target)?;
        let mut dirty_directories = BTreeSet::new();
        for file in &files {
            if let Some(directory) = batch.write_snapshot_file(vault, file)? {
                dirty_directories.insert(directory);
            }
        }
        batch.finish()?;
        for directory in &dirty_directories {
            platform::sync_dir(directory)
                .map_err(|error| io_error("sync directory", directory, error))?;
        }
    }
    #[cfg(not(unix))]
    for file in &files {
        write_snapshot_file(vault, &target, file)?;
    }
    let references: Vec<&SnapshotFile> = files.iter().collect();
    apply_directory_modes(&target, &references)?;
    Ok(())
}

/// Restore the newest Guard snapshot in place.
pub fn undo_in_place(vault: &Vault, workspace: &Path) -> Result<RestoreReport> {
    let guard = crate::history::latest_guard_snapshot(vault)?.ok_or(Error::NoGuardSnapshot)?;
    restore_in_place(vault, guard, workspace, true)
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
    let _perf_fn = crate::perf::span("restore.in_place_total");
    let _pin = vault.pin_snapshot(snapshot_id)?;
    let filter = PathFilter::new(paths)?;
    let snapshot = vault.read_snapshot(snapshot_id)?;
    let mut files = Vec::new();
    collect_files(vault, snapshot.root, Path::new(""), &filter, &mut files)?;
    ensure_matches(snapshot_id, &filter, &files)?;

    // Hold the vault lock across the pre-restore checkpoint and the entire
    // in-place mutation so checkpoints, watcher saves and other restores
    // cannot interleave.
    let _lock = vault.lock()?;
    let mut relaxed = relax_unreadable_directories(workspace)?;
    wait_for_git_locks(workspace)?;
    timeline::keep_live_repositories(&mut files, snapshot.kind, workspace, &filter);
    let pre_restore_snapshot = checkpoint_locked_with_modes(
        vault,
        workspace,
        SnapshotKind::PreRestore,
        Some("before restore".to_string()),
        &relaxed.original_modes,
    )?;
    let _pre_pin = pin_locked(vault, pre_restore_snapshot)?;
    // The checkpoint has just stored or verified these blobs, so the cached
    // check is enough; the public `flash verify` still hashes every byte.
    verify_snapshot_cached(vault, pre_restore_snapshot)?;
    #[cfg(test)]
    run_after_pre_restore_hook(pre_restore_snapshot);

    // Nothing has been changed yet, so a corrupt blob stops the restore here
    // and is reported as it is. The pre-restore snapshot is already saved.
    let prepared = match prepare_apply(
        vault,
        workspace,
        pre_restore_snapshot,
        &files,
        exact,
        &filter,
        crate::backfill::is_source_only(&snapshot),
    ) {
        Ok(prepared) => prepared,
        Err(error) => {
            relaxed.restore_all();
            return Err(error);
        }
    };

    remove_stale_restore_temps(workspace, &files);
    match apply_in_place(vault, workspace, &files, prepared, &mut relaxed) {
        Ok((restored, removed)) => Ok(RestoreReport {
            pre_restore_snapshot,
            restored,
            removed,
        }),
        Err(error) => {
            relaxed.restore_all();
            Err(Error::RestoreFailed {
                pre_restore_snapshot,
                reason: error.to_string(),
            })
        }
    }
}

/// The workspace as it stands right before an in-place restore writes to it.
struct PreparedApply {
    entries: Vec<ScannedEntry>,
    current: HashMap<PathBuf, CurrentEntry>,
    plan: HashSet<PathBuf>,
    /// Planned removals that can wait until everything is written: paths the
    /// snapshot does not have, and that no snapshot path needs out of the way.
    deferred: HashSet<PathBuf>,
    /// Every existing file or symlink the restore will delete or overwrite, as
    /// the pre-restore snapshot captured it.
    verified: HashMap<PathBuf, Verified>,
}

/// A file or symlink that matched the pre-restore snapshot when it was checked.
#[derive(Debug, Clone, Copy)]
struct Verified {
    kind: EntryKind,
    id: ObjectId,
    fingerprint: FileFingerprint,
}

/// Scan the workspace, plan the changes, and check everything that can be
/// checked before the first one. Nothing is changed, so a failure leaves the
/// workspace as it was:
///
/// - every blob that will be written is intact, and
/// - every file about to be overwritten or deleted is still what the
///   pre-restore snapshot captured, so no edit made since the checkpoint is
///   lost without a copy.
fn prepare_apply(
    vault: &Vault,
    workspace: &Path,
    pre_restore_snapshot: ObjectId,
    files: &[SnapshotFile],
    exact: bool,
    filter: &PathFilter,
    source_only: bool,
) -> Result<PreparedApply> {
    let _perf_fn = crate::perf::span("restore.prepare");
    let snapshot_kinds: HashMap<PathBuf, EntryKind> = files
        .iter()
        .map(|file| (file.path.clone(), file.kind))
        .collect();
    let snapshot_has_git = files.iter().any(|file| is_git_path(&file.path));
    let current_entries = scan_workspace(workspace, &ScanPolicy::checkpoint())?;
    let cache = StatCache::load_or_new(&vault.root().join("cache"));
    let current = current_entries_map(&current_entries, &cache)?;
    let plan = removal_plan(
        &current_entries,
        &snapshot_kinds,
        filter,
        exact,
        snapshot_has_git,
        source_only,
    );

    // Files that already match are left alone, so their blobs are not read.
    let pending: Vec<&SnapshotFile> = files
        .iter()
        .filter(|file| {
            current
                .get(&file.path)
                .is_none_or(|state| !entry_matches_target(workspace, &file.path, file, state))
        })
        .collect();
    verify_blobs(vault, pending.iter().copied(), false)?;

    let verified = verify_against_pre_restore(
        vault,
        pre_restore_snapshot,
        workspace,
        &current_entries,
        &current,
        &plan,
        &pending,
    )?;
    let deferred = plan
        .iter()
        .filter(|path| can_wait_for_writes(path, &snapshot_kinds))
        .cloned()
        .collect();
    Ok(PreparedApply {
        entries: current_entries,
        current,
        plan,
        deferred,
        verified,
    })
}

/// Whether removing `path` can wait until the snapshot has been written: the
/// snapshot has nothing at `path`, and nothing above it that is not a
/// directory (a file there needs this whole subtree gone first).
fn can_wait_for_writes(path: &Path, snapshot_kinds: &HashMap<PathBuf, EntryKind>) -> bool {
    !snapshot_kinds.contains_key(path)
        && !path.ancestors().skip(1).any(|ancestor| {
            snapshot_kinds
                .get(ancestor)
                .is_some_and(|kind| *kind != EntryKind::Directory)
        })
}

/// Check that each existing file or symlink the restore will delete or
/// overwrite is exactly what the pre-restore snapshot holds for that path.
///
/// Files are hashed from disk, not through the stat cache: this is the last
/// look before a delete that nothing else backs up. Only the files that will
/// be touched are read.
fn verify_against_pre_restore(
    vault: &Vault,
    pre_restore_snapshot: ObjectId,
    workspace: &Path,
    entries: &[ScannedEntry],
    current: &HashMap<PathBuf, CurrentEntry>,
    plan: &HashSet<PathBuf>,
    pending: &[&SnapshotFile],
) -> Result<HashMap<PathBuf, Verified>> {
    let _perf_fn = crate::perf::span("restore.verify_vs_pre");
    let overwritten: HashSet<&Path> = pending
        .iter()
        .filter(|file| file.kind != EntryKind::Directory)
        .map(|file| file.path.as_path())
        .collect();
    let touched: Vec<&ScannedEntry> = entries
        .iter()
        .filter(|entry| {
            entry.kind() != EntryKind::Directory
                && (plan.contains(entry.relative_path())
                    || overwritten.contains(entry.relative_path()))
        })
        .collect();
    if touched.is_empty() {
        return Ok(HashMap::new());
    }

    let snapshot = vault.read_snapshot(pre_restore_snapshot)?;
    let mut captured_files = Vec::new();
    collect_files(
        vault,
        snapshot.root,
        Path::new(""),
        &PathFilter::default(),
        &mut captured_files,
    )?;
    let captured: HashMap<&Path, (EntryKind, ObjectId)> = captured_files
        .iter()
        .map(|file| (file.path.as_path(), (file.kind, file.id)))
        .collect();

    let mut verified = HashMap::new();
    for entry in touched {
        let path = entry.relative_path();
        let changed = || Error::ChangedBeforeRestore {
            path: path.to_path_buf(),
        };
        let absolute = workspace.join(path);
        let still_scanned = || {
            std_fs::symlink_metadata(&absolute).is_ok_and(|metadata| {
                FileFingerprint::from_metadata(&metadata) == entry.fingerprint()
            })
        };
        if !still_scanned() {
            return Err(changed());
        }
        let id = match entry.kind() {
            EntryKind::File | EntryKind::ExecutableFile => hash_file_nofollow(&absolute)?,
            _ => current
                .get(path)
                .map(|state| state.id)
                .ok_or_else(changed)?,
        };
        // A write during the hash would leave an id that belongs to neither
        // the old content nor the new.
        if !still_scanned() || captured.get(path) != Some(&(entry.kind(), id)) {
            return Err(changed());
        }
        verified.insert(
            path.to_path_buf(),
            Verified {
                kind: entry.kind(),
                id,
                fingerprint: entry.fingerprint(),
            },
        );
    }
    Ok(verified)
}

/// Right before a delete or overwrite: the entry must still be the one that
/// was checked. An entry that is already gone is fine. A racy timestamp proves
/// nothing, so such a file is hashed again.
fn ensure_still_verified(workspace: &Path, path: &Path, verified: &Verified) -> Result<()> {
    let absolute = workspace.join(path);
    let metadata = match std_fs::symlink_metadata(&absolute) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io_error("stat", &absolute, error)),
    };
    let unchanged = FileFingerprint::from_metadata(&metadata) == verified.fingerprint
        && (!verified.fingerprint.is_racy(now_ms())
            || !matches!(verified.kind, EntryKind::File | EntryKind::ExecutableFile)
            || hash_file_nofollow(&absolute)? == verified.id);
    if unchanged {
        Ok(())
    } else {
        Err(Error::ChangedBeforeRestore {
            path: path.to_path_buf(),
        })
    }
}

/// Delete the planned entries that are (`later`) or are not deferred: files
/// and symlinks first, then directories, deepest first.
fn remove_planned(
    workspace: &Path,
    prepared: &mut PreparedApply,
    later: bool,
    removed: &mut Vec<PathBuf>,
) -> Result<()> {
    let _perf_fn = crate::perf::span("restore.remove");
    let selected =
        |path: &Path| prepared.plan.contains(path) && prepared.deferred.contains(path) == later;
    for entry in &prepared.entries {
        let path = entry.relative_path();
        if selected(path) && entry.kind() != EntryKind::Directory {
            if let Some(verified) = prepared.verified.get(path) {
                ensure_still_verified(workspace, path, verified)?;
            }
            remove_workspace_entry(workspace, path, false)?;
            // The path may be taken by something new; the old check is spent.
            prepared.verified.remove(path);
            removed.push(path.to_path_buf());
        }
    }
    let mut directories: Vec<&ScannedEntry> = prepared
        .entries
        .iter()
        .filter(|entry| selected(entry.relative_path()) && entry.kind() == EntryKind::Directory)
        .collect();
    directories.sort_by_cached_key(|entry| Reverse(entry.relative_path().components().count()));
    for entry in directories {
        let path = entry.relative_path();
        remove_workspace_entry(workspace, path, true)?;
        removed.push(path.to_path_buf());
    }
    Ok(())
}

fn apply_in_place(
    vault: &Vault,
    workspace: &Path,
    files: &[SnapshotFile],
    mut prepared: PreparedApply,
    relaxed: &mut RelaxedModes,
) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let _perf_fn = crate::perf::span("restore.apply");
    #[cfg(test)]
    if take_fail_apply() {
        return Err(Error::InvalidWorkspace {
            path: workspace.to_path_buf(),
            reason: "injected test failure",
        });
    }
    #[cfg(test)]
    run_after_prepare_hook();

    // Only what stands in the snapshot's way goes first. Everything else that
    // is deleted waits until the snapshot is written, so a failed write never
    // leaves those deletions done.
    let mut removed = Vec::new();
    remove_planned(workspace, &mut prepared, false, &mut removed)?;

    let mut dirty_directories = BTreeSet::new();
    let apply_result = (|| -> Result<Vec<PathBuf>> {
        let mut restored = Vec::new();
        #[cfg(unix)]
        let mut batch = fs::RestoreBatch::new(workspace)?;
        for file in files {
            if let Some(state) = prepared.current.get(&file.path)
                && entry_matches_target(workspace, &file.path, file, state)
            {
                continue;
            }
            if let Some(verified) = prepared.verified.get(&file.path) {
                ensure_still_verified(workspace, &file.path, verified)?;
            }
            #[cfg(test)]
            restore_write_record(&file.path);
            if file.kind == EntryKind::Directory {
                dirty_directories.insert(workspace.join(&file.path));
            }
            #[cfg(unix)]
            if let Some(directory) = batch.write_snapshot_file(vault, file)? {
                dirty_directories.insert(directory);
            }
            #[cfg(not(unix))]
            if let Some(directory) = write_snapshot_file_deferred(vault, workspace, file)? {
                dirty_directories.insert(directory);
            }
            restored.push(file.path.clone());
        }
        #[cfg(unix)]
        batch.finish()?;
        Ok(restored)
    })();
    let sync_result = dirty_directories
        .iter()
        .try_for_each(|directory| platform::sync_dir(directory));
    let restored = apply_result?;
    if let Err(error) = sync_result {
        return Err(Error::Io {
            action: "sync restored directories",
            path: workspace.to_path_buf(),
            source: error,
        });
    }
    remove_planned(workspace, &mut prepared, true, &mut removed)?;
    let references: Vec<&SnapshotFile> = files.iter().collect();
    apply_final_directory_modes(workspace, &references, relaxed)?;
    Ok((restored, removed))
}

/// Entries to delete before the snapshot is written.
///
/// `current` must be in scan order (sorted by path, component-wise), which
/// keeps every directory's descendants right behind it: a conflicting
/// directory takes its subtree with one forward walk.
fn removal_plan(
    current: &[ScannedEntry],
    snapshot_kinds: &HashMap<PathBuf, EntryKind>,
    filter: &PathFilter,
    exact: bool,
    snapshot_has_git: bool,
    source_only: bool,
) -> HashSet<PathBuf> {
    debug_assert!(
        current
            .windows(2)
            .all(|pair| pair[0].relative_path() <= pair[1].relative_path()),
        "removal_plan needs entries in scan order"
    );
    let mut plan = HashSet::new();
    // Extra entries that stay because the snapshot never looked at them.
    let mut spared = Vec::new();
    for (index, entry) in current.iter().enumerate() {
        let path = entry.relative_path().to_path_buf();
        match snapshot_kinds.get(&path) {
            Some(kind) if *kind == entry.kind() => {}
            Some(kind) if *kind == EntryKind::Directory => {
                plan.insert(path);
            }
            Some(_) => {
                if entry.kind() == EntryKind::Directory {
                    plan.extend(
                        current[index + 1..]
                            .iter()
                            .map(ScannedEntry::relative_path)
                            .take_while(|other| other.starts_with(&path))
                            .map(Path::to_path_buf),
                    );
                }
                plan.insert(path);
            }
            None => {
                let is_directory = entry.kind() == EntryKind::Directory;
                if source_only && crate::backfill::is_deferred(&path, is_directory) {
                    spared.push(path);
                } else if filter.matches(&path)
                    && should_remove_extra(&path, exact, snapshot_has_git)
                {
                    plan.insert(path);
                }
            }
        }
    }
    // Nor may a folder above a spared entry go.
    for path in spared {
        for folder in path.ancestors().skip(1) {
            if !snapshot_kinds.contains_key(folder) {
                plan.remove(folder);
            }
        }
    }
    plan
}

fn is_git_path(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(std::path::Component::Normal(name)) if name == OsStr::new(".git")
    )
}

/// Check the stored blob of every file and symlink in `files`, once per id:
/// a full hash, or with `cached` only when its metadata changed.
fn verify_blobs<'a>(
    vault: &Vault,
    files: impl Iterator<Item = &'a SnapshotFile>,
    cached: bool,
) -> Result<()> {
    let mut seen = HashSet::new();
    for file in files {
        if file.kind == EntryKind::Directory || !seen.insert(file.id) {
            continue;
        }
        if cached {
            vault.verify_object_cached(ObjectKind::Blob, file.id)?;
        } else {
            vault.verify_object(ObjectKind::Blob, file.id)?;
        }
    }
    Ok(())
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
            EntryKind::Directory => {
                let before = files.len();
                collect_files(vault, entry.id(), &path, filter, files)?;
                if filter.matches(&path) || files.len() > before {
                    files.push(SnapshotFile {
                        path: path.clone(),
                        kind: EntryKind::Directory,
                        id: ObjectId::from_bytes([0; 32]),
                        mode: entry.mode(),
                    });
                }
            }
            kind if filter.matches(&path) => {
                files.push(SnapshotFile {
                    path,
                    kind,
                    id: entry.id(),
                    mode: entry.mode(),
                });
            }
            _ => {}
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
struct CurrentEntry {
    kind: EntryKind,
    id: ObjectId,
    mode: u32,
    fingerprint: FileFingerprint,
}

/// Content ids of the scanned entries. A file whose stat fingerprint matches a
/// non-racy cache entry keeps its cached id; every other file is hashed.
fn current_entries_map(
    entries: &[ScannedEntry],
    cache: &StatCache,
) -> Result<HashMap<PathBuf, CurrentEntry>> {
    let mut files = HashMap::new();
    for entry in entries {
        let id = match entry.kind() {
            EntryKind::File | EntryKind::ExecutableFile => {
                match cache.lookup_fingerprint(entry.absolute_path(), entry.fingerprint()) {
                    Some(id) => id,
                    None => hash_file_nofollow(entry.absolute_path())?,
                }
            }
            EntryKind::Symlink => {
                let target = entry
                    .symlink_target()
                    .ok_or_else(|| Error::InvalidWorkspace {
                        path: entry.relative_path().to_path_buf(),
                        reason: "symlink target missing from scan",
                    })?;
                ObjectId::from_content(&path_to_bytes(target))
            }
            EntryKind::Directory => ObjectId::from_bytes([0; 32]),
        };
        files.insert(
            entry.relative_path().to_path_buf(),
            CurrentEntry {
                kind: entry.kind(),
                id,
                mode: entry.mode(),
                fingerprint: entry.fingerprint(),
            },
        );
    }
    Ok(files)
}

fn entry_matches_target(
    workspace: &Path,
    path: &Path,
    target: &SnapshotFile,
    current: &CurrentEntry,
) -> bool {
    current.kind == target.kind
        && current.id == target.id
        && current.mode == target.mode
        && std_fs::symlink_metadata(workspace.join(path))
            .is_ok_and(|metadata| FileFingerprint::from_metadata(&metadata) == current.fingerprint)
}

fn pin_locked(vault: &Vault, id: ObjectId) -> Result<LockedPin> {
    let pins = vault.root().join("pins");
    platform::create_private_dir_all(&pins)
        .map_err(|error| io_error("create pin directory", &pins, error))?;
    let sequence = NEXT_PIN.fetch_add(1, Ordering::Relaxed);
    let temp_path = pins.join(format!(".tmp-pin-{}-{sequence}", std::process::id()));
    let mut file = platform::create_temp_file(&temp_path)
        .map_err(|error| io_error("create pin", &temp_path, error))?;
    let result = (|| -> Result<PathBuf> {
        file.write_all(b"pin\n")
            .map_err(|error| io_error("write pin", &temp_path, error))?;
        platform::sync_file(&file).map_err(|error| io_error("sync pin", &temp_path, error))?;
        file.lock()
            .map_err(|error| io_error("lock pin", &temp_path, error))?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = pins.join(format!(
            "{}.{}.{}.{}",
            id.to_hex(),
            std::process::id(),
            nanos,
            sequence
        ));
        std_fs::rename(&temp_path, &path).map_err(|error| io_error("rename pin", &path, error))?;
        platform::sync_dir(&pins).map_err(|error| io_error("sync directory", &pins, error))?;
        Ok(path)
    })();
    match result {
        Ok(path) => Ok(LockedPin { path, _file: file }),
        Err(error) => {
            let _ = std_fs::remove_file(&temp_path);
            Err(error)
        }
    }
}

fn wait_for_git_locks(workspace: &Path) -> Result<()> {
    let _perf_fn = crate::perf::span("restore.git_lock_wait");
    let git_dir = workspace.join(".git");
    let metadata = match std_fs::symlink_metadata(&git_dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io_error("stat", &git_dir, error)),
    };
    if !metadata.is_dir() {
        return Ok(());
    }
    let deadline = Instant::now() + GIT_LOCK_WAIT;
    loop {
        match find_git_lock(&git_dir)? {
            None => return Ok(()),
            Some(lock) if Instant::now() >= deadline => {
                return Err(Error::GitLocked { path: lock });
            }
            Some(_) => std::thread::sleep(GIT_LOCK_POLL),
        }
    }
}

fn find_git_lock(dir: &Path) -> Result<Option<PathBuf>> {
    let entries = std_fs::read_dir(dir).map_err(|error| io_error("read directory", dir, error))?;
    for entry in entries {
        let entry = entry.map_err(|error| io_error("read directory entry", dir, error))?;
        let file_type = entry
            .file_type()
            .map_err(|error| io_error("stat", &entry.path(), error))?;
        if file_type.is_dir() {
            if entry.file_name() == OsStr::new("objects") {
                continue;
            }
            if let Some(lock) = find_git_lock(&entry.path())? {
                return Ok(Some(lock));
            }
        } else if file_type.is_file() && ends_with_lock(&entry.file_name()) {
            return Ok(Some(entry.path()));
        }
    }
    Ok(None)
}

#[cfg(unix)]
fn ends_with_lock(name: &OsStr) -> bool {
    use std::os::unix::ffi::OsStrExt;

    name.as_bytes().ends_with(b".lock")
}

#[cfg(not(unix))]
fn ends_with_lock(name: &OsStr) -> bool {
    name.to_string_lossy().ends_with(".lock")
}

#[cfg(test)]
type AfterPreRestoreHook = Box<dyn FnMut(ObjectId)>;

#[cfg(test)]
thread_local! {
    static AFTER_PRE_RESTORE_HOOK: std::cell::RefCell<Option<AfterPreRestoreHook>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_after_pre_restore_hook(hook: Option<AfterPreRestoreHook>) {
    AFTER_PRE_RESTORE_HOOK.with(|slot| *slot.borrow_mut() = hook);
}

#[cfg(test)]
fn run_after_pre_restore_hook(id: ObjectId) {
    AFTER_PRE_RESTORE_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().as_mut() {
            hook(id);
        }
    });
}

#[cfg(test)]
type AfterPrepareHook = Box<dyn FnMut()>;

#[cfg(test)]
thread_local! {
    static AFTER_PREPARE_HOOK: std::cell::RefCell<Option<AfterPrepareHook>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn set_after_prepare_hook(hook: Option<AfterPrepareHook>) {
    AFTER_PREPARE_HOOK.with(|slot| *slot.borrow_mut() = hook);
}

#[cfg(test)]
fn run_after_prepare_hook() {
    AFTER_PREPARE_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().as_mut() {
            hook();
        }
    });
}

#[cfg(test)]
thread_local! {
    static FAIL_APPLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn set_fail_apply(fail: bool) {
    FAIL_APPLY.with(|slot| slot.set(fail));
}

#[cfg(test)]
fn take_fail_apply() -> bool {
    FAIL_APPLY.with(|slot| slot.replace(false))
}

#[cfg(test)]
fn restore_write_record(path: &Path) {
    RESTORE_WRITES.with(|writes| writes.borrow_mut().push(path.to_path_buf()));
}

#[cfg(test)]
fn restore_written_names() -> Vec<String> {
    RESTORE_WRITES.with(|writes| {
        writes
            .borrow()
            .iter()
            .filter_map(|path| path.to_str().map(str::to_string))
            .collect()
    })
}

#[cfg(test)]
mod plan_tests;

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::checkpoint::checkpoint;

    #[test]
    fn cached_snapshot_verification_still_catches_a_changed_blob() {
        let temp = tempfile::tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        std::fs::create_dir_all(&workspace).expect("create workspace");
        std::fs::write(workspace.join("a.txt"), b"alpha").expect("write a");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let snapshot =
            checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("checkpoint");

        verify_snapshot_cached(&vault, snapshot).expect("first cached verify");
        verify_snapshot_cached(&vault, snapshot).expect("second cached verify");

        let snapshot_data = vault.read_snapshot(snapshot).expect("read snapshot");
        let tree = Tree::decode(
            &vault
                .read_object(ObjectKind::Tree, snapshot_data.root)
                .expect("read tree"),
        )
        .expect("decode tree");
        let blob = tree.entries().first().expect("one entry").id();
        std::fs::write(vault.object_path(ObjectKind::Blob, blob), b"corrupt").expect("corrupt");

        assert!(matches!(
            verify_snapshot_cached(&vault, snapshot),
            Err(Error::CorruptObject { .. })
        ));
        assert!(matches!(
            verify_snapshot(&vault, snapshot),
            Err(Error::CorruptObject { .. })
        ));
    }

    #[test]
    fn in_place_restore_skips_files_that_already_match() {
        let temp = tempfile::tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        std::fs::create_dir_all(&workspace).expect("create workspace");
        for name in ["unchanged-a", "unchanged-b", "changed"] {
            std::fs::write(workspace.join(format!("{name}.txt")), format!("{name} old"))
                .expect("write initial");
        }
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let guard =
            checkpoint(&vault, &workspace, SnapshotKind::Guard, None).expect("guard checkpoint");
        std::fs::write(workspace.join("changed.txt"), b"changed new").expect("modify one");
        restore_in_place(&vault, guard, &workspace, true).expect("restore in place");
        let working_writes = restore_written_names()
            .into_iter()
            .filter(|path| path.ends_with(".txt"))
            .collect::<Vec<_>>();
        assert_eq!(
            working_writes,
            vec!["changed.txt".to_string()],
            "only the changed working file should be rewritten"
        );
        assert_eq!(
            std::fs::read(workspace.join("changed.txt")).expect("read restored"),
            b"changed old"
        );
        assert_eq!(
            std::fs::read(workspace.join("unchanged-a.txt")).expect("read unchanged"),
            b"unchanged-a old"
        );
    }

    #[test]
    fn in_place_restore_holds_lock_and_pins_pre_restore_snapshot() {
        let temp = tempfile::tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        std::fs::create_dir_all(&workspace).expect("create workspace");
        std::fs::write(workspace.join("a.txt"), b"a").expect("write a");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let snapshot =
            checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");
        std::fs::write(workspace.join("a.txt"), b"b").expect("write b");

        let observed = Arc::new(Mutex::new((false, false)));
        let vault_hook = vault.clone();
        let observed_hook = Arc::clone(&observed);
        set_after_pre_restore_hook(Some(Box::new(move |pre_id| {
            let lock_free = vault_hook.try_lock().expect("try lock").is_none();
            let pinned = vault_hook
                .pinned_snapshots()
                .expect("pins")
                .contains(&pre_id);
            *observed_hook.lock().expect("lock observed") = (lock_free, pinned);
        })));
        let report =
            restore_in_place(&vault, snapshot, &workspace, false).expect("restore in place");
        set_after_pre_restore_hook(None);

        let (lock_free, pinned) = *observed.lock().expect("lock observed");
        assert!(lock_free, "vault lock was not held during restore");
        assert!(pinned, "pre-restore snapshot was not pinned during restore");
        assert!(
            !vault
                .pinned_snapshots()
                .expect("pins after")
                .contains(&report.pre_restore_snapshot)
        );
    }

    /// A workspace with `a.txt`, snapshotted, then edited so that a restore
    /// would overwrite `a.txt` and (exact) delete `extra.txt`.
    fn edited_workspace() -> (tempfile::TempDir, PathBuf, Vault, ObjectId) {
        let temp = tempfile::tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        std::fs::create_dir_all(&workspace).expect("create workspace");
        std::fs::write(workspace.join("a.txt"), b"a").expect("write a");
        std::fs::write(workspace.join("b.txt"), b"b").expect("write b");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let snapshot =
            checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");
        std::fs::write(workspace.join("a.txt"), b"edited a").expect("edit a");
        std::fs::write(workspace.join("b.txt"), b"edited b").expect("edit b");
        std::fs::write(workspace.join("extra.txt"), b"extra").expect("write extra");
        (temp, workspace, vault, snapshot)
    }

    #[test]
    fn restore_stops_when_a_file_it_would_overwrite_changed_after_the_checkpoint() {
        let (_temp, workspace, vault, snapshot) = edited_workspace();
        let edited = workspace.join("a.txt");
        set_after_pre_restore_hook(Some(Box::new(move |_| {
            std::fs::write(&edited, b"typed after the checkpoint").expect("late edit");
        })));
        let result = restore_in_place(&vault, snapshot, &workspace, true);
        set_after_pre_restore_hook(None);

        assert!(
            matches!(&result, Err(Error::ChangedBeforeRestore { path }) if path == Path::new("a.txt")),
            "{result:?}"
        );
        // Nothing was changed: not the late edit, and not the other files.
        let read = |name: &str| std::fs::read(workspace.join(name)).expect("read");
        assert_eq!(read("a.txt"), b"typed after the checkpoint");
        assert_eq!(read("b.txt"), b"edited b");
        assert_eq!(read("extra.txt"), b"extra");
    }

    #[test]
    fn restore_stops_when_a_file_it_would_delete_changed_after_the_checkpoint() {
        let (_temp, workspace, vault, snapshot) = edited_workspace();
        let extra = workspace.join("extra.txt");
        set_after_pre_restore_hook(Some(Box::new(move |_| {
            std::fs::write(&extra, b"extra, then more").expect("late edit");
        })));
        let result = restore_in_place(&vault, snapshot, &workspace, true);
        set_after_pre_restore_hook(None);

        assert!(
            matches!(&result, Err(Error::ChangedBeforeRestore { path }) if path == Path::new("extra.txt")),
            "{result:?}"
        );
        let read = |name: &str| std::fs::read(workspace.join(name)).expect("read");
        assert_eq!(read("extra.txt"), b"extra, then more");
        assert_eq!(read("a.txt"), b"edited a");
    }

    #[test]
    fn restore_stops_when_a_file_changes_between_the_check_and_the_write() {
        let (_temp, workspace, vault, snapshot) = edited_workspace();
        let edited = workspace.join("b.txt");
        set_after_prepare_hook(Some(Box::new(move || {
            std::fs::write(&edited, b"typed during the restore").expect("late edit");
        })));
        let result = restore_in_place(&vault, snapshot, &workspace, true);
        set_after_prepare_hook(None);

        match result {
            Err(Error::RestoreFailed { reason, .. }) => {
                assert!(reason.contains("b.txt changed after"), "{reason}");
            }
            other => panic!("expected RestoreFailed, got {other:?}"),
        }
        let read = |name: &str| std::fs::read(workspace.join(name)).expect("read");
        assert_eq!(read("b.txt"), b"typed during the restore");
        // Deletions that can wait had not started.
        assert_eq!(read("extra.txt"), b"extra");
    }

    #[test]
    fn a_failed_write_leaves_the_files_it_would_have_deleted() {
        let (_temp, workspace, vault, snapshot) = edited_workspace();
        // `b.txt` is written after `a.txt`. Its blob is intact when the restore
        // checks it and torn right after, so the write itself fails.
        let blob = vault.object_path(ObjectKind::Blob, ObjectId::from_content(b"b"));
        set_after_prepare_hook(Some(Box::new(move || {
            std::fs::write(&blob, b"torn").expect("corrupt blob");
        })));
        let result = restore_in_place(&vault, snapshot, &workspace, true);
        set_after_prepare_hook(None);

        let pre_restore_snapshot = match result {
            Err(Error::RestoreFailed {
                pre_restore_snapshot,
                ..
            }) => pre_restore_snapshot,
            other => panic!("expected RestoreFailed, got {other:?}"),
        };
        let read = |name: &str| std::fs::read(workspace.join(name)).expect("read");
        assert_eq!(read("a.txt"), b"a", "written before the failure");
        assert_eq!(
            read("extra.txt"),
            b"extra",
            "deleted only after every write"
        );

        // The failed restore is intentionally not an implicit transaction.
        // Its pre-restore snapshot must, however, be usable to recover the
        // exact state that existed before the partial write.
        restore_in_place(&vault, pre_restore_snapshot, &workspace, true)
            .expect("recover the pre-restore state");
        assert_eq!(read("a.txt"), b"edited a");
        assert_eq!(read("b.txt"), b"edited b");
        assert_eq!(read("extra.txt"), b"extra");
    }

    #[test]
    fn a_failed_restore_names_a_command_whose_snapshot_survives_garbage_collection() {
        let (_temp, workspace, vault, snapshot) = edited_workspace();
        let blob = vault.object_path(ObjectKind::Blob, ObjectId::from_content(b"b"));
        set_after_prepare_hook(Some(Box::new(move || {
            std::fs::write(&blob, b"torn").expect("corrupt blob");
        })));
        let result = restore_in_place(&vault, snapshot, &workspace, true);
        set_after_prepare_hook(None);
        let error = result.expect_err("the write fails");
        let Error::RestoreFailed {
            pre_restore_snapshot,
            ..
        } = &error
        else {
            panic!("expected RestoreFailed, got {error:?}");
        };
        let pre_restore_snapshot = *pre_restore_snapshot;

        // The message carries the whole recovery command, with the full id
        // that `flash restore` parses.
        let message = error.to_string();
        assert!(
            message.contains(&format!("`flash restore {pre_restore_snapshot} --yes`")),
            "{message}"
        );
        assert!(message.contains("partially modified"), "{message}");

        // The person keeps working, so a newer snapshot follows and the
        // pre-restore snapshot is no longer the latest one. A garbage
        // collection pass inside the retention window still keeps it and every
        // blob it needs; only the window protects it now.
        std::fs::write(workspace.join("later.txt"), b"later").expect("later edit");
        checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("later checkpoint");
        let time_ms = vault
            .read_snapshot(pre_restore_snapshot)
            .expect("read the pre-restore snapshot")
            .time_ms;
        crate::collect_garbage(&vault, time_ms + 1_000, crate::vault::DEFAULT_RETENTION_MS)
            .expect("collect garbage");
        restore_in_place(&vault, pre_restore_snapshot, &workspace, true)
            .expect("recover after the collection pass");
        let read = |name: &str| std::fs::read(workspace.join(name)).expect("read");
        assert_eq!(read("a.txt"), b"edited a");
        assert_eq!(read("b.txt"), b"edited b");
        assert_eq!(read("extra.txt"), b"extra");
    }

    #[test]
    fn deletions_follow_the_writes_but_conflicts_clear_the_way_first() {
        let temp = tempfile::tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        std::fs::create_dir_all(workspace.join("d")).expect("create d");
        std::fs::write(workspace.join("x"), b"file").expect("write x");
        std::fs::write(workspace.join("d/keep.txt"), b"keep").expect("write keep");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let snapshot =
            checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");

        // `x` becomes a directory and `d` becomes a file; each blocks a write.
        std::fs::remove_file(workspace.join("x")).expect("remove x");
        std::fs::create_dir_all(workspace.join("x/sub")).expect("create x");
        std::fs::write(workspace.join("x/sub/inner.txt"), b"inner").expect("write inner");
        std::fs::remove_dir_all(workspace.join("d")).expect("remove d");
        std::fs::write(workspace.join("d"), b"now a file").expect("write d");
        std::fs::write(workspace.join("extra.txt"), b"extra").expect("write extra");

        let report = restore_in_place(&vault, snapshot, &workspace, true).expect("restore");
        assert_eq!(std::fs::read(workspace.join("x")).expect("x"), b"file");
        assert_eq!(
            std::fs::read(workspace.join("d/keep.txt")).expect("keep"),
            b"keep"
        );
        assert!(!workspace.join("extra.txt").exists());
        // The blocking entries are removed before the extra file.
        let position = |name: &str| {
            report
                .removed
                .iter()
                .position(|path| path == Path::new(name))
                .unwrap_or_else(|| panic!("{name} not removed: {:?}", report.removed))
        };
        assert!(position("x/sub/inner.txt") < position("extra.txt"));
        assert!(position("d") < position("extra.txt"));
    }

    #[cfg(unix)]
    #[test]
    fn in_place_restore_leaves_skipped_fifo_and_socket_untouched() {
        use std::os::unix::fs::FileTypeExt;
        use std::os::unix::net::UnixListener;
        use std::process::Command;

        let temp = tempfile::tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        let ignored = workspace.join("node_modules");
        std::fs::create_dir_all(&ignored).expect("create ignored directory");
        std::fs::write(ignored.join("managed.txt"), b"before").expect("write managed");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let snapshot =
            checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");

        // Short names keep the socket path under macOS's 104-byte limit.
        let fifo = ignored.join("p");
        let status = Command::new("mkfifo").arg(&fifo).status().expect("mkfifo");
        assert!(status.success(), "mkfifo failed: {status}");
        let socket = ignored.join("s");
        let listener = UnixListener::bind(&socket).expect("create socket");
        drop(listener);

        std::fs::write(ignored.join("managed.txt"), b"after").expect("edit managed");
        std::fs::write(ignored.join("extra.txt"), b"remove me").expect("write extra");

        let report = restore_in_place(&vault, snapshot, &workspace, true).expect("restore");

        assert_eq!(
            std::fs::read(ignored.join("managed.txt")).expect("read restored"),
            b"before"
        );
        assert!(
            !ignored.join("extra.txt").exists(),
            "ordinary extra files are still removed"
        );
        assert!(
            std::fs::symlink_metadata(&fifo)
                .expect("FIFO remains")
                .file_type()
                .is_fifo()
        );
        assert!(
            std::fs::symlink_metadata(&socket)
                .expect("socket remains")
                .file_type()
                .is_socket()
        );
        assert!(
            !report
                .removed
                .iter()
                .any(|path| path == Path::new("node_modules/p"))
        );
        assert!(
            !report
                .removed
                .iter()
                .any(|path| path == Path::new("node_modules/s"))
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn restoring_many_files_batches_file_syncs() {
        let temp = tempfile::tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        std::fs::create_dir_all(&workspace).expect("create workspace");
        for index in 0..100 {
            std::fs::write(workspace.join(format!("f{index}.txt")), b"before").expect("write");
        }
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let snapshot =
            checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");
        for index in 0..100 {
            std::fs::write(workspace.join(format!("f{index}.txt")), b"after").expect("edit");
        }
        super::fs::reset_restore_sync_counts();
        restore_in_place(&vault, snapshot, &workspace, false).expect("restore");
        let (file_syncs, batch_syncs) = super::fs::restore_sync_counts();
        assert!(
            batch_syncs > 0,
            "restore did not use batch syncfs: file_syncs={file_syncs}, batch_syncs={batch_syncs}"
        );
        assert!(
            file_syncs < 50,
            "restore still synced files individually: file_syncs={file_syncs}"
        );
    }

    #[test]
    fn in_place_restore_wraps_apply_failure_with_pre_restore_snapshot() {
        let temp = tempfile::tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        std::fs::create_dir_all(&workspace).expect("create workspace");
        std::fs::write(workspace.join("a.txt"), b"a").expect("write a");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let snapshot =
            checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");
        std::fs::write(workspace.join("a.txt"), b"b").expect("write b");

        set_fail_apply(true);
        let result = restore_in_place(&vault, snapshot, &workspace, false);
        set_fail_apply(false);

        match result {
            Err(Error::RestoreFailed {
                pre_restore_snapshot,
                reason,
            }) => {
                assert!(reason.contains("injected test failure"), "{reason}");
                assert!(vault.read_snapshot(pre_restore_snapshot).is_ok());
            }
            other => panic!("expected RestoreFailed, got {other:?}"),
        }
    }
}
