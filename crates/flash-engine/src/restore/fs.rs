use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
#[cfg(all(test, target_os = "linux"))]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{Error, Result};
use crate::platform;
use crate::types::ObjectId;
#[cfg(not(unix))]
use crate::vault::fs::write_atomic_path;
use crate::vault::{EntryKind, ObjectKind, Vault};

use super::SnapshotFile;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[cfg(all(test, target_os = "linux"))]
static RESTORE_FILE_SYNCS: AtomicUsize = AtomicUsize::new(0);
#[cfg(all(test, target_os = "linux"))]
static RESTORE_BATCH_SYNCS: AtomicUsize = AtomicUsize::new(0);

#[cfg(all(test, target_os = "linux"))]
pub(super) fn reset_restore_sync_counts() {
    RESTORE_FILE_SYNCS.store(0, Ordering::Relaxed);
    RESTORE_BATCH_SYNCS.store(0, Ordering::Relaxed);
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn restore_sync_counts() -> (usize, usize) {
    (
        RESTORE_FILE_SYNCS.load(Ordering::Relaxed),
        RESTORE_BATCH_SYNCS.load(Ordering::Relaxed),
    )
}

pub(super) fn prepare_new_target(target: &Path) -> Result<PathBuf> {
    if target.as_os_str().is_empty() {
        return Err(Error::InvalidTarget {
            path: target.to_path_buf(),
            reason: "target path is empty",
        });
    }
    let absolute = lexical_absolute(target)?;
    let mut current = PathBuf::new();
    let mut missing = false;
    for component in absolute.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                // macOS exposes /var and /tmp as top-level symlinks. Allow a
                // symlink directly under the filesystem root, but reject any
                // deeper symlink in the target path.
                let root_level = current
                    .parent()
                    .is_some_and(|parent| parent.parent().is_none());
                if !root_level {
                    return Err(Error::InvalidTarget {
                        path: target.to_path_buf(),
                        reason: "target path contains a symlink",
                    });
                }
            }
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(_) => {
                return Err(Error::InvalidTarget {
                    path: target.to_path_buf(),
                    reason: "target path contains a non-directory",
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing = true;
                break;
            }
            Err(error) => return Err(io_error("stat", &current, error)),
        }
    }
    if missing {
        fs::create_dir_all(&absolute).map_err(|error| io_error("create", target, error))?;
        let metadata =
            fs::symlink_metadata(&absolute).map_err(|error| io_error("stat", target, error))?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(Error::InvalidTarget {
                path: target.to_path_buf(),
                reason: "target path is not a real directory",
            });
        }
        return Ok(absolute);
    }

    let metadata =
        fs::symlink_metadata(&absolute).map_err(|error| io_error("stat", target, error))?;
    if metadata.file_type().is_symlink() {
        return Err(Error::InvalidTarget {
            path: target.to_path_buf(),
            reason: "target path is a symlink",
        });
    }
    if !metadata.is_dir() {
        return Err(Error::InvalidTarget {
            path: target.to_path_buf(),
            reason: "target is not a directory",
        });
    }
    // The target path has been validated as a real directory; a temporary file
    // left by a killed restore at its root must not make a retry fail.
    remove_stale_restore_temps(&absolute, &[]);
    let mut entries = fs::read_dir(&absolute).map_err(|error| io_error("read", target, error))?;
    if entries.next().is_some() {
        return Err(Error::TargetNotEmpty {
            path: target.to_path_buf(),
        });
    }
    Ok(absolute)
}

fn lexical_absolute(target: &Path) -> Result<PathBuf> {
    let joined = if target.is_absolute() {
        target.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| io_error("read current directory", target, error))?
            .join(target)
    };
    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(name) => out.push(name),
        }
    }
    Ok(out)
}

#[cfg(not(unix))]
pub(super) fn write_snapshot_file(vault: &Vault, root: &Path, file: &SnapshotFile) -> Result<()> {
    match write_snapshot_file_deferred(vault, root, file)? {
        Some(directory) => platform::sync_dir(&directory)
            .map_err(|error| io_error("sync directory", &directory, error)),
        None => Ok(()),
    }
}

