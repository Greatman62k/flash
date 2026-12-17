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

/// Free-space floor used before auto-enrollment and protected writes.
pub const FREE_SPACE_FLOOR: u64 = 2 * 1024 * 1024 * 1024;

/// Current user's home directory.
pub fn home_dir() -> Result<PathBuf> {
    directories::UserDirs::new()
        .map(|dirs| dirs.home_dir().to_path_buf())
        .context("cannot determine home directory")
}

/// Available bytes on the filesystem containing `path` or its nearest parent.
pub fn available_bytes(path: &Path) -> Result<u64> {
    let mut current = path;
    while !current.exists() {
        current = current
            .parent()
            .context("path has no existing parent filesystem")?;
    }
    let stat = rustix::fs::statvfs(current)
        .map_err(|error| anyhow::anyhow!("stat filesystem {}: {error}", current.display()))?;
    Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
}

/// Locate the real Git executable saved by setup or found on PATH.
pub fn find_real_git(flash_home: &Path) -> Result<PathBuf> {
    let saved = flash_home.join("real-git");
    if saved.is_file() {
        let bytes = fs::read(&saved).with_context(|| format!("read {}", saved.display()))?;
        let trimmed = trim_newline(&bytes);
        if !trimmed.is_empty() {
            return path_from_bytes(trimmed)
                .with_context(|| format!("decode real Git path {}", saved.display()));
        }
    }

    let current_exe = std::env::current_exe()
        .ok()
        .and_then(|path| fs::canonicalize(path).ok());
    let path_env = env::var_os("PATH").context("PATH is not set")?;
    let wrapper_dir = flash_home.join("bin");
    for dir in env::split_paths(&path_env) {
        let candidate = dir.join("git");
        if !candidate.is_file() || candidate.starts_with(&wrapper_dir) {
            continue;
        }
        if let Some(current_exe) = &current_exe
            && fs::canonicalize(&candidate).ok().as_ref() == Some(current_exe)
        {
            continue;
        }
        return Ok(candidate);
    }
    bail!("real Git not found on PATH; install Git and retry `flash setup`")
}

/// Whether protection is disabled for a project vault.
pub fn is_disabled(vault_root: &Path) -> bool {
    vault_root.join("DISABLED").is_file()
}

/// Mark a project vault as disabled.
pub fn disable(vault_root: &Path) -> Result<()> {
    let marker = vault_root.join("DISABLED");
    fs::write(&marker, b"disabled\n").with_context(|| format!("write {}", marker.display()))?;
    flash_engine::platform::set_private_file(&marker)
        .with_context(|| format!("secure {}", marker.display()))?;
    Ok(())
}

/// Remove the disabled marker, if present.
pub fn enable(vault_root: &Path) -> Result<()> {
    let marker = vault_root.join("DISABLED");
    match fs::remove_file(&marker) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("remove {}", marker.display())),
    }
}

fn trim_newline(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && matches!(bytes[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    &bytes[..end]
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    Ok(PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    String::from_utf8(bytes.to_vec())
        .map(PathBuf::from)
        .map_err(|_| anyhow::anyhow!("path is not valid UTF-8"))
}
