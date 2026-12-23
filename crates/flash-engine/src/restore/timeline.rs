//! What an in-place restore takes from a timeline snapshot's `.git`.
//!
//! The timeline saves Git's files so a lost repository can come back. Writing
//! them over a repository that is still there would move its branches back, so
//! that happens only when the caller names a path inside `.git`.

use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use super::SnapshotFile;
use crate::types::SnapshotKind;
use crate::watch::git_dir_of;
use crate::workspace::PathFilter;

/// Drop the Git files of repositories that are still present. Snapshots of
/// other kinds are left as they are.
pub(super) fn keep_live_repositories(
    files: &mut Vec<SnapshotFile>,
    kind: SnapshotKind,
    workspace: &Path,
    filter: &PathFilter,
) {
    if kind != SnapshotKind::Auto {
        return;
    }
    files.retain(|file| {
        let Some(git_dir) = git_dir_of(&file.path) else {
            return true;
        };
        // A lock saved mid-command would only block Git after the restore.
        if file.path.extension() == Some(OsStr::new("lock")) {
            return false;
        }
        filter.paths().iter().any(|path| path.starts_with(&git_dir))
            || !is_repository(&workspace.join(git_dir))
    });
}

/// Whether there is something at `git` that a restore must not overwrite. A
/// directory without `HEAD` is what a partly deleted repository leaves. Any
/// doubt counts as present.
fn is_repository(git: &Path) -> bool {
    match fs::symlink_metadata(git) {
        Ok(metadata) if metadata.is_dir() => !matches!(
            fs::symlink_metadata(git.join("HEAD")),
            Err(error) if error.kind() == ErrorKind::NotFound
        ),
        Ok(_) => true,
        Err(error) => error.kind() != ErrorKind::NotFound,
    }
}