/// Write one entry without syncing its parent directory. The caller must sync
/// every returned directory before reporting the batch successful.
#[cfg(not(unix))]
pub(super) fn write_snapshot_file_deferred(
    vault: &Vault,
    root: &Path,
    file: &SnapshotFile,
) -> Result<Option<PathBuf>> {
    match file.kind {
        EntryKind::Directory => {
            create_directory(root, &file.path)?;
            Ok(None)
        }
        EntryKind::File | EntryKind::ExecutableFile => write_file_streaming(vault, root, file),
        EntryKind::Symlink => {
            let bytes = vault.read_object(ObjectKind::Blob, file.id)?;
            let link_target = path_from_bytes(&bytes)?;
            write_symlink_atomic(root, &file.path, &link_target)
        }
    }
}

/// Remove temporary files left behind by an interrupted restore. A restore
/// creates `.flash-restore-<pid>-<nanos>-<sequence>` next to each file it
/// writes; a process killed before the rename leaves one there. Only names in
/// that exact numeric shape are removed, only in directories the snapshot
/// writes into, and never a path the snapshot itself contains.
#[cfg(unix)]
const RESTORE_BATCH_FILES: usize = 64;
#[cfg(target_os = "linux")]
const RESTORE_SYNC_BATCH_MIN: usize = 64;

/// Stage restored files and sync them in batches instead of syncing every file
/// before its rename. On Linux a batch of at least 64 files uses one `syncfs`
/// per filesystem instead of one fsync per file; smaller batches and macOS
/// keep per-file syncing. Renames happen only after the batch is durable.
#[cfg(unix)]
pub(super) struct RestoreBatch {
    root: PathBuf,
    root_fd: rustix::fd::OwnedFd,
    pending: Vec<PendingWrite>,
}

#[cfg(unix)]
struct PendingWrite {
    parent_fd: rustix::fd::OwnedFd,
    parent_path: PathBuf,
    temp_name: OsString,
    target_name: OsString,
    temp_file: Option<fs::File>,
}

#[cfg(unix)]
impl RestoreBatch {
    pub(super) fn new(root: &Path) -> Result<Self> {
        Ok(Self {
            root: root.to_path_buf(),
            root_fd: open_root(root)?,
            pending: Vec::new(),
        })
    }

    pub(super) fn write_snapshot_file(
        &mut self,
        vault: &Vault,
        file: &SnapshotFile,
    ) -> Result<Option<PathBuf>> {
        let result = (|| -> Result<Option<PathBuf>> {
            let directory = match file.kind {
                EntryKind::Directory => {
                    create_directory(&self.root, &file.path)?;
                    return Ok(None);
                }
                EntryKind::File | EntryKind::ExecutableFile => self.stage_file(vault, file)?,
                EntryKind::Symlink => {
                    let bytes = vault.read_object(ObjectKind::Blob, file.id)?;
                    let link_target = path_from_bytes(&bytes)?;
                    self.stage_symlink(&file.path, &link_target)?
                }
            };
            if self.pending.len() >= RESTORE_BATCH_FILES {
                self.flush()?;
            }
            Ok(Some(directory))
        })();
        if result.is_err() {
            // Earlier files in this batch were already staged; keep the
            // documented partial-restore behaviour by committing them before
            // returning the failure. The caller still gets the original error.
            let _ = self.flush();
        }
        result
    }

    pub(super) fn finish(mut self) -> Result<()> {
        self.flush()
    }

