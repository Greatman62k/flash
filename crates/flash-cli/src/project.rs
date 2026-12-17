//! Project identity and vault location.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use flash_engine::ObjectId;

/// Resolve the Flash home directory.
pub fn flash_home() -> Result<PathBuf> {
    if let Some(home) = env::var_os("FLASH_HOME") {
        return Ok(PathBuf::from(home));
    }
    let dirs = directories::ProjectDirs::from("", "", "flash")
        .context("cannot determine platform data directory; set FLASH_HOME")?;
    Ok(dirs.data_dir().to_path_buf())
}

/// Stable content id for a workspace path.
pub fn project_id(workspace: &Path) -> Result<ObjectId> {
    let canonical = fs::canonicalize(workspace)
        .with_context(|| format!("canonicalize workspace {}", workspace.display()))?;
    Ok(ObjectId::from_content(&path_bytes(&canonical)))
}

/// Vault directory for a workspace.
pub fn vault_path(home: &Path, workspace: &Path) -> Result<PathBuf> {
    Ok(home.join("projects").join(project_id(workspace)?.to_hex()))
}

#[cfg(unix)]
fn path_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;

    path.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn path_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().as_bytes().to_vec()
}

/// Find the nearest Git workspace root from `start`.
pub fn find_workspace(start: &Path) -> Result<PathBuf> {
    for dir in start.ancestors() {
        if dir.join(".git").exists() {
            return Ok(dir.to_path_buf());
        }
    }
    bail!("not inside a Git repository; run this command from a project")
}
