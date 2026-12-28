use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

#[cfg(test)]
use std::cell::RefCell;

use crate::error::{Error, Result};
use crate::progress;
use crate::vault::EntryKind;
use crate::vault::cache::{FileFingerprint, now_ms};
use crate::workspace::order::path_order;
use crate::workspace::tracked::{TrackedIndex, TrackedList};

/// Policy for walking a workspace.
#[derive(Debug, Clone, Default)]
pub struct ScanPolicy {
    /// Directory names skipped during the walk.
    pub skip_directories: Vec<OsString>,
    /// Inside a skipped directory only these files are kept.
    pub tracked_files: TrackedList,
    /// Skip Git lock files under `.git`.
    pub skip_git_locks: bool,
    /// Skip regular files larger than this many bytes.
    pub max_file_bytes: Option<u64>,
}

impl ScanPolicy {
    /// Whether a file at this workspace-relative path may be left out because
    /// of a skipped folder above it.
    pub(crate) fn may_omit(&self, relative: &Path) -> bool {
        relative.parent().is_some_and(|folders| {
            folders.components().any(|part| {
                matches!(part, Component::Normal(name)
                    if self.skip_directories.iter().any(|skip| skip == name))
            })
        })
    }

    /// Policy for a Guard checkpoint: include ignored folders and `.git`, skip locks.
    pub fn checkpoint() -> Self {
        Self {
            skip_directories: Vec::new(),
            tracked_files: TrackedList::default(),
            skip_git_locks: true,
            max_file_bytes: None,
        }
    }
}

/// One scanned workspace entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedEntry {
    relative_path: PathBuf,
    absolute_path: PathBuf,
    kind: EntryKind,
    mode: u32,
    fingerprint: FileFingerprint,
    /// The filesystem the entry is on.
    device: u64,
    symlink_target: Option<PathBuf>,
}

impl ScannedEntry {
    pub(crate) fn device(&self) -> u64 {
        self.device
    }

    /// Path relative to the workspace root.
    pub fn relative_path(&self) -> &Path {
        &self.relative_path
    }

    /// Absolute or root-joined path.
    pub fn absolute_path(&self) -> &Path {
        &self.absolute_path
    }

    /// Kind used when writing a tree entry.
    pub fn kind(&self) -> EntryKind {
        self.kind
    }

    /// Unix permission mode captured from the workspace.
    pub fn mode(&self) -> u32 {
        self.mode
    }

    /// Identity used by the workspace consistency check.
    pub(crate) fn fingerprint(&self) -> FileFingerprint {
        self.fingerprint
    }

    /// Symlink target captured during the scan, if this entry is a symlink.
    pub fn symlink_target(&self) -> Option<&Path> {
        self.symlink_target.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn new_for_test(
        relative_path: PathBuf,
        absolute_path: PathBuf,
        kind: EntryKind,
        mode: u32,
        fingerprint: FileFingerprint,
        symlink_target: Option<PathBuf>,
    ) -> Self {
        Self {
            relative_path,
            absolute_path,
            kind,
            mode,
            fingerprint,
            device: 0,
            symlink_target,
        }
    }
}

/// Scan result including regular files and supported special files left out by policy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub entries: Vec<ScannedEntry>,
    /// Regular files skipped for size, plus tolerated FIFOs and sockets.
    pub skipped_files: Vec<PathBuf>,
}

/// Walk a workspace without following symlinks.
pub fn scan_workspace(root: &Path, policy: &ScanPolicy) -> Result<Vec<ScannedEntry>> {
    Ok(scan_workspace_report(root, policy)?.entries)
}

/// Walk a workspace and report files skipped by size or special-file policy.
pub fn scan_workspace_report(root: &Path, policy: &ScanPolicy) -> Result<ScanReport> {
    let tracked = policy.tracked_files.index();
    let mut report = ScanReport::default();
    scan_dir(root, Path::new(""), policy, tracked, &mut report, false)?;
    report
        .entries
        .sort_by(|left, right| path_order(&left.relative_path, &right.relative_path));
    report.skipped_files.sort();
    Ok(report)
}