    fn stage_file(&mut self, vault: &Vault, file: &SnapshotFile) -> Result<PathBuf> {
        let _perf_fn = crate::perf::span("restore.stage_file");
        use rustix::fs::{AtFlags, Mode, OFlags, fchmod, openat, unlinkat};

        let (parent, name) = split_parent(&file.path)?;
        let parent_fd = open_subdir(&self.root_fd, &parent, true)?;
        let temp_name = next_temp_name();
        let temp_fd = openat(
            &parent_fd,
            &temp_name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )
        .map_err(|error| {
            io_error(
                "create temporary file",
                &self.root.join(&file.path),
                error.into(),
            )
        })?;
        let mut temp_file = fs::File::from(temp_fd);
        let object_path = vault.object_path(ObjectKind::Blob, file.id);
        let result = (|| -> Result<()> {
            let mut source = fs::File::open(&object_path)
                .map_err(|error| io_error("open", &object_path, error))?;
            let mut hasher = blake3::Hasher::new();
            let mut buffer = [0u8; 64 * 1024];
            loop {
                let read = source
                    .read(&mut buffer)
                    .map_err(|error| io_error("read", &object_path, error))?;
                if read == 0 {
                    break;
                }
                hasher.update(&buffer[..read]);
                temp_file
                    .write_all(&buffer[..read])
                    .map_err(|error| io_error("write", &self.root.join(&file.path), error))?;
            }
            let actual = ObjectId::from_bytes(*hasher.finalize().as_bytes());
            if actual != file.id {
                return Err(Error::CorruptObject {
                    path: object_path,
                    expected: file.id,
                    actual,
                });
            }
            fchmod(
                &temp_file,
                mode_from_u32(file.mode, &self.root.join(&file.path))?,
            )
            .map_err(|error| {
                io_error(
                    "set permissions on",
                    &self.root.join(&file.path),
                    error.into(),
                )
            })?;
            Ok(())
        })();
        if let Err(error) = result {
            let _ = unlinkat(&parent_fd, &temp_name, AtFlags::empty());
            return Err(error);
        }
        let parent_path = if parent.as_os_str().is_empty() {
            self.root.clone()
        } else {
            self.root.join(&parent)
        };
        self.pending.push(PendingWrite {
            parent_fd,
            parent_path: parent_path.clone(),
            temp_name,
            target_name: name,
            temp_file: Some(temp_file),
        });
        Ok(parent_path)
    }

    fn stage_symlink(&mut self, relative: &Path, link_target: &Path) -> Result<PathBuf> {
        use rustix::fs::symlinkat;

        let (parent, name) = split_parent(relative)?;
        let parent_fd = open_subdir(&self.root_fd, &parent, true)?;
        let temp_name = next_temp_name();
        let target_path = self.root.join(relative);
        symlinkat(link_target, &parent_fd, &temp_name)
            .map_err(|error| io_error("create symlink", &target_path, error.into()))?;
        let parent_path = if parent.as_os_str().is_empty() {
            self.root.clone()
        } else {
            self.root.join(&parent)
        };
        self.pending.push(PendingWrite {
            parent_fd,
            parent_path: parent_path.clone(),
            temp_name,
            target_name: name,
            temp_file: None,
        });
        Ok(parent_path)
    }

    fn flush(&mut self) -> Result<()> {
        let _perf_fn = crate::perf::span("restore.flush");
        use rustix::fs::{AtFlags, renameat, unlinkat};

        if self.pending.is_empty() {
            return Ok(());
        }
        let mut pending = std::mem::take(&mut self.pending);
        if let Err(error) = sync_pending(&mut pending, &self.root) {
            cleanup_pending(&pending);
            return Err(error);
        }
        for index in 0..pending.len() {
            let item = &mut pending[index];
            if let Err(error) = renameat(
                &item.parent_fd,
                &item.temp_name,
                &item.parent_fd,
                &item.target_name,
            ) {
                let target = item.parent_path.join(&item.target_name);
                let _ = unlinkat(&item.parent_fd, &item.temp_name, AtFlags::empty());
                for rest in &pending[index + 1..] {
                    let _ = unlinkat(&rest.parent_fd, &rest.temp_name, AtFlags::empty());
                }
                return Err(io_error("rename", &target, error.into()));
            }
            item.temp_file = None;
        }
        Ok(())
    }
}

#[cfg(unix)]
impl Drop for RestoreBatch {
    fn drop(&mut self) {
        cleanup_pending(&self.pending);
    }
}

