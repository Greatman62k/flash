//! Git metadata discovery for linked worktrees.
//!
//! Git keeps a linked worktree's private administration in the common
//! repository's `worktrees/` directory, while refs and objects remain shared.
//! This module identifies that exact layout without yet allowing guarded
//! commands to run from it.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::guard::classify::effective_working_dir;
use crate::guard::config::sanitize_git_probe;

/// The metadata layout Git reports for a working tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GitMetadataLayout {
    /// All metadata is under `<workspace>/.git` and is covered by one vault.
    InProject { git_dir: PathBuf },
    /// Git has a private admin directory but shares common metadata with a main worktree.
    LinkedWorktree {
        worktree_root: PathBuf,
        main_workspace: PathBuf,
        git_dir: PathBuf,
        common_dir: PathBuf,
    },
    /// Metadata is external, but does not match the supported linked-worktree layout.
    External { git_dir: PathBuf },
}

/// Inspect the current checkout using Git's own path resolution.
///
/// A linked-worktree result is intentionally descriptive only. The caller must
/// continue blocking guarded commands until pair checkpointing, retention and
/// pair-aware undo are implemented together.
pub(crate) fn inspect(
    real_git: &Path,
    globals: &[OsString],
    workspace: &Path,
) -> Result<GitMetadataLayout> {
    let git_dir = rev_parse_path(real_git, globals, &["--absolute-git-dir"])?;
    let canonical_git = fs::canonicalize(&git_dir)
        .with_context(|| format!("canonicalize Git metadata {}", git_dir.display()))?;
    let canonical_root = fs::canonicalize(workspace)
        .with_context(|| format!("canonicalize project {}", workspace.display()))?;

    let project_git_dir = canonical_root.join(".git");
    if canonical_git.starts_with(&project_git_dir) && std::env::var_os("GIT_COMMON_DIR").is_none() {
        return Ok(GitMetadataLayout::InProject {
            git_dir: canonical_git,
        });
    }

    // Git's common dir is shared by linked worktrees. Resolve a relative
    // result against the effective -C directory, which is important when the
    // command was launched from a subdirectory of the worktree.
    let common_dir = match rev_parse_path(real_git, globals, &["--git-common-dir"]) {
        Ok(path) => path,
        Err(_) => {
            return Ok(GitMetadataLayout::External {
                git_dir: canonical_git,
            });
        }
    };
    let effective_cwd = effective_working_dir(globals).map_err(anyhow::Error::msg)?;
    let common_dir = if common_dir.is_absolute() {
        common_dir
    } else {
        effective_cwd.join(common_dir)
    };
    let Ok(canonical_common) = fs::canonicalize(&common_dir) else {
        return Ok(GitMetadataLayout::External {
            git_dir: canonical_git,
        });
    };

    if metadata_is_inside_project(&canonical_git, &canonical_common, &project_git_dir) {
        return Ok(GitMetadataLayout::InProject {
            git_dir: canonical_git,
        });
    }

    if let Some(main_workspace) =
        linked_main_workspace(&canonical_root, &canonical_git, &canonical_common)
    {
        return Ok(GitMetadataLayout::LinkedWorktree {
            worktree_root: canonical_root,
            main_workspace,
            git_dir: canonical_git,
            common_dir: canonical_common,
        });
    }

    Ok(GitMetadataLayout::External {
        git_dir: canonical_git,
    })
}

