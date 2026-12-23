//! Git directories in the timeline.
//!
//! A repository is only useful when its refs and objects agree, so a change
//! anywhere inside a `.git` directory re-reads the whole directory, and the
//! save's consistency pass then covers all of it. When that cannot be done,
//! the files around it are still saved.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use crate::error::Result;
use crate::types::ObjectId;
use crate::vault::{ObjectKind, Tree, Vault};

const GIT_DIR: &str = ".git";

/// Widen every path inside a `.git` to that `.git` itself.
pub(super) fn whole_git_dirs(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths
        .iter()
        .map(|path| git_dir_of(path).unwrap_or_else(|| path.clone()))
        .collect()
}

/// The first `.git` on a relative path, including the components above it.
pub(crate) fn git_dir_of(path: &Path) -> Option<PathBuf> {
    let mut prefix = PathBuf::new();
    for component in path.components() {
        prefix.push(component);
        if component == Component::Normal(OsStr::new(GIT_DIR)) {
            return Some(prefix);
        }
    }
    None
}

/// `tree` with the root `.git` of `previous`, so a save that could not read
/// Git's files keeps the last consistent copy instead of dropping it.
pub(super) fn with_previous_git(
    vault: &Vault,
    tree: ObjectId,
    previous: ObjectId,
) -> Result<ObjectId> {
    let read = |id| Tree::decode(&vault.read_object(ObjectKind::Tree, id)?);
    let is_git = |name: &[u8]| name == GIT_DIR.as_bytes();
    let Some(git) = read(previous)?
        .entries()
        .iter()
        .find(|entry| is_git(entry.name()))
        .cloned()
    else {
        return Ok(tree);
    };
    let mut entries = read(tree)?.entries().to_vec();
    entries.retain(|entry| !is_git(entry.name()));
    entries.push(git);
    vault.put_tree(&Tree::new(entries)?)
}