#[cfg(unix)]
fn cleanup_pending(pending: &[PendingWrite]) {
    use rustix::fs::{AtFlags, unlinkat};

    for item in pending {
        let _ = unlinkat(&item.parent_fd, &item.temp_name, AtFlags::empty());
    }
}

#[cfg(unix)]
fn sync_pending(pending: &mut [PendingWrite], root: &Path) -> Result<()> {
    let _perf_fn = crate::perf::span("restore.sync");
    #[cfg(target_os = "linux")]
    if pending.len() >= RESTORE_SYNC_BATCH_MIN {
        let mut synced_devices = Vec::new();
        for item in pending.iter() {
            let stat = rustix::fs::fstat(&item.parent_fd)
                .map_err(|error| io_error("stat", &item.parent_path, error.into()))?;
            if synced_devices.contains(&stat.st_dev) {
                continue;
            }
            #[cfg(test)]
            RESTORE_BATCH_SYNCS.fetch_add(1, Ordering::Relaxed);
            rustix::fs::syncfs(&item.parent_fd)
                .map_err(|error| io_error("sync", root, error.into()))?;
            synced_devices.push(stat.st_dev);
        }
        return Ok(());
    }
    let _ = root;
    for item in pending.iter_mut() {
        if let Some(file) = &item.temp_file {
            #[cfg(all(test, target_os = "linux"))]
            RESTORE_FILE_SYNCS.fetch_add(1, Ordering::Relaxed);
            platform::sync_file(file).map_err(|error| {
                io_error("sync", &item.parent_path.join(&item.target_name), error)
            })?;
        }
        item.temp_file = None;
    }
    Ok(())
}

