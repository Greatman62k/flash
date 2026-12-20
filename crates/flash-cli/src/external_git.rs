//! Checkouts whose Git metadata lives outside the project directory.
//!
//! In a linked worktree, a submodule, or a checkout made with
//! `--separate-git-dir`, `.git` is a file that points elsewhere. The guard
//! cannot checkpoint a submodule or a separate Git directory yet, so it blocks
//! every guarded Git command there (`guard/run.rs`). A linked worktree is
//! covered by a paired checkpoint (`pair.rs`) for the commands that module
//! supports, but only while its main repository is protected too; otherwise
//! the guard blocks there as well. `flash on` still creates a vault in each,
//! which is useful: the watcher saves the timeline, and `git worktree remove`
//! of a linked worktree checkpoints that worktree's own vault first. What
//! `flash on`, `status` and `doctor` must not do is say "protecting" without
//! also saying what stays blocked. `status` goes further: it does not say
//! "protected" at all while the guard is blocked
//! (`commands/status_headline.rs`).

use std::fs;
use std::path::{Path, PathBuf};

/// The one line shown by `flash on`, `flash status` and `flash doctor`.
pub(crate) const WARNING: &str = "Guarded Git commands inside this checkout stay blocked (Flash can't checkpoint submodules or separate Git directories yet). This vault covers the timeline, and `git worktree remove` from the main repository for a linked worktree.";

/// The warning for a linked worktree whose main repository is not protected.
pub(crate) const LINKED_WARNING: &str = "Guarded Git commands inside this checkout stay blocked until the main repository it belongs to is protected by Flash (run `flash on` there). This vault covers the timeline, and `git worktree remove` from the main repository.";

/// The warning for `workspace`, or `None` when the guard covers it: its Git
/// metadata is inside it, or it is a linked worktree whose main repository
/// has a vault and protection switched on.
pub(crate) fn warning_for(home: &Path, workspace: &Path) -> Option<&'static str> {
    git_dir_outside(workspace)?;
    let Some(main) = crate::guard::linked_worktree::main_workspace_of(workspace) else {
        return Some(WARNING);
    };
    let main_covered = crate::project::vault_path(home, &main)
        .is_ok_and(|vault| vault.is_dir() && !crate::project::is_disabled(&vault));
    if main_covered {
        None
    } else {
        Some(LINKED_WARNING)
    }
}

/// Where Git keeps this checkout's metadata, if that is outside `<workspace>/.git`.
///
/// This is the rule the guard applies (`linked_worktree::inspect`), decided from
/// the files alone so that `flash on` does not need to run Git. A missing or
/// unreadable `.git` gives `None`: nothing is known, so nothing is claimed.
pub(crate) fn git_dir_outside(workspace: &Path) -> Option<PathBuf> {
    let dot_git = workspace.join(".git");
    let metadata = fs::symlink_metadata(&dot_git).ok()?;
    if metadata.is_file() {
        // A `.git` file always points away from the project, whatever it says.
        return Some(gitdir_pointer(workspace, &dot_git).unwrap_or(dot_git));
    }
    let canonical_root = fs::canonicalize(workspace).ok()?;
    let canonical_git = fs::canonicalize(&dot_git).ok()?;
    (!canonical_git.starts_with(canonical_root.join(".git"))).then_some(canonical_git)
}

#[cfg(unix)]
fn gitdir_pointer(workspace: &Path, dot_git: &Path) -> Option<PathBuf> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let contents = fs::read(dot_git).ok()?;
    let line = contents.split(|byte| *byte == b'\n').next()?;
    let value = line.strip_prefix(b"gitdir:")?;
    let value = value.trim_ascii();
    if value.is_empty() {
        return None;
    }
    Some(workspace.join(OsStr::from_bytes(value)))
}

#[cfg(not(unix))]
fn gitdir_pointer(workspace: &Path, dot_git: &Path) -> Option<PathBuf> {
    let contents = fs::read_to_string(dot_git).ok()?;
    let value = contents.lines().next()?.strip_prefix("gitdir:")?.trim();
    (!value.is_empty()).then(|| workspace.join(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn a_normal_git_directory_is_inside_the_project() {
        let temp = tempdir().expect("temp dir");
        fs::create_dir(temp.path().join(".git")).expect("create .git");
        assert_eq!(git_dir_outside(temp.path()), None);
        assert_eq!(warning_for(temp.path(), temp.path()), None);
    }

    #[test]
    fn no_git_entry_claims_nothing() {
        let temp = tempdir().expect("temp dir");
        assert_eq!(git_dir_outside(temp.path()), None);
    }

    #[test]
    fn a_dot_git_file_points_outside_with_an_absolute_or_relative_path() {
        let temp = tempdir().expect("temp dir");
        fs::write(
            temp.path().join(".git"),
            "gitdir: /elsewhere/.git/worktrees/wt\n",
        )
        .expect("write .git file");
        assert_eq!(
            git_dir_outside(temp.path()),
            Some(PathBuf::from("/elsewhere/.git/worktrees/wt"))
        );
        fs::write(
            temp.path().join(".git"),
            "gitdir: ../main/.git/modules/sub\n",
        )
        .expect("write .git file");
        assert_eq!(
            git_dir_outside(temp.path()),
            Some(temp.path().join("../main/.git/modules/sub"))
        );
        assert_eq!(warning_for(temp.path(), temp.path()), Some(WARNING));
    }

    #[test]
    fn an_unreadable_dot_git_file_is_still_outside() {
        let temp = tempdir().expect("temp dir");
        fs::write(temp.path().join(".git"), "not a pointer").expect("write .git file");
        assert_eq!(git_dir_outside(temp.path()), Some(temp.path().join(".git")));
    }

    #[test]
    fn a_dot_git_symlink_to_another_directory_is_outside() {
        let temp = tempdir().expect("temp dir");
        let project = temp.path().join("project");
        let elsewhere = temp.path().join("elsewhere.git");
        fs::create_dir(&project).expect("create project");
        fs::create_dir(&elsewhere).expect("create git dir");
        std::os::unix::fs::symlink(&elsewhere, project.join(".git")).expect("symlink");
        assert_eq!(
            git_dir_outside(&project),
            Some(fs::canonicalize(&elsewhere).expect("canonical"))
        );
    }

    #[test]
    fn the_warning_says_what_stays_blocked_and_what_the_vault_covers() {
        assert!(WARNING.starts_with("Guarded Git commands inside this checkout stay blocked"));
        assert!(WARNING.contains("submodules or separate Git directories"));
        assert!(
            LINKED_WARNING.starts_with("Guarded Git commands inside this checkout stay blocked")
        );
        assert!(LINKED_WARNING.contains("flash on"));
        assert!(LINKED_WARNING.contains("covers the timeline"));
        assert!(WARNING.contains("covers the timeline"));
        assert!(WARNING.contains("git worktree remove"));
    }
}
