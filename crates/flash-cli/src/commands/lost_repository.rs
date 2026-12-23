//! Point at the saved copy of a repository that has gone from the workspace.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use flash_engine::{Vault, latest_repository_snapshot};

/// The command that restores `.git`, when it is missing and history has it.
pub(super) fn warning(vault: &Vault, workspace: &Path) -> Option<String> {
    let missing = matches!(
        fs::symlink_metadata(workspace.join(".git/HEAD")),
        Err(error) if error.kind() == ErrorKind::NotFound
    );
    if !missing {
        return None;
    }
    match latest_repository_snapshot(vault) {
        Ok(found) => found.map(|id| {
            format!(".git is missing or incomplete; get it back with `flash restore {id} .git`")
        }),
        Err(error) => Some(format!(
            ".git is missing or incomplete and history could not be searched: {error}"
        )),
    }
}