pub(super) fn remove_stale_restore_temps(root: &Path, files: &[SnapshotFile]) {
    let mut directories = BTreeSet::new();
    directories.insert(PathBuf::new());
    for file in files {
        if let Some(parent) = file.path.parent() {
            directories.insert(parent.to_path_buf());
        }
    }
    let snapshot_paths: HashSet<&Path> = files.iter().map(|file| file.path.as_path()).collect();
    for relative in directories {
        let directory = if relative.as_os_str().is_empty() {
            root.to_path_buf()
        } else {
            root.join(&relative)
        };
        let Ok(metadata) = fs::symlink_metadata(&directory) else {
            continue;
        };
        if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if !is_restore_temp_name(&name) {
                continue;
            }
            let relative_path = if relative.as_os_str().is_empty() {
                PathBuf::from(&name)
            } else {
                relative.join(&name)
            };
            if snapshot_paths.contains(relative_path.as_path()) {
                continue;
            }
            let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if metadata.file_type().is_file() || metadata.file_type().is_symlink() {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

fn is_restore_temp_name(name: &OsStr) -> bool {
    let Some(text) = name.to_str() else {
        return false;
    };
    let Some(rest) = text.strip_prefix(".flash-restore-") else {
        return false;
    };
    let mut parts = rest.split('-');
    let (Some(pid), Some(nanos), Some(sequence), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    [pid, nanos, sequence]
        .into_iter()
        .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
}

pub(super) fn apply_directory_modes(root: &Path, entries: &[&SnapshotFile]) -> Result<()> {
    let mut directories: Vec<&SnapshotFile> = entries
        .iter()
        .copied()
        .filter(|entry| entry.kind == EntryKind::Directory)
        .collect();
    directories.sort_by_cached_key(|entry| Reverse(entry.path.components().count()));
    for directory in directories {
        set_mode(root, &directory.path, directory.mode)?;
    }
    Ok(())
}

pub(super) fn apply_final_directory_modes(
    root: &Path,
    entries: &[&SnapshotFile],
    relaxed: &mut RelaxedModes,
) -> Result<()> {
    let snapshot_kinds: HashMap<PathBuf, EntryKind> = entries
        .iter()
        .map(|entry| (entry.path.clone(), entry.kind))
        .collect();
    let mut targets: HashMap<PathBuf, u32> = HashMap::new();
    for (path, mode) in &relaxed.original_modes {
        match snapshot_kinds.get(path) {
            Some(kind) if *kind != EntryKind::Directory => continue,
            _ => {
                targets.insert(path.clone(), *mode);
            }
        }
    }
    for entry in entries {
        if entry.kind == EntryKind::Directory {
            targets.insert(entry.path.clone(), entry.mode);
        }
    }
    let mut ordered: Vec<(PathBuf, u32)> = targets.into_iter().collect();
    ordered.sort_by_cached_key(|(path, _)| Reverse(path.components().count()));
    for (relative, mode) in ordered {
        if !relative.as_os_str().is_empty() && !snapshot_kinds.contains_key(&relative) {
            let path = root.join(&relative);
            match fs::symlink_metadata(&path) {
                Ok(metadata)
                    if metadata.file_type().is_dir() && !metadata.file_type().is_symlink() => {}
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(io_error("stat", &path, error)),
            }
        }
        match set_mode(root, &relative, mode) {
            Ok(()) => {}
            Err(Error::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound
                    && !relative.as_os_str().is_empty() => {}
            Err(error) => return Err(error),
        }
    }
    relaxed.disarm();
    Ok(())
}

pub(super) fn remove_workspace_entry(root: &Path, relative: &Path, is_dir: bool) -> Result<()> {
    #[cfg(unix)]
    {
        use rustix::fs::{AtFlags, unlinkat};

        let root_fd = open_root(root)?;
        let (parent, name) = split_parent(relative)?;
        let parent_fd = match open_subdir(&root_fd, &parent, false) {
            Ok(fd) => fd,
            Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        let flags = if is_dir {
            AtFlags::REMOVEDIR
        } else {
            AtFlags::empty()
        };
        match unlinkat(&parent_fd, &name, flags) {
            Ok(()) => Ok(()),
            Err(error) if error == rustix::io::Errno::NOENT => Ok(()),
            Err(error) => Err(io_error("remove", &root.join(relative), error.into())),
        }
    }
    #[cfg(not(unix))]
    {
        let path = root.join(relative);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                fs::remove_dir(&path).map_err(|error| io_error("remove", &path, error))
            }
            Ok(_) => fs::remove_file(&path).map_err(|error| io_error("remove", &path, error)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_error("stat", &path, error)),
        }
    }
}

pub(super) fn should_remove_extra(path: &Path, exact: bool, snapshot_has_git: bool) -> bool {
    if is_git_objects(path) {
        return false;
    }
    if is_git_path(path) {
        if !snapshot_has_git {
            return false;
        }
        return exact || is_documented_git_metadata(path);
    }
    exact
}

fn is_git_path(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(Component::Normal(name)) if name == std::ffi::OsStr::new(".git")
    )
}

fn is_git_objects(path: &Path) -> bool {
    let mut components = path.components();
    matches!(components.next(), Some(Component::Normal(name)) if name == std::ffi::OsStr::new(".git"))
        && matches!(components.next(), Some(Component::Normal(name)) if name == std::ffi::OsStr::new("objects"))
}

fn is_documented_git_metadata(path: &Path) -> bool {
    let mut components = path.components();
    let Some(Component::Normal(first)) = components.next() else {
        return false;
    };
    if first != std::ffi::OsStr::new(".git") {
        return false;
    }
    let Some(Component::Normal(second)) = components.next() else {
        return false;
    };
    matches!(
        second.to_str(),
        Some(
            "HEAD"
                | "ORIG_HEAD"
                | "FETCH_HEAD"
                | "MERGE_HEAD"
                | "CHERRY_PICK_HEAD"
                | "REVERT_HEAD"
                | "packed-refs"
                | "index"
                | "refs"
        )
    )
}

pub(super) struct RelaxedModes {
    root: PathBuf,
    pub(super) original_modes: HashMap<PathBuf, u32>,
    restored: bool,
}

impl RelaxedModes {
    pub(super) fn restore_all(&mut self) {
        for (relative, mode) in &self.original_modes {
            let _ = set_mode(&self.root, relative, *mode);
        }
        self.restored = true;
    }

    pub(super) fn disarm(&mut self) {
        self.restored = true;
    }
}

impl Drop for RelaxedModes {
    fn drop(&mut self) {
        if !self.restored {
            self.restore_all();
        }
    }
}

pub(super) fn relax_unreadable_directories(root: &Path) -> Result<RelaxedModes> {
    let mut original_modes = HashMap::new();
    #[cfg(unix)]
    relax_walk(root, Path::new(""), &mut original_modes)?;
    #[cfg(not(unix))]
    let _ = root;
    Ok(RelaxedModes {
        root: root.to_path_buf(),
        original_modes,
        restored: false,
    })
}

#[cfg(unix)]
fn relax_walk(root: &Path, relative: &Path, modes: &mut HashMap<PathBuf, u32>) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let path = if relative.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(relative)
    };
    let metadata = fs::symlink_metadata(&path).map_err(|error| io_error("stat", &path, error))?;
    if metadata.file_type().is_symlink() {
        if relative.as_os_str().is_empty() {
            return Err(Error::InvalidWorkspace {
                path,
                reason: "workspace root is a symlink",
            });
        }
        return Ok(());
    }
    if !metadata.file_type().is_dir() {
        return Ok(());
    }
    let mode = metadata.permissions().mode() & 0o7777;
    if mode & 0o700 != 0o700 {
        set_mode(root, relative, mode | 0o700)?;
        modes.insert(relative.to_path_buf(), mode);
    }
    let entries = fs::read_dir(&path).map_err(|error| io_error("read directory", &path, error))?;
    for entry in entries {
        let entry = entry.map_err(|error| io_error("read directory entry", &path, error))?;
        let name = entry.file_name();
        let child_relative = relative.join(&name);
        let child_metadata = fs::symlink_metadata(path.join(&name))
            .map_err(|error| io_error("stat", &path.join(&name), error))?;
        if child_metadata.file_type().is_dir() && !child_metadata.file_type().is_symlink() {
            relax_walk(root, &child_relative, modes)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn split_parent(relative: &Path) -> Result<(PathBuf, OsString)> {
    let name = relative
        .file_name()
        .ok_or_else(|| Error::InvalidWorkspace {
            path: relative.to_path_buf(),
            reason: "path has no file name",
        })?
        .to_os_string();
    let parent = relative.parent().unwrap_or(Path::new("")).to_path_buf();
    Ok((parent, name))
}

#[cfg(unix)]
fn open_root(root: &Path) -> Result<rustix::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags, open};

    open(
        root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|error| io_error("open", root, error.into()))
}

#[cfg(unix)]
fn open_subdir(
    root_fd: &rustix::fd::OwnedFd,
    relative: &Path,
    create: bool,
) -> Result<rustix::fd::OwnedFd> {
    use rustix::fs::{Mode, OFlags, mkdirat, openat};

    let mut current = root_fd
        .try_clone()
        .map_err(|error| io_error("clone directory handle", Path::new("."), error))?;
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(Error::InvalidWorkspace {
                path: relative.to_path_buf(),
                reason: "parent path contains a non-normal component",
            });
        };
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        match openat(&current, name, flags, Mode::empty()) {
            Ok(fd) => current = fd,
            Err(error) if error == rustix::io::Errno::NOENT && create => {
                match mkdirat(&current, name, Mode::from_raw_mode(0o700)) {
                    Ok(()) => {}
                    Err(error) if error == rustix::io::Errno::EXIST => {}
                    Err(error) => {
                        return Err(io_error("create", relative, error.into()));
                    }
                }
                current = openat(&current, name, flags, Mode::empty()).map_err(|error| {
                    if error == rustix::io::Errno::LOOP {
                        Error::InvalidWorkspace {
                            path: relative.to_path_buf(),
                            reason: "refusing to follow a symlink",
                        }
                    } else {
                        io_error("open", relative, error.into())
                    }
                })?;
            }
            Err(error) if error == rustix::io::Errno::LOOP => {
                return Err(Error::InvalidWorkspace {
                    path: relative.to_path_buf(),
                    reason: "refusing to follow a symlink",
                });
            }
            Err(error) => return Err(io_error("open", relative, error.into())),
        }
    }
    Ok(current)
}

