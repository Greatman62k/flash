//! Snapshot preview and restore.

mod fs;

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
use crate::vault::cache::FileFingerprint;
use crate::vault::{EntryKind, ObjectKind, Tree, Vault};
use crate::workspace::capture::hash_file_nofollow;
use crate::workspace::{PathFilter, ScanPolicy, ScannedEntry, scan_workspace};

use fs::{
    RelaxedModes, apply_directory_modes, apply_final_directory_modes, io_error, name_to_path,
    path_to_bytes, prepare_new_target, relax_unreadable_directories, remove_workspace_entry,
    should_remove_extra, write_snapshot_file, write_snapshot_file_deferred,
};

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
    let snapshot_kinds: HashMap<PathBuf, EntryKind> = files
        .iter()
        .map(|file| (file.path.clone(), file.kind))
        .collect();
    let snapshot_has_git = files.iter().any(|file| is_git_path(&file.path));
    let current_entries = scan_workspace(workspace, &ScanPolicy::checkpoint())?;
    let current = current_entries_map(&current_entries)?;
    let plan = removal_plan(
        &current_entries,
        &snapshot_kinds,
        &filter,
        exact,
        snapshot_has_git,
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
    let _pin = vault.pin_snapshot(snapshot_id)?;
    let filter = PathFilter::new(paths)?;
    let snapshot = vault.read_snapshot(snapshot_id)?;
    let mut files = Vec::new();
    collect_files(vault, snapshot.root, Path::new(""), &filter, &mut files)?;
    ensure_matches(snapshot_id, &filter, &files)?;
    let target = prepare_new_target(target)?;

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
    let pre_restore_snapshot = checkpoint_locked_with_modes(
        vault,
        workspace,
        SnapshotKind::PreRestore,
        Some("before restore".to_string()),
        &relaxed.original_modes,
    )?;
    let _pre_pin = pin_locked(vault, pre_restore_snapshot)?;
    verify_snapshot(vault, pre_restore_snapshot)?;
    #[cfg(test)]
    run_after_pre_restore_hook(pre_restore_snapshot);

    match apply_in_place(vault, workspace, &files, exact, &filter, &mut relaxed) {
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

fn apply_in_place(
    vault: &Vault,
    workspace: &Path,
    files: &[SnapshotFile],
    exact: bool,
    filter: &PathFilter,
    relaxed: &mut RelaxedModes,
) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    #[cfg(test)]
    if take_fail_apply() {
        return Err(Error::InvalidWorkspace {
            path: workspace.to_path_buf(),
            reason: "injected test failure",
        });
    }
    let snapshot_kinds: HashMap<PathBuf, EntryKind> = files
        .iter()
        .map(|file| (file.path.clone(), file.kind))
        .collect();
    let snapshot_has_git = files.iter().any(|file| is_git_path(&file.path));
    let current_entries = scan_workspace(workspace, &ScanPolicy::checkpoint())?;
    let current = current_entries_map(&current_entries)?;
    let plan = removal_plan(
        &current_entries,
        &snapshot_kinds,
        filter,
        exact,
        snapshot_has_git,
    );

    let mut removed = Vec::new();
    for entry in &current_entries {
        let path = entry.relative_path();
        if plan.contains(path) && entry.kind() != EntryKind::Directory {
            remove_workspace_entry(workspace, path, false)?;
            removed.push(path.to_path_buf());
        }
    }
    let mut directories: Vec<&ScannedEntry> = current_entries
        .iter()
        .filter(|entry| {
            plan.contains(entry.relative_path()) && entry.kind() == EntryKind::Directory
        })
        .collect();
    directories.sort_by(|left, right| {
        right
            .relative_path()
            .components()
            .count()
            .cmp(&left.relative_path().components().count())
    });
    for entry in directories {
        let path = entry.relative_path();
        remove_workspace_entry(workspace, path, true)?;
        removed.push(path.to_path_buf());
    }

    let mut dirty_directories = BTreeSet::new();
    let apply_result = (|| -> Result<Vec<PathBuf>> {
        let mut restored = Vec::new();
        for file in files {
            if let Some(state) = current.get(&file.path)
                && entry_matches_target(workspace, &file.path, file, state)
            {
                continue;
            }
            #[cfg(test)]
            restore_write_record(&file.path);
            if file.kind == EntryKind::Directory {
                dirty_directories.insert(workspace.join(&file.path));
            }
            if let Some(directory) = write_snapshot_file_deferred(vault, workspace, file)? {
                dirty_directories.insert(directory);
            }
            restored.push(file.path.clone());
        }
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
    let references: Vec<&SnapshotFile> = files.iter().collect();
    apply_final_directory_modes(workspace, &references, relaxed)?;
    Ok((restored, removed))
}

fn removal_plan(
    current: &[ScannedEntry],
    snapshot_kinds: &HashMap<PathBuf, EntryKind>,
    filter: &PathFilter,
    exact: bool,
    snapshot_has_git: bool,
) -> HashSet<PathBuf> {
    let mut plan = HashSet::new();
    for entry in current {
        let path = entry.relative_path().to_path_buf();
        match snapshot_kinds.get(&path) {
            Some(kind) if *kind == entry.kind() => {}
            Some(kind) if *kind == EntryKind::Directory => {
                plan.insert(path);
            }
            Some(_) => {
                plan.insert(path.clone());
                if entry.kind() == EntryKind::Directory {
                    for other in current {
                        let other_path = other.relative_path();
                        if other_path != path && other_path.starts_with(&path) {
                            plan.insert(other_path.to_path_buf());
                        }
                    }
                }
            }
            None => {
                if filter.matches(&path) && should_remove_extra(&path, exact, snapshot_has_git) {
                    plan.insert(path);
                }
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
                vault.verify_object(ObjectKind::Blob, entry.id())?;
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

fn current_entries_map(entries: &[ScannedEntry]) -> Result<HashMap<PathBuf, CurrentEntry>> {
    let mut files = HashMap::new();
    for entry in entries {
        let id = match entry.kind() {
            EntryKind::File | EntryKind::ExecutableFile => {
                hash_file_nofollow(entry.absolute_path())?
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
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::checkpoint::checkpoint;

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
