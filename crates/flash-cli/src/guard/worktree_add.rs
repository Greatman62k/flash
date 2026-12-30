//! Where `git worktree add` may put a new worktree.
//!
//! Inside the project, the project's checkpoint covers the destination.
//! Outside it, only a path that does not exist yet or an empty folder is
//! accepted, so that nothing there can be overwritten. No snapshot covers the
//! new worktree when it is created, and callers must say so ([`note`]).

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::guard::classify::{effective_working_dir, worktree_add_target_resolved};
use crate::project;

/// Check the destination of a resolved command. Returns it when the command is
/// a `worktree add` that goes outside `root`.
pub(crate) fn outside_destination(
    home: &Path,
    globals: &[OsString],
    root: &Path,
    resolved_args: &[OsString],
) -> Result<Option<PathBuf>> {
    let mut outside = None;
    for target in targets(resolved_args) {
        let cwd = effective_working_dir(globals).map_err(anyhow::Error::msg)?;
        outside = check(home, root, &cwd, &target)?.or(outside);
    }
    Ok(outside)
}

/// What to say when an allowed command creates a worktree outside `root`.
/// Call it after the command has passed the guard. `None` while protection is
/// off, which is already said and saves nothing.
pub(crate) fn note(
    home: &Path,
    globals: &[OsString],
    root: &Path,
    vault_path: &Path,
    resolved_args: &[OsString],
) -> Option<String> {
    if project::is_disabled(vault_path) {
        return None;
    }
    let destination = outside_destination(home, globals, root, resolved_args)
        .ok()
        .flatten()?;
    Some(format!(
        "the new worktree {} has no snapshot yet: Flash saves {}, not the new folder. Run `flash on` in the new worktree to protect its files",
        destination.display(),
        root.display()
    ))
}

/// The argument parser reads `--orphan` as taking a value, while Git reads it
/// as a flag. Both readings are checked.
fn targets(resolved_args: &[OsString]) -> Vec<OsString> {
    let mut targets: Vec<OsString> = worktree_add_target_resolved(resolved_args)
        .into_iter()
        .collect();
    if resolved_args.iter().any(|arg| arg == "--orphan") {
        let without: Vec<OsString> = resolved_args
            .iter()
            .filter(|arg| *arg != "--orphan")
            .cloned()
            .collect();
        targets.extend(worktree_add_target_resolved(&without));
    }
    targets
}

fn check(home: &Path, root: &Path, cwd: &Path, target: &OsStr) -> Result<Option<PathBuf>> {
    // Drops a trailing `/`, which would otherwise follow a final symlink.
    let absolute: PathBuf = cwd.join(target).components().collect();
    let found = match fs::symlink_metadata(&absolute) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        Err(error) => {
            return Err(error)
                .with_context(|| format!("inspect worktree destination {}", absolute.display()));
        }
    };
    let (checked, destination) = if found.is_some() {
        let resolved = fs::canonicalize(&absolute)
            .with_context(|| format!("resolve worktree destination {}", absolute.display()))?;
        (resolved.clone(), resolved)
    } else {
        let parent = fs::canonicalize(absolute.parent().unwrap_or(cwd)).with_context(|| {
            format!(
                "resolve parent of worktree destination {}",
                absolute.display()
            )
        })?;
        let destination = absolute
            .file_name()
            .map_or_else(|| parent.clone(), |name| parent.join(name));
        (parent, destination)
    };
    let root = fs::canonicalize(root).context("resolve protected project root")?;
    if checked.starts_with(&root) {
        return Ok(None);
    }
    let refuse = |why: &str| {
        format!(
            "worktree destination {} is outside protected project {} and {why}",
            absolute.display(),
            root.display()
        )
    };
    let empty_or_new = match found {
        None => true,
        // A symlink is not a directory here, wherever it points.
        Some(metadata) => {
            metadata.is_dir()
                && fs::read_dir(&absolute)
                    .with_context(|| refuse("cannot be listed"))?
                    .next()
                    .is_none()
        }
    };
    if !empty_or_new {
        bail!(refuse("is not a new or empty folder"));
    }
    let home = fs::canonicalize(home).context("resolve the Flash home")?;
    if destination.starts_with(&home) {
        bail!(refuse("is inside Flash's own data folder"));
    }
    Ok(Some(destination))
}
