//! Project identity and vault location.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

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
    find_git_workspace(start).ok_or_else(not_a_project)
}

/// Find a workspace from `.git`, or from a vault's stored `WORKSPACE` path.
pub fn find_workspace_from_vault(home: &Path, start: &Path) -> Result<PathBuf> {
    if let Some(workspace) = find_git_workspace(start) {
        return Ok(workspace);
    }
    find_enrolled_workspace(home, start)
}

fn find_git_workspace(start: &Path) -> Option<PathBuf> {
    for dir in start.ancestors() {
        if dir.join(".git").exists() {
            return Some(dir.to_path_buf());
        }
    }
    None
}

fn find_enrolled_workspace(home: &Path, start: &Path) -> Result<PathBuf> {
    let start = canonical_or_owned(start);
    let mut best: Option<(usize, PathBuf)> = None;
    for project in enrolled_projects(home)? {
        let workspace = canonical_or_owned(&project.workspace);
        if !start.starts_with(&workspace) {
            continue;
        }
        let depth = workspace.components().count();
        if best
            .as_ref()
            .is_none_or(|(best_depth, _)| depth > *best_depth)
        {
            best = Some((depth, workspace));
        }
    }
    best.map(|(_, workspace)| workspace)
        .ok_or_else(not_a_project)
}

fn canonical_or_owned(path: &Path) -> PathBuf {
    match fs::canonicalize(path) {
        Ok(path) => path,
        Err(_) => path.to_path_buf(),
    }
}

fn not_a_project() -> anyhow::Error {
    anyhow::anyhow!("not inside a Git repository; run this command from a project")
}

/// Free-space floor used before auto-enrollment and protected writes.
pub const FREE_SPACE_FLOOR: u64 = flash_engine::platform::FREE_SPACE_FLOOR;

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

/// How long a one-time `allow-once` approval stays valid.
pub const ALLOW_ONCE_TTL_MS: u64 = 5 * 60 * 1000;

/// Record a one-time approval for the next blocked guarded command.
pub fn write_allow_once(vault_root: &Path) -> Result<()> {
    let marker = vault_root.join("ALLOW_ONCE");
    let contents = format!("{}\n", current_ms());
    fs::write(&marker, contents).with_context(|| format!("write {}", marker.display()))?;
    flash_engine::platform::set_private_file(&marker)
        .with_context(|| format!("secure {}", marker.display()))?;
    Ok(())
}

/// Consume a one-time approval. Stale or malformed markers are removed and rejected.
pub fn take_allow_once(vault_root: &Path) -> Result<bool> {
    let marker = vault_root.join("ALLOW_ONCE");
    let contents = match fs::read(&marker) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).with_context(|| format!("read {}", marker.display())),
    };
    match fs::remove_file(&marker) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).with_context(|| format!("remove {}", marker.display())),
    }
    let issued_ms = String::from_utf8_lossy(&contents).trim().parse::<u64>();
    let Ok(issued_ms) = issued_ms else {
        return Ok(false);
    };
    let now = current_ms();
    Ok(now >= issued_ms && now.saturating_sub(issued_ms) <= ALLOW_ONCE_TTL_MS)
}

fn current_ms() -> u64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        Err(_) => 0,
    }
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

/// One enrolled project discovered from vault metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrolledProject {
    pub vault_root: PathBuf,
    pub workspace: PathBuf,
}

/// Persist a vault's workspace path for the daemon.
pub fn write_workspace(vault_root: &Path, workspace: &Path) -> Result<()> {
    let path = vault_root.join("WORKSPACE");
    fs::write(&path, path_bytes(workspace)).with_context(|| format!("write {}", path.display()))?;
    flash_engine::platform::set_private_file(&path)
        .with_context(|| format!("secure {}", path.display()))?;
    Ok(())
}

/// List enrolled projects from `FLASH_HOME/projects`.
pub fn enrolled_projects(flash_home: &Path) -> Result<Vec<EnrolledProject>> {
    let projects_dir = flash_home.join("projects");
    let entries = match fs::read_dir(&projects_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error).with_context(|| format!("read {}", projects_dir.display()));
        }
    };
    let mut enrolled = Vec::new();
    for entry in entries {
        let entry = entry.with_context(|| format!("read {}", projects_dir.display()))?;
        let vault_root = entry.path();
        if !vault_root.is_dir() {
            continue;
        }
        let workspace_file = vault_root.join("WORKSPACE");
        let bytes = match fs::read(&workspace_file) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("read {}", workspace_file.display()));
            }
        };
        let bytes = trim_newline(&bytes);
        if bytes.is_empty() {
            continue;
        }
        if let Ok(workspace) = path_from_bytes(bytes) {
            enrolled.push(EnrolledProject {
                vault_root,
                workspace,
            });
        }
    }
    enrolled.sort_by(|left, right| left.vault_root.cmp(&right.vault_root));
    Ok(enrolled)
}

/// Paths tracked by Git in a workspace.
pub fn tracked_files(flash_home: &Path, workspace: &Path) -> Result<Vec<PathBuf>> {
    let real_git = find_real_git(flash_home)?;
    let output = Command::new(real_git)
        .arg("-C")
        .arg(workspace)
        .args(["ls-files", "-z"])
        .output()
        .context("run git ls-files")?;
    if !output.status.success() {
        bail!(
            "git ls-files failed in {}: {}",
            workspace.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let mut files = Vec::new();
    for bytes in output.stdout.split(|byte| *byte == 0) {
        if bytes.is_empty() {
            continue;
        }
        if let Ok(path) = path_from_bytes(bytes) {
            files.push(path);
        }
    }
    Ok(files)
}