/// Verify a previous scan without listing quiet directories again.
///
/// Every entry from the first scan is stat-ed again. A directory is listed only
/// when its own metadata changed or is inside the racy window, plus the root so
/// top-level additions and removals are always seen. Newly found directories
/// are scanned recursively.
pub(crate) fn scan_workspace_consistency(
    root: &Path,
    before: &ScanReport,
    policy: &ScanPolicy,
) -> Result<ScanReport> {
    let tracked = policy.tracked_files.index();
    let now = now_ms();
    let mut report = ScanReport::default();
    let mut relist = BTreeSet::new();
    let mut added = false;
    let threads = scan_threads();
    let stats = if threads > 1 && before.entries.len() >= PARALLEL_SCAN_MIN {
        parallel_before_stats(&before.entries, now, threads)
    } else {
        before
            .entries
            .iter()
            .map(|entry| stat_before_entry(entry, now))
            .collect()
    };
    for (entry, result) in before.entries.iter().zip(stats) {
        let (current, needs_relist) = result?;
        if needs_relist {
            relist.insert(entry.relative_path().to_path_buf());
        }
        report.entries.push(current);
    }

    for path in &before.skipped_files {
        let absolute = root.join(path);
        let metadata = match fs::symlink_metadata(&absolute) {
            Ok(metadata) => metadata,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return Err(Error::WorkspaceChanged { path: path.clone() });
            }
            Err(error) => return Err(scan_error("stat", &absolute, error)),
        };
        let still_large = metadata.file_type().is_file()
            && policy
                .max_file_bytes
                .is_some_and(|limit| metadata.len() > limit);
        let still_skipped_special =
            is_fifo_or_socket(&metadata) && special_file_may_be_skipped(path, policy);
        if !still_large && !still_skipped_special {
            return Err(Error::WorkspaceChanged { path: path.clone() });
        }
        report.skipped_files.push(path.clone());
    }

    relist.insert(PathBuf::new());
    for directory in relist {
        list_directory_for_consistency(
            root,
            &directory,
            policy,
            tracked,
            before,
            &mut added,
            &mut report,
        )?;
    }

    if added {
        report
            .entries
            .sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
        report
            .entries
            .dedup_by(|left, right| left.relative_path == right.relative_path);
    }
    report.skipped_files.sort();
    report.skipped_files.dedup();
    Ok(report)
}

fn list_directory_for_consistency(
    root: &Path,
    relative: &Path,
    policy: &ScanPolicy,
    tracked: &TrackedIndex,
    before: &ScanReport,
    added: &mut bool,
    report: &mut ScanReport,
) -> Result<()> {
    let dir = root.join(relative);
    if relative.as_os_str().is_empty() {
        let metadata =
            fs::metadata(&dir).map_err(|error| scan_error("stat directory", &dir, error))?;
        if !metadata.is_dir() {
            return Err(Error::WorkspaceChanged { path: dir });
        }
    } else {
        ensure_real_directory(&dir)?;
        #[cfg(test)]
        run_before_read_dir_hook(relative);
        ensure_real_directory(&dir)?;
    }
    let read_dir = fs::read_dir(&dir).map_err(|error| scan_error("read directory", &dir, error))?;
    for entry in read_dir {
        let entry = entry.map_err(|error| scan_error("read directory entry", &dir, error))?;
        let name = entry.file_name();
        let child_relative = relative.join(&name);
        if before
            .entries
            .binary_search_by(|entry| entry.relative_path().cmp(&child_relative))
            .is_ok()
        {
            continue;
        }
        let absolute = root.join(&child_relative);
        let metadata = fs::symlink_metadata(&absolute)
            .map_err(|error| scan_error("stat", &absolute, error))?;
        let inside = inside_skipped_directory(&child_relative, policy);
        if is_fifo_or_socket(&metadata) && special_file_may_be_skipped(&child_relative, policy) {
            report.skipped_files.push(child_relative);
            *added = true;
            continue;
        }
        if metadata.file_type().is_dir() {
            if inside && !tracked.has_under(&child_relative) {
                continue;
            }
            let current = entry_from_metadata_at(absolute, &child_relative, &metadata)?;
            report.entries.push(current);
            *added = true;
            scan_dir(root, &child_relative, policy, tracked, report, inside)?;
            continue;
        }
        if inside && !tracked.contains(&child_relative) {
            continue;
        }
        if metadata.file_type().is_file() {
            if policy.skip_git_locks && is_git_lock(&child_relative) {
                continue;
            }
            if policy
                .max_file_bytes
                .is_some_and(|limit| metadata.len() > limit)
            {
                report.skipped_files.push(child_relative);
                *added = true;
                continue;
            }
        }
        let current = entry_from_metadata_at(absolute, &child_relative, &metadata)?;
        report.entries.push(current);
        *added = true;
    }
    Ok(())
}