#[cfg(unix)]
fn next_temp_name() -> OsString {
    let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    OsString::from(format!(
        ".flash-restore-{}-{nanos}-{sequence}",
        std::process::id()
    ))
}

#[cfg(unix)]
fn create_directory(root: &Path, relative: &Path) -> Result<()> {
    use rustix::fs::{Mode, OFlags, mkdirat, openat};

    let root_fd = open_root(root)?;
    let (parent, name) = split_parent(relative)?;
    let parent_fd = open_subdir(&root_fd, &parent, true)?;
    match mkdirat(&parent_fd, &name, Mode::from_raw_mode(0o700)) {
        Ok(()) => Ok(()),
        Err(error) if error == rustix::io::Errno::EXIST => {
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            match openat(&parent_fd, &name, flags, Mode::empty()) {
                Ok(_) => Ok(()),
                Err(error) if error == rustix::io::Errno::LOOP => Err(Error::InvalidWorkspace {
                    path: relative.to_path_buf(),
                    reason: "refusing to replace a symlink with a directory",
                }),
                Err(error) if error == rustix::io::Errno::NOTDIR => Err(Error::InvalidWorkspace {
                    path: relative.to_path_buf(),
                    reason: "a file is in the way of a directory",
                }),
                Err(error) => Err(io_error("open", relative, error.into())),
            }
        }
        Err(error) if error == rustix::io::Errno::NOTDIR || error == rustix::io::Errno::LOOP => {
            Err(Error::InvalidWorkspace {
                path: relative.to_path_buf(),
                reason: "a file is in the way of a directory",
            })
        }
        Err(error) => Err(io_error("create", relative, error.into())),
    }
}

