use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::error::{Error, Result};
use crate::vault::EntryKind;

/// Policy for walking a workspace.
#[derive(Debug, Clone, Default)]
pub struct ScanPolicy {
    /// Directory names skipped during the walk.
    pub skip_directories: Vec<OsString>,
    /// Skip Git lock files under `.git`.
    pub skip_git_locks: bool,
}

impl ScanPolicy {
    /// Policy for a checkpoint: include ignored folders and `.git`, skip locks.
    pub fn checkpoint() -> Self {
        Self {
            skip_directories: Vec::new(),
            skip_git_locks: true,
        }
    }
}

/// One scanned workspace entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedEntry {
    relative_path: PathBuf,
    absolute_path: PathBuf,
    kind: EntryKind,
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
}

/// Walk a workspace without following symlinks.
pub fn scan_workspace(root: &Path, policy: &ScanPolicy) -> Result<Vec<ScannedEntry>> {
    let mut entries = Vec::new();
    scan_dir(root, Path::new(""), policy, &mut entries)?;
    entries.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    Ok(entries)
}

fn scan_dir(
    root: &Path,
    relative: &Path,
    policy: &ScanPolicy,
    entries: &mut Vec<ScannedEntry>,
) -> Result<()> {
    let dir = root.join(relative);
    let read_dir = fs::read_dir(&dir).map_err(|error| io_error("read directory", &dir, error))?;

    for entry in read_dir {
        let entry = entry.map_err(|error| io_error("read directory entry", &dir, error))?;
        let name = entry.file_name();
        let child_relative = relative.join(&name);
        let absolute = root.join(&child_relative);
        let metadata =
            fs::symlink_metadata(&absolute).map_err(|error| io_error("stat", &absolute, error))?;

        if metadata.file_type().is_dir() {
            if policy.skip_directories.iter().any(|skip| skip == &name) {
                continue;
            }
            scan_dir(root, &child_relative, policy, entries)?;
        } else if metadata.file_type().is_file() {
            if policy.skip_git_locks && is_git_lock(&child_relative) {
                continue;
            }
            let kind = if is_executable(&metadata) {
                EntryKind::ExecutableFile
            } else {
                EntryKind::File
            };
            entries.push(ScannedEntry {
                relative_path: child_relative,
                absolute_path: absolute,
                kind,
            });
        } else if metadata.file_type().is_symlink() {
            entries.push(ScannedEntry {
                relative_path: child_relative,
                absolute_path: absolute,
                kind: EntryKind::Symlink,
            });
        }
    }

    Ok(())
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

fn io_error(action: &'static str, path: &Path, source: std::io::Error) -> Error {
    Error::Io {
        action,
        path: path.to_path_buf(),
        source,
    }
}
