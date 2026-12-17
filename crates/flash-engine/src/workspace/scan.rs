use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Component, Path, PathBuf};

#[cfg(test)]
use std::cell::RefCell;

use crate::error::{Error, Result};
use crate::vault::EntryKind;
use crate::vault::cache::FileFingerprint;
use crate::workspace::tracked::TrackedIndex;

/// Policy for walking a workspace.
#[derive(Debug, Clone, Default)]
pub struct ScanPolicy {
    /// Directory names skipped during the walk.
    pub skip_directories: Vec<OsString>,
    /// Files tracked by Git. Inside a skipped directory only these files are kept.
    pub tracked_files: Vec<PathBuf>,
    /// Skip Git lock files under `.git`.
    pub skip_git_locks: bool,
    /// Skip regular files larger than this many bytes.
    pub max_file_bytes: Option<u64>,
}

impl ScanPolicy {
    /// Policy for a Guard checkpoint: include ignored folders and `.git`, skip locks.
    pub fn checkpoint() -> Self {
        Self {
            skip_directories: Vec::new(),
            tracked_files: Vec::new(),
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
    symlink_target: Option<PathBuf>,
}

impl ScannedEntry {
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
            symlink_target,
        }
    }
}

/// Scan result including files left out because they are too large.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub entries: Vec<ScannedEntry>,
    pub skipped_large_files: Vec<PathBuf>,
}

/// Walk a workspace without following symlinks.
pub fn scan_workspace(root: &Path, policy: &ScanPolicy) -> Result<Vec<ScannedEntry>> {
    Ok(scan_workspace_report(root, policy)?.entries)
}

/// Walk a workspace and report files skipped by the size policy.
pub fn scan_workspace_report(root: &Path, policy: &ScanPolicy) -> Result<ScanReport> {
    let tracked = TrackedIndex::new(&policy.tracked_files);
    let mut report = ScanReport::default();
    scan_dir(root, Path::new(""), policy, &tracked, &mut report, false)?;
    report
        .entries
        .sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    report.skipped_large_files.sort();
    Ok(report)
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
    let tracked = TrackedIndex::new(&policy.tracked_files);
    let mut report = ScanReport::default();
    for path in paths {
        if path.as_os_str().is_empty() || !is_relative_normal(path) {
            return Err(Error::InvalidWorkspace {
                path: root.join(path),
                reason: "incremental scan path is not a normal relative path",
            });
        }
        let absolute = root.join(path);
        let metadata = match fs::symlink_metadata(&absolute) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(scan_error("stat", &absolute, error)),
        };
        let inside = inside_skipped_directory(path, policy);
        scan_relative_entry(root, path, &metadata, policy, &tracked, &mut report, inside)?;
        if metadata.file_type().is_dir() {
            scan_dir(root, path, policy, &tracked, &mut report, inside)?;
        }
    }
    report
        .entries
        .sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    report
        .entries
        .dedup_by(|left, right| left.relative_path == right.relative_path);
    report.skipped_large_files.sort();
    report.skipped_large_files.dedup();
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
            report.skipped_large_files.push(relative.to_path_buf());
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

    for entry in read_dir {
        let entry = entry.map_err(|error| scan_error("read directory entry", &dir, error))?;
        let name = entry.file_name();
        let child_relative = relative.join(&name);
        let absolute = root.join(&child_relative);
        #[cfg(test)]
        run_before_stat_hook(&child_relative);
        let metadata = fs::symlink_metadata(&absolute)
            .map_err(|error| scan_error("stat", &absolute, error))?;
        let fingerprint = FileFingerprint::from_metadata(&metadata);

        if metadata.file_type().is_dir() {
            let dir_is_skipped = inside_skipped || is_skip_directory(&name, policy);
            if dir_is_skipped && !tracked.has_under(&child_relative) {
                continue;
            }
            report.entries.push(ScannedEntry {
                relative_path: child_relative.clone(),
                absolute_path: absolute.clone(),
                kind: EntryKind::Directory,
                mode: metadata_mode(&metadata, EntryKind::Directory),
                fingerprint,
                symlink_target: None,
            });
            scan_dir(
                root,
                &child_relative,
                policy,
                tracked,
                report,
                dir_is_skipped,
            )?;
            continue;
        }
        if inside_skipped && !tracked.contains(&child_relative) {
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
                report.skipped_large_files.push(child_relative);
                continue;
            }
            let kind = if is_executable(&metadata) {
                EntryKind::ExecutableFile
            } else {
                EntryKind::File
            };
            report.entries.push(ScannedEntry {
                relative_path: child_relative,
                absolute_path: absolute,
                kind,
                mode: metadata_mode(&metadata, kind),
                fingerprint,
                symlink_target: None,
            });
        } else if metadata.file_type().is_symlink() {
            let target = fs::read_link(&absolute)
                .map_err(|error| scan_error("read symlink", &absolute, error))?;
            report.entries.push(ScannedEntry {
                relative_path: child_relative,
                absolute_path: absolute,
                kind: EntryKind::Symlink,
                mode: metadata_mode(&metadata, EntryKind::Symlink),
                fingerprint,
                symlink_target: Some(target),
            });
        } else {
            return Err(Error::UnsupportedFileType {
                path: absolute,
                kind: file_type_name(&metadata),
            });
        }
    }

    Ok(())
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
}