fn entry_from_metadata_at(
    absolute: PathBuf,
    relative: &Path,
    metadata: &fs::Metadata,
) -> Result<ScannedEntry> {
    let fingerprint = FileFingerprint::from_metadata(metadata);
    if metadata.file_type().is_dir() {
        return Ok(ScannedEntry {
            relative_path: relative.to_path_buf(),
            absolute_path: absolute,
            kind: EntryKind::Directory,
            mode: metadata_mode(metadata, EntryKind::Directory),
            fingerprint,
            device: device_of(metadata),
            symlink_target: None,
        });
    }
    if metadata.file_type().is_file() {
        let kind = if is_executable(metadata) {
            EntryKind::ExecutableFile
        } else {
            EntryKind::File
        };
        return Ok(ScannedEntry {
            relative_path: relative.to_path_buf(),
            absolute_path: absolute,
            kind,
            mode: metadata_mode(metadata, kind),
            fingerprint,
            device: device_of(metadata),
            symlink_target: None,
        });
    }
    if metadata.file_type().is_symlink() {
        let target = fs::read_link(&absolute)
            .map_err(|error| scan_error("read symlink", &absolute, error))?;
        return Ok(ScannedEntry {
            relative_path: relative.to_path_buf(),
            absolute_path: absolute,
            kind: EntryKind::Symlink,
            mode: metadata_mode(metadata, EntryKind::Symlink),
            fingerprint,
            device: device_of(metadata),
            symlink_target: Some(target),
        });
    }
    Err(Error::UnsupportedFileType {
        path: absolute,
        kind: file_type_name(metadata),
    })
}

/// Scan only the requested root-relative paths and their descendants.
///
/// This is used by the watcher to reconcile event paths. It intentionally does
/// not attempt to detect unrelated out-of-band changes; the periodic full scan
/// provides that recovery path.
pub fn scan_paths_report(
    root: &Path,
    paths: &[PathBuf],
    policy: &ScanPolicy,
) -> Result<ScanReport> {
    scan_requested(root, paths, policy, true)
}

/// Stat only the requested root-relative paths, without descending.
///
/// A directory yields just its own entry. The watcher uses this for the parents
/// of event paths, whose entry and mode must stay current while their other
/// children are left alone.
pub fn scan_entries_report(
    root: &Path,
    paths: &[PathBuf],
    policy: &ScanPolicy,
) -> Result<ScanReport> {
    scan_requested(root, paths, policy, false)
}