#[cfg(not(unix))]
fn create_directory(root: &Path, relative: &Path) -> Result<()> {
    let target = root.join(relative);
    match fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(Error::InvalidWorkspace {
            path: relative.to_path_buf(),
            reason: "refusing to replace a symlink with a directory",
        }),
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(Error::InvalidWorkspace {
            path: relative.to_path_buf(),
            reason: "a file is in the way of a directory",
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(&target).map_err(|error| io_error("create", &target, error))
        }
        Err(error) => Err(io_error("stat", &target, error)),
    }
}

#[cfg(not(unix))]
fn write_file_streaming(vault: &Vault, root: &Path, file: &SnapshotFile) -> Result<()> {
    let target = root.join(&file.path);
    if let Some(parent) = file.path.parent() {
        fs::create_dir_all(root.join(parent))
            .map_err(|error| io_error("create", &target, error))?;
    }
    let bytes = vault.read_object(ObjectKind::Blob, file.id)?;
    write_atomic_path(&target, &bytes)?;
    set_mode(root, &file.path, file.mode)
}

#[cfg(not(unix))]
fn write_symlink_atomic(root: &Path, relative: &Path, _link_target: &Path) -> Result<()> {
    Err(Error::InvalidTarget {
        path: root.join(relative),
        reason: "symlink restore is not supported on this platform",
    })
}

#[cfg(unix)]
fn checked_mode(mode: u32, path: &Path) -> Result<u16> {
    u16::try_from(mode).map_err(|_| Error::InvalidWorkspace {
        path: path.to_path_buf(),
        reason: "permission mode is out of range",
    })
}