fn rev_parse_path(real_git: &Path, globals: &[OsString], options: &[&str]) -> Result<PathBuf> {
    flash_engine::perf::add("subprocess.git", 1);
    let mut command = Command::new(real_git);
    sanitize_git_probe(&mut command);
    let output = command
        .args(globals)
        .args(["rev-parse"])
        .args(options)
        .output()
        .with_context(|| format!("run Git path probe at {}", real_git.display()))?;
    if !output.status.success() {
        bail!(
            "Git path probe {:?} failed: {}",
            options,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    path_from_bytes(trim_line_ending(&output.stdout)).context("decode Git metadata path")
}

fn metadata_is_inside_project(git_dir: &Path, common_dir: &Path, project_git_dir: &Path) -> bool {
    git_dir.starts_with(project_git_dir) && common_dir.starts_with(project_git_dir)
}

/// The main repository's workspace for the linked worktree at `workspace`,
/// read from the files Git leaves (the `.git` pointer, then `commondir`),
/// without running Git. `None` for anything that is not a well-formed linked
/// worktree of a main checkout. `status` and `doctor` use this to tell
/// whether the guard will accept commands there.
pub(crate) fn main_workspace_of(workspace: &Path) -> Option<PathBuf> {
    let root = fs::canonicalize(workspace).ok()?;
    let pointer = fs::read(root.join(".git")).ok()?;
    let line = trim_line_ending(pointer.split(|byte| *byte == b'\n').next()?);
    let value = line.strip_prefix(b"gitdir:")?.trim_ascii();
    let git_dir = pointer_target(&root, value)?;
    let commondir = fs::read(git_dir.join("commondir")).ok()?;
    let common_dir = pointer_target(&git_dir, &commondir)?;
    linked_main_workspace(&root, &git_dir, &common_dir)
}

fn linked_main_workspace(
    worktree_root: &Path,
    git_dir: &Path,
    common_dir: &Path,
) -> Option<PathBuf> {
    // A supported main checkout has its common Git directory at <root>/.git.
    // Submodule metadata and --separate-git-dir layouts do not satisfy this.
    if common_dir.file_name()? != ".git" {
        return None;
    }
    let main_workspace = common_dir.parent()?;
    let main_git = main_workspace.join(".git");
    let main_git_metadata = fs::symlink_metadata(&main_git).ok()?;
    if main_workspace == worktree_root
        || !main_git_metadata.file_type().is_dir()
        || main_git_metadata.file_type().is_symlink()
        || fs::canonicalize(&main_git).ok()? != common_dir
    {
        return None;
    }

    // Git's private per-worktree admin directory must be a direct child of
    // common_dir/worktrees, not an arbitrary directory elsewhere in the repo.
    let worktrees_entry = common_dir.join("worktrees");
    let worktrees_metadata = fs::symlink_metadata(&worktrees_entry).ok()?;
    if !worktrees_metadata.file_type().is_dir() || worktrees_metadata.file_type().is_symlink() {
        return None;
    }
    let worktrees_dir = fs::canonicalize(worktrees_entry).ok()?;
    if git_dir.parent()? != worktrees_dir {
        return None;
    }

    // Require a regular .git pointer file and Git's reciprocal admin pointer.
    // This prevents an unrelated external git-dir checkout from being
    // mistaken for a linked worktree just because it happens to be nested
    // under a directory named worktrees.
    let git_file = worktree_root.join(".git");
    let git_file_metadata = fs::symlink_metadata(&git_file).ok()?;
    if !git_file_metadata.file_type().is_file() || git_file_metadata.file_type().is_symlink() {
        return None;
    }
    let admin_pointer = git_dir.join("gitdir");
    let admin_metadata = fs::symlink_metadata(&admin_pointer).ok()?;
    if !admin_metadata.file_type().is_file() || admin_metadata.file_type().is_symlink() {
        return None;
    }
    let admin_bytes = fs::read(&admin_pointer).ok()?;
    let admin_target = pointer_target(git_dir, &admin_bytes)?;
    if admin_target != fs::canonicalize(&git_file).ok()? {
        return None;
    }

    // A main repository that Git calls bare has no main working tree to
    // protect: what looks like its workspace is only the directory around it.
    if marks_repository_bare(common_dir) {
        return None;
    }

    Some(main_workspace.to_path_buf())
}

/// Whether the main repository's own configuration says `core.bare = true`:
/// `<common>/config`, overridden by `<common>/config.worktree` (where Git
/// moves the setting when `extensions.worktreeConfig` is on). Read from the
/// files, like the rest of this check. A file that exists but cannot be read
/// counts as bare, so the answer fails closed.
fn marks_repository_bare(common_dir: &Path) -> bool {
    let mut bare = false;
    for name in ["config", "config.worktree"] {
        let path = common_dir.join(name);
        match fs::read(&path) {
            Ok(bytes) => {
                if let Some(setting) = core_bare_setting(&String::from_utf8_lossy(&bytes)) {
                    bare = setting;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return true,
        }
    }
    bare
}

/// The last `core.bare` value in a Git config file's text, if any. A small
/// reader for this one key: section names and keys are case-insensitive, a
/// key with no value means true, and `include`s are not followed.
fn core_bare_setting(text: &str) -> Option<bool> {
    let mut in_core = false;
    let mut setting = None;
    for line in text.lines() {
        let mut rest = line.trim();
        if let Some(header) = rest.strip_prefix('[') {
            let Some((name, after)) = header.split_once(']') else {
                in_core = false;
                continue;
            };
            in_core = name.trim().eq_ignore_ascii_case("core");
            rest = after.trim();
        }
        if !in_core || rest.is_empty() || rest.starts_with(['#', ';']) {
            continue;
        }
        let (key, value) = match rest.split_once('=') {
            Some((key, value)) => (key.trim(), Some(value)),
            None => (rest, None),
        };
        if !key.eq_ignore_ascii_case("bare") {
            continue;
        }
        let value = value.map(|value| {
            let value = value.split(['#', ';']).next().unwrap_or("");
            value.trim().trim_matches('"').to_ascii_lowercase()
        });
        setting = Some(match value.as_deref() {
            None => true,
            // Git reads any non-zero integer as true.
            Some(value) => {
                matches!(value, "true" | "yes" | "on" | "")
                    || value.parse::<i64>().is_ok_and(|number| number != 0)
            }
        });
    }
    setting
}

fn pointer_target(base: &Path, bytes: &[u8]) -> Option<PathBuf> {
    let bytes = trim_line_ending(bytes);
    if bytes.is_empty() || bytes.contains(&b'\n') || bytes.contains(&b'\r') {
        return None;
    }
    let path = path_from_bytes(bytes).ok()?;
    let path = if path.is_absolute() {
        path
    } else {
        base.join(path)
    };
    fs::canonicalize(path).ok()
}

fn trim_line_ending(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && matches!(bytes[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    &bytes[..end]
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt;

    Ok(PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    String::from_utf8(bytes.to_vec())
        .map(PathBuf::from)
        .map_err(|_| anyhow::anyhow!("Git metadata path is not valid UTF-8"))
}

#[cfg(test)]
#[path = "linked_worktree_tests.rs"]
mod tests;