fn scan_requested(
    root: &Path,
    paths: &[PathBuf],
    policy: &ScanPolicy,
    descend: bool,
) -> Result<ScanReport> {
    let tracked = policy.tracked_files.index();
    let mut report = ScanReport::default();
    for path in paths {
        progress::step();
        if path.as_os_str().is_empty() || !is_relative_normal(path) {
            return Err(Error::InvalidWorkspace {
                path: root.join(path),
                reason: "incremental scan path is not a normal relative path",
            });
        }
        let absolute = root.join(path);
        let metadata = match fs::symlink_metadata(&absolute) {
            Ok(metadata) => metadata,
            // A path below a file that replaced its directory is gone too.
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(error) => return Err(scan_error("stat", &absolute, error)),
        };
        let inside = inside_skipped_directory(path, policy);
        scan_relative_entry(root, path, &metadata, policy, tracked, &mut report, inside)?;
        if descend && metadata.file_type().is_dir() {
            scan_dir(root, path, policy, tracked, &mut report, inside)?;
        }
    }
    report
        .entries
        .sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    report
        .entries
        .dedup_by(|left, right| left.relative_path == right.relative_path);
    report.skipped_files.sort();
    report.skipped_files.dedup();
    Ok(report)
}

fn scan_relative_entry(
    root: &Path,
    relative: &Path,
    metadata: &fs::Metadata,
    policy: &ScanPolicy,
    tracked: &TrackedIndex,
    report: &mut ScanReport,
    inside_skipped: bool,
) -> Result<()> {
    let absolute = root.join(relative);
    let fingerprint = FileFingerprint::from_metadata(metadata);
    if is_fifo_or_socket(metadata) {
        if special_file_may_be_skipped(relative, policy) {
            report.skipped_files.push(relative.to_path_buf());
            return Ok(());
        }
        return Err(Error::UnsupportedFileType {
            path: absolute,
            kind: file_type_name(metadata),
        });
    }
    if metadata.file_type().is_dir() {
        if inside_skipped && !tracked.has_under(relative) {
            return Ok(());
        }
        report.entries.push(ScannedEntry {
            relative_path: relative.to_path_buf(),
            absolute_path: absolute,
            kind: EntryKind::Directory,
            mode: metadata_mode(metadata, EntryKind::Directory),
            fingerprint,
            device: device_of(metadata),
            symlink_target: None,
        });
        return Ok(());
    }
    if inside_skipped && !tracked.contains(relative) {
        return Ok(());
    }
    if metadata.file_type().is_file() {
        if policy.skip_git_locks && is_git_lock(relative) {
            return Ok(());
        }
        if policy
            .max_file_bytes
            .is_some_and(|limit| metadata.len() > limit)
        {
            report.skipped_files.push(relative.to_path_buf());
            return Ok(());
        }
        let kind = if is_executable(metadata) {
            EntryKind::ExecutableFile
        } else {
            EntryKind::File
        };
        report.entries.push(ScannedEntry {
            relative_path: relative.to_path_buf(),
            absolute_path: absolute,
            kind,
            mode: metadata_mode(metadata, kind),
            fingerprint,
            device: device_of(metadata),
            symlink_target: None,
        });
    } else if metadata.file_type().is_symlink() {
        let target = fs::read_link(&absolute)
            .map_err(|error| scan_error("read symlink", &absolute, error))?;
        report.entries.push(ScannedEntry {
            relative_path: relative.to_path_buf(),
            absolute_path: absolute,
            kind: EntryKind::Symlink,
            mode: metadata_mode(metadata, EntryKind::Symlink),
            fingerprint,
            device: device_of(metadata),
            symlink_target: Some(target),
        });
    } else {
        return Err(Error::UnsupportedFileType {
            path: absolute,
            kind: file_type_name(metadata),
        });
    }
    Ok(())
}

fn is_relative_normal(path: &Path) -> bool {
    path.components().all(|component| {
        matches!(
            component,
            std::path::Component::Normal(_) | std::path::Component::CurDir
        )
    })
}

fn inside_skipped_directory(relative: &Path, policy: &ScanPolicy) -> bool {
    let mut prefix = PathBuf::new();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            continue;
        };
        prefix.push(name);
        if is_skip_directory(name, policy) {
            return true;
        }
    }
    false
}