#[cfg(target_os = "macos")]
fn mode_from_u32(mode: u32, path: &Path) -> Result<rustix::fs::Mode> {
    Ok(rustix::fs::Mode::from_raw_mode(checked_mode(mode, path)?))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn mode_from_u32(mode: u32, path: &Path) -> Result<rustix::fs::Mode> {
    Ok(rustix::fs::Mode::from_raw_mode(u32::from(checked_mode(
        mode, path,
    )?)))
}

#[cfg(unix)]
fn set_mode(root: &Path, relative: &Path, mode: u32) -> Result<()> {
    use rustix::fs::{AtFlags, CWD, FileType, Mode, OFlags, chmodat, fchmod, open, openat, statat};

    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    if relative.as_os_str().is_empty() {
        match open(root, flags, Mode::empty()) {
            Ok(fd) => {
                return fchmod(&fd, mode_from_u32(mode, root)?)
                    .map_err(|error| io_error("set permissions on", root, error.into()));
            }
            Err(error) if error == rustix::io::Errno::ACCESS => {
                let metadata =
                    fs::symlink_metadata(root).map_err(|error| io_error("stat", root, error))?;
                if metadata.file_type().is_symlink() {
                    return Err(Error::InvalidWorkspace {
                        path: root.to_path_buf(),
                        reason: "refusing to change permissions through a symlink",
                    });
                }
                return chmodat(CWD, root, mode_from_u32(mode, root)?, AtFlags::empty())
                    .map_err(|error| io_error("set permissions on", root, error.into()));
            }
            Err(error) => {
                return Err(io_error("open", root, error.into()));
            }
        }
    }
    let root_fd = open_root(root)?;
    let (parent, name) = split_parent(relative)?;
    let parent_fd = open_subdir(&root_fd, &parent, false)?;
    let target = root.join(relative);
    match openat(&parent_fd, &name, flags, Mode::empty()) {
        Ok(fd) => fchmod(&fd, mode_from_u32(mode, &target)?)
            .map_err(|error| io_error("set permissions on", &target, error.into())),
        Err(error) if error == rustix::io::Errno::ACCESS => {
            let stat = statat(&parent_fd, &name, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|error| io_error("stat", &target, error.into()))?;
            if FileType::from_raw_mode(stat.st_mode).is_symlink() {
                return Err(Error::InvalidWorkspace {
                    path: target,
                    reason: "refusing to change permissions through a symlink",
                });
            }
            chmodat(
                &parent_fd,
                &name,
                mode_from_u32(mode, &target)?,
                AtFlags::empty(),
            )
            .map_err(|error| io_error("set permissions on", &target, error.into()))
        }
        Err(error) => Err(io_error("open", &target, error.into())),
    }
}

#[cfg(not(unix))]
fn set_mode(_root: &Path, _relative: &Path, _mode: u32) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
pub(super) fn name_to_path(name: &[u8]) -> Result<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    Ok(PathBuf::from(OsString::from_vec(name.to_vec())))
}

#[cfg(not(unix))]
pub(super) fn name_to_path(name: &[u8]) -> Result<PathBuf> {
    String::from_utf8(name.to_vec())
        .map(PathBuf::from)
        .map_err(|_| Error::InvalidWorkspace {
            path: PathBuf::from("."),
            reason: "tree name is not valid UTF-8",
        })
}

#[cfg(unix)]
pub(super) fn path_to_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;

    path.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
pub(super) fn path_to_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().as_bytes().to_vec()
}

#[cfg(unix)]
pub(super) fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    Ok(PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

#[cfg(not(unix))]
pub(super) fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    String::from_utf8(bytes.to_vec())
        .map(PathBuf::from)
        .map_err(|_| Error::InvalidWorkspace {
            path: PathBuf::from("."),
            reason: "symlink target is not valid UTF-8",
        })
}

pub(super) fn io_error(action: &'static str, path: &Path, source: std::io::Error) -> Error {
    Error::Io {
        action,
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(all(test, unix))]
mod root_tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::remove_workspace_entry;

    #[test]
    fn remove_workspace_entry_refuses_a_symlinked_workspace_root() {
        let temp = tempfile::tempdir().expect("temp dir");
        let real_root = temp.path().join("real-workspace");
        fs::create_dir_all(&real_root).expect("create real workspace");
        fs::write(real_root.join("keep.txt"), b"must survive").expect("write target");
        let linked_root = temp.path().join("workspace-link");
        symlink(&real_root, &linked_root).expect("create workspace symlink");

        let result = remove_workspace_entry(&linked_root, std::path::Path::new("keep.txt"), false);

        assert!(result.is_err(), "symlinked workspace root must be rejected");
        assert_eq!(
            fs::read(real_root.join("keep.txt")).expect("read target after rejection"),
            b"must survive"
        );
    }
}