fn scan_dir(
    root: &Path,
    relative: &Path,
    policy: &ScanPolicy,
    tracked: &TrackedIndex,
    report: &mut ScanReport,
    inside_skipped: bool,
) -> Result<()> {
    let dir = root.join(relative);
    if relative.as_os_str().is_empty() {
        let metadata =
            fs::metadata(&dir).map_err(|error| scan_error("stat directory", &dir, error))?;
        if !metadata.is_dir() {
            return Err(Error::InvalidWorkspace {
                path: dir,
                reason: "workspace root is not a directory",
            });
        }
    } else {
        ensure_real_directory(&dir)?;
        #[cfg(test)]
        run_before_read_dir_hook(relative);
        // Recheck immediately before opening the directory so a swap to a symlink
        // between the metadata check and read_dir is rejected.
        ensure_real_directory(&dir)?;
    }
    let read_dir = fs::read_dir(&dir).map_err(|error| scan_error("read directory", &dir, error))?;
    let mut items = Vec::new();
    for entry in read_dir {
        let entry = entry.map_err(|error| scan_error("read directory entry", &dir, error))?;
        let name = entry.file_name();
        let child_relative = relative.join(&name);
        let absolute = root.join(&child_relative);
        items.push((name, child_relative, absolute));
    }

    let threads = scan_threads();
    if threads > 1 && items.len() >= PARALLEL_SCAN_MIN {
        let stats = parallel_metadata(&items, threads);
        for ((name, child_relative, absolute), metadata) in items.into_iter().zip(stats) {
            let metadata = metadata.map_err(|error| scan_error("stat", &absolute, error))?;
            scan_entry(
                root,
                &name,
                &child_relative,
                &absolute,
                &metadata,
                policy,
                tracked,
                report,
                inside_skipped,
            )?;
        }
    } else {
        for (name, child_relative, absolute) in items {
            #[cfg(test)]
            run_before_stat_hook(&child_relative);
            let metadata = fs::symlink_metadata(&absolute)
                .map_err(|error| scan_error("stat", &absolute, error))?;
            scan_entry(
                root,
                &name,
                &child_relative,
                &absolute,
                &metadata,
                policy,
                tracked,
                report,
                inside_skipped,
            )?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn scan_entry(
    root: &Path,
    name: &OsStr,
    child_relative: &Path,
    absolute: &Path,
    metadata: &fs::Metadata,
    policy: &ScanPolicy,
    tracked: &TrackedIndex,
    report: &mut ScanReport,
    inside_skipped: bool,
) -> Result<()> {
    progress::step();
    let fingerprint = FileFingerprint::from_metadata(metadata);
    if metadata.file_type().is_dir() {
        let dir_is_skipped = inside_skipped || is_skip_directory(name, policy);
        if dir_is_skipped && !tracked.has_under(child_relative) {
            return Ok(());
        }
        report.entries.push(ScannedEntry {
            relative_path: child_relative.to_path_buf(),
            absolute_path: absolute.to_path_buf(),
            kind: EntryKind::Directory,
            mode: metadata_mode(metadata, EntryKind::Directory),
            fingerprint,
            device: device_of(metadata),
            symlink_target: None,
        });
        scan_dir(
            root,
            child_relative,
            policy,
            tracked,
            report,
            dir_is_skipped,
        )?;
        return Ok(());
    }
    if is_fifo_or_socket(metadata) {
        if special_file_may_be_skipped(child_relative, policy) {
            report.skipped_files.push(child_relative.to_path_buf());
            return Ok(());
        }
        return Err(Error::UnsupportedFileType {
            path: absolute.to_path_buf(),
            kind: file_type_name(metadata),
        });
    }
    if inside_skipped && !tracked.contains(child_relative) {
        return Ok(());
    }
    if metadata.file_type().is_file() {
        if policy.skip_git_locks && is_git_lock(child_relative) {
            return Ok(());
        }
        if policy
            .max_file_bytes
            .is_some_and(|limit| metadata.len() > limit)
        {
            report.skipped_files.push(child_relative.to_path_buf());
            return Ok(());
        }
        let kind = if is_executable(metadata) {
            EntryKind::ExecutableFile
        } else {
            EntryKind::File
        };
        report.entries.push(ScannedEntry {
            relative_path: child_relative.to_path_buf(),
            absolute_path: absolute.to_path_buf(),
            kind,
            mode: metadata_mode(metadata, kind),
            fingerprint,
            device: device_of(metadata),
            symlink_target: None,
        });
    } else if metadata.file_type().is_symlink() {
        let target =
            fs::read_link(absolute).map_err(|error| scan_error("read symlink", absolute, error))?;
        report.entries.push(ScannedEntry {
            relative_path: child_relative.to_path_buf(),
            absolute_path: absolute.to_path_buf(),
            kind: EntryKind::Symlink,
            mode: metadata_mode(metadata, EntryKind::Symlink),
            fingerprint,
            device: device_of(metadata),
            symlink_target: Some(target),
        });
    } else {
        return Err(Error::UnsupportedFileType {
            path: absolute.to_path_buf(),
            kind: file_type_name(metadata),
        });
    }
    Ok(())
}

fn device_of(metadata: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        metadata.dev()
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        0
    }
}

const PARALLEL_SCAN_MIN: usize = 256;
const MAX_SCAN_THREADS: usize = 8;

fn scan_threads() -> usize {
    if cfg!(test) {
        return 1;
    }
    std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
        .min(MAX_SCAN_THREADS)
}

fn parallel_metadata(
    items: &[(OsString, PathBuf, PathBuf)],
    threads: usize,
) -> Vec<io::Result<fs::Metadata>> {
    let per_thread = items.len().div_ceil(threads);
    let mut results = Vec::with_capacity(items.len());
    let mut panicked = false;
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|thread| {
                let start = thread * per_thread;
                let end = (start + per_thread).min(items.len());
                let slice = &items[start..end];
                let progress = progress::current();
                scope.spawn(move || {
                    let _counting = progress.install();
                    slice
                        .iter()
                        .map(|(_, _, absolute)| fs::symlink_metadata(absolute))
                        .inspect(|_| progress::step())
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for handle in handles {
            match handle.join() {
                Ok(local) => results.extend(local),
                Err(_) => panicked = true,
            }
        }
    });
    if panicked {
        results.clear();
        for (_, _, absolute) in items {
            results.push(fs::symlink_metadata(absolute));
        }
    }
    results
}

fn stat_before_entry(entry: &ScannedEntry, now: u64) -> Result<(ScannedEntry, bool)> {
    progress::step();
    let metadata = match fs::symlink_metadata(entry.absolute_path()) {
        Ok(metadata) => metadata,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Err(Error::WorkspaceChanged {
                path: entry.relative_path().to_path_buf(),
            });
        }
        Err(error) => return Err(scan_error("stat", entry.absolute_path(), error)),
    };
    let current = entry_from_metadata_at(
        entry.absolute_path().to_path_buf(),
        entry.relative_path(),
        &metadata,
    )?;
    let needs_relist = current.kind() == EntryKind::Directory
        && (entry.kind() != EntryKind::Directory
            || entry.fingerprint() != current.fingerprint()
            || entry.fingerprint().is_racy(now)
            || current.fingerprint().is_racy(now));
    Ok((current, needs_relist))
}

fn parallel_before_stats(
    entries: &[ScannedEntry],
    now: u64,
    threads: usize,
) -> Vec<Result<(ScannedEntry, bool)>> {
    let per_thread = entries.len().div_ceil(threads);
    let mut results = Vec::with_capacity(entries.len());
    let mut panicked = false;
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|thread| {
                let start = thread * per_thread;
                let end = (start + per_thread).min(entries.len());
                let slice = &entries[start..end];
                let progress = progress::current();
                scope.spawn(move || {
                    let _counting = progress.install();
                    slice
                        .iter()
                        .map(|entry| stat_before_entry(entry, now))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for handle in handles {
            match handle.join() {
                Ok(local) => results.extend(local),
                Err(_) => panicked = true,
            }
        }
    });
    if panicked {
        results = entries
            .iter()
            .map(|entry| stat_before_entry(entry, now))
            .collect();
    }
    results
}

fn ensure_real_directory(dir: &Path) -> Result<()> {
    let metadata =
        fs::symlink_metadata(dir).map_err(|error| scan_error("stat directory", dir, error))?;
    if metadata.file_type().is_symlink() {
        return Err(Error::WorkspaceChanged {
            path: dir.to_path_buf(),
        });
    }
    if !metadata.file_type().is_dir() {
        return Err(Error::WorkspaceChanged {
            path: dir.to_path_buf(),
        });
    }
    Ok(())
}

/// Sockets and FIFOs under directories Flash excludes from its default
/// timeline scan are intentionally left live and untouched. Other special
/// files, and sockets/FIFOs elsewhere, remain a hard error.
fn special_file_may_be_skipped(relative: &Path, policy: &ScanPolicy) -> bool {
    const DEFAULT_SKIPPED: &[&str] = &[
        "node_modules",
        "target",
        "dist",
        "build",
        ".next",
        ".venv",
        "__pycache__",
        ".git",
    ];
    relative.components().any(|component| {
        let Component::Normal(name) = component else {
            return false;
        };
        DEFAULT_SKIPPED.iter().any(|skip| name == OsStr::new(skip))
            || policy.skip_directories.iter().any(|skip| skip == name)
    })
}

#[cfg(unix)]
fn is_fifo_or_socket(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::FileTypeExt;

    let kind = metadata.file_type();
    kind.is_fifo() || kind.is_socket()
}

#[cfg(not(unix))]
fn is_fifo_or_socket(_metadata: &fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
fn file_type_name(metadata: &fs::Metadata) -> &'static str {
    use std::os::unix::fs::FileTypeExt;

    let kind = metadata.file_type();
    if kind.is_fifo() {
        "FIFO"
    } else if kind.is_socket() {
        "socket"
    } else if kind.is_block_device() {
        "block device"
    } else if kind.is_char_device() {
        "character device"
    } else {
        "special file"
    }
}

#[cfg(not(unix))]
fn file_type_name(_metadata: &fs::Metadata) -> &'static str {
    "special file"
}

fn is_skip_directory(name: &OsStr, policy: &ScanPolicy) -> bool {
    policy.skip_directories.iter().any(|skip| skip == name)
}

fn is_git_lock(relative: &Path) -> bool {
    let mut components = relative.components();
    match components.next() {
        Some(Component::Normal(name)) if name == OsStr::new(".git") => {}
        _ => return false,
    }
    relative.file_name().is_some_and(ends_with_lock)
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

#[cfg(unix)]
fn is_executable(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;

    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_metadata: &fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
fn metadata_mode(metadata: &fs::Metadata, kind: EntryKind) -> u32 {
    use std::os::unix::fs::PermissionsExt;

    let _ = kind;
    metadata.permissions().mode() & 0o7777
}

#[cfg(not(unix))]
fn metadata_mode(_metadata: &fs::Metadata, kind: EntryKind) -> u32 {
    kind.default_mode()
}

fn scan_error(action: &'static str, path: &Path, source: std::io::Error) -> Error {
    if source.kind() == std::io::ErrorKind::NotFound {
        Error::WorkspaceChanged {
            path: path.to_path_buf(),
        }
    } else {
        Error::Io {
            action,
            path: path.to_path_buf(),
            source,
        }
    }
}

#[cfg(test)]
type BeforeStatHook = Box<dyn FnMut(&Path)>;

#[cfg(test)]
thread_local! {
    static BEFORE_STAT_HOOK: RefCell<Option<BeforeStatHook>> = const { RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_before_stat_hook(hook: Option<BeforeStatHook>) {
    BEFORE_STAT_HOOK.with(|slot| *slot.borrow_mut() = hook);
}

#[cfg(test)]
fn run_before_stat_hook(path: &Path) {
    BEFORE_STAT_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().as_mut() {
            hook(path);
        }
    });
}

#[cfg(test)]
type BeforeReadDirHook = Box<dyn FnMut(&Path)>;

#[cfg(test)]
thread_local! {
    static BEFORE_READ_DIR_HOOK: RefCell<Option<BeforeReadDirHook>> = const { RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_before_read_dir_hook(hook: Option<BeforeReadDirHook>) {
    BEFORE_READ_DIR_HOOK.with(|slot| *slot.borrow_mut() = hook);
}

#[cfg(test)]
fn run_before_read_dir_hook(path: &Path) {
    BEFORE_READ_DIR_HOOK.with(|slot| {
        if let Some(hook) = slot.borrow_mut().as_mut() {
            hook(path);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_rejects_a_directory_replaced_by_a_symlink() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path().join("workspace");
        let outside = temp.path().join("outside");
        fs::create_dir_all(root.join("dir")).expect("create dir");
        fs::create_dir_all(&outside).expect("create outside");
        fs::write(root.join("dir/file.txt"), b"inside").expect("write inside");
        fs::write(outside.join("secret.txt"), b"secret").expect("write outside");

        let root_for_hook = root.clone();
        let outside_for_hook = outside.clone();
        let mut replaced = false;
        set_before_read_dir_hook(Some(Box::new(move |relative| {
            if !replaced && relative == Path::new("dir") {
                let dir = root_for_hook.join("dir");
                fs::rename(&dir, root_for_hook.join("moved-dir")).expect("move dir");
                std::os::unix::fs::symlink(&outside_for_hook, &dir).expect("create symlink");
                replaced = true;
            }
        })));
        let result = scan_workspace(&root, &ScanPolicy::checkpoint());
        set_before_read_dir_hook(None);

        assert!(
            matches!(result, Err(Error::WorkspaceChanged { .. })),
            "{result:?}"
        );
    }
    #[cfg(unix)]
    #[test]
    fn fifo_and_socket_are_skipped_only_under_default_excluded_directories() {
        use std::os::unix::net::UnixListener;
        use std::process::Command;

        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path().join("workspace");
        fs::create_dir_all(root.join("node_modules")).expect("create ignored dirs");
        fs::create_dir_all(root.join("src")).expect("create src");
        // Short names keep the socket path under macOS's 104-byte limit.
        let fifo = root.join("node_modules/p");
        let status = Command::new("mkfifo").arg(&fifo).status().expect("mkfifo");
        assert!(status.success(), "mkfifo failed: {status}");
        let socket = root.join("node_modules/s");
        let listener = UnixListener::bind(&socket).expect("create socket");
        drop(listener);

        let report = scan_workspace_report(&root, &ScanPolicy::checkpoint())
            .expect("special files in excluded directory are tolerated");
        assert!(
            report
                .skipped_files
                .contains(&PathBuf::from("node_modules/p"))
        );
        assert!(
            report
                .skipped_files
                .contains(&PathBuf::from("node_modules/s"))
        );
        assert!(
            !report
                .entries
                .iter()
                .any(|entry| entry.relative_path() == Path::new("node_modules/p"))
        );
        assert!(
            !report
                .entries
                .iter()
                .any(|entry| entry.relative_path() == Path::new("node_modules/s"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn fifo_outside_excluded_directories_remains_unsupported() {
        use std::process::Command;

        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path().join("workspace");
        fs::create_dir_all(&root).expect("create workspace");
        let fifo = root.join("worker.pipe");
        let status = Command::new("mkfifo").arg(&fifo).status().expect("mkfifo");
        assert!(status.success(), "mkfifo failed: {status}");

        let result = scan_workspace_report(&root, &ScanPolicy::checkpoint());
        assert!(
            matches!(result, Err(Error::UnsupportedFileType { kind: "FIFO", .. })),
            "{result:?}"
        );
    }
}
