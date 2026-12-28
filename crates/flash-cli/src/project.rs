//! Project identity and vault location.

use std::env;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use flash_engine::ObjectId;

static NEXT_METADATA_TEMP: AtomicU64 = AtomicU64::new(0);

/// Resolve the Flash home directory for the CLI and the background service.
///
/// The Git guard and the `rm`/`mv` shims must use `trust::trusted_home` instead:
/// they run under whatever environment the caller built.
pub fn flash_home() -> Result<PathBuf> {
    flash_home_from(env::var_os("FLASH_HOME"))
}

/// Resolve the Flash home from a `FLASH_HOME` value, or the platform default.
pub(crate) fn flash_home_from(value: Option<std::ffi::OsString>) -> Result<PathBuf> {
    if let Some(home) = value {
        if home.is_empty() {
            bail!("FLASH_HOME is empty; set it to an absolute directory");
        }
        let path = PathBuf::from(home);
        if !path.is_absolute() {
            bail!("FLASH_HOME must be an absolute path: {}", path.display());
        }
        return Ok(path);
    }
    let dirs = directories::ProjectDirs::from("", "", "flash")
        .context("cannot determine platform data directory; set FLASH_HOME")?;
    Ok(dirs.data_dir().to_path_buf())
}

/// Id of a workspace's project. It follows the folder through a rename.
pub fn project_id(home: &Path, workspace: &Path) -> Result<ObjectId> {
    let canonical = fs::canonicalize(workspace)
        .with_context(|| format!("canonicalize workspace {}", workspace.display()))?;
    crate::identity::resolve(home, &canonical)
}

/// Vault directory for a workspace.
pub fn vault_path(home: &Path, workspace: &Path) -> Result<PathBuf> {
    if !home.is_absolute() {
        bail!("FLASH_HOME must be an absolute path: {}", home.display());
    }
    let workspace_canonical = fs::canonicalize(workspace)
        .with_context(|| format!("canonicalize workspace {}", workspace.display()))?;
    let id = project_id(home, workspace)?;
    let vault = home.join("projects").join(id.to_hex());
    let vault_normalized = canonical_or_absolute(&vault);
    if vault_normalized.starts_with(&workspace_canonical)
        || workspace_canonical.starts_with(&vault_normalized)
    {
        bail!(
            "FLASH_HOME {} would place the vault inside or around workspace {}; choose a directory outside the project",
            home.display(),
            workspace.display()
        );
    }
    crate::identity::follow(home, id, &workspace_canonical)?;
    Ok(vault)
}

#[cfg(unix)]
pub(crate) fn path_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;

    path.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
pub(crate) fn path_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().as_bytes().to_vec()
}

/// Find the nearest Git workspace root from `start`.
pub fn find_workspace(start: &Path) -> Result<PathBuf> {
    find_git_workspace(start).ok_or_else(not_a_project)
}

/// Find a workspace from `.git`, or from a vault's stored `WORKSPACE` path.
pub fn find_workspace_from_vault(home: &Path, start: &Path) -> Result<PathBuf> {
    let git_root = find_git_workspace(start);
    let enrolled = deepest_enrolled_workspace(home, start)?;
    match (git_root, enrolled) {
        (Some(git_root), Some(enrolled_workspace)) => {
            let git_canonical = canonical_or_owned(&git_root);
            let enrolled_canonical = canonical_or_owned(&enrolled_workspace);
            let start_canonical = canonical_or_owned(start);
            let enrolled_is_deeper = enrolled_canonical.starts_with(&git_canonical)
                && enrolled_canonical != git_canonical
                && !enrolled_canonical.join(".git").exists()
                && start_canonical.starts_with(&enrolled_canonical);
            if enrolled_is_deeper {
                Ok(enrolled_canonical)
            } else {
                Ok(git_root)
            }
        }
        (Some(git_root), None) => Ok(git_root),
        (None, Some(enrolled_workspace)) => Ok(enrolled_workspace),
        (None, None) => Err(not_a_project()),
    }
}

fn find_git_workspace(start: &Path) -> Option<PathBuf> {
    for dir in start.ancestors() {
        if dir.join(".git").exists() {
            return Some(dir.to_path_buf());
        }
    }
    None
}

fn deepest_enrolled_workspace(home: &Path, start: &Path) -> Result<Option<PathBuf>> {
    let start = canonical_or_owned(start);
    let mut best: Option<(usize, PathBuf)> = None;
    for project in enrolled_projects_report(home)?.projects {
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
    Ok(best.map(|(_, workspace)| workspace))
}

fn canonical_or_owned(path: &Path) -> PathBuf {
    match fs::canonicalize(path) {
        Ok(path) => path,
        Err(_) => path.to_path_buf(),
    }
}

fn canonical_or_absolute(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let mut suffix = Vec::new();
    let mut current = absolute.as_path();
    while let Some(parent) = current.parent() {
        if let Ok(mut base) = fs::canonicalize(parent) {
            for part in suffix.iter().rev() {
                base.push(part);
            }
            return base;
        }
        if let Some(name) = current.file_name() {
            suffix.push(name.to_os_string());
        }
        current = parent;
    }
    lexical_absolute(&absolute)
}

fn lexical_absolute(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            _ => out.push(component.as_os_str()),
        }
    }
    out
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
    let wrapper_dir = canonical_or_absolute(&flash_home.join("bin"));
    let current_exe = std::env::current_exe()
        .ok()
        .and_then(|path| fs::canonicalize(path).ok());
    if let Some(valid) = validate_saved_real_git(flash_home, &wrapper_dir, current_exe.as_deref()) {
        return Ok(valid);
    }

    let path_env = env::var_os("PATH").context("PATH is not set")?;
    for dir in env::split_paths(&path_env) {
        if !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join("git");
        if let Some(valid) = validate_real_git(&candidate, &wrapper_dir, current_exe.as_deref()) {
            return Ok(valid);
        }
    }
    bail!("real Git not found on PATH; install Git and retry `flash setup`")
}

fn validate_real_git(
    candidate: &Path,
    wrapper_dir: &Path,
    current_exe: Option<&Path>,
) -> Option<PathBuf> {
    let canonical = locate_real_git(candidate, wrapper_dir, current_exe)?;
    probe_is_git(&canonical).then_some(canonical)
}

/// How long `git --version` may take before the candidate is treated as unusable.
const GIT_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// Remembers that the saved executable already answered `git --version`.
const REAL_GIT_STAMP: &str = "real-git.verified";

/// The saved record, checked structurally and by asking the executable what it
/// is. A passing answer is remembered against the executable's size and
/// modification time, so the wrapper does not start a second Git process for
/// every command; replacing or upgrading the executable asks again.
fn validate_saved_real_git(
    flash_home: &Path,
    wrapper_dir: &Path,
    current_exe: Option<&Path>,
) -> Option<PathBuf> {
    let bytes = fs::read(flash_home.join("real-git")).ok()?;
    let trimmed = trim_newline(&bytes);
    if trimmed.is_empty() {
        return None;
    }
    let path = path_from_bytes(trimmed).ok()?;
    let canonical = locate_real_git(&path, wrapper_dir, current_exe)?;
    let stamp = executable_stamp(&canonical);
    let stamp_file = flash_home.join(REAL_GIT_STAMP);
    if stamp
        .as_ref()
        .is_some_and(|stamp| fs::read(&stamp_file).ok().as_ref() == Some(stamp))
    {
        return Some(canonical);
    }
    if !probe_is_git(&canonical) {
        return None;
    }
    if let Some(stamp) = stamp {
        // Best effort: without the stamp the next command simply asks again.
        let _ = write_private_atomic(&stamp_file, &stamp);
    }
    Some(canonical)
}

fn executable_stamp(path: &Path) -> Option<Vec<u8>> {
    let metadata = fs::metadata(path).ok()?;
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    let mut stamp = path_bytes(path);
    stamp.extend_from_slice(format!("\n{} {}\n", modified.as_nanos(), metadata.len()).as_bytes());
    Some(stamp)
}

/// Whether `path --version` answers like Git, within [`GIT_PROBE_TIMEOUT`].
fn probe_is_git(path: &Path) -> bool {
    probe_is_git_within(path, GIT_PROBE_TIMEOUT)
}

fn probe_is_git_within(path: &Path, timeout: Duration) -> bool {
    let Ok(mut child) = Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return false;
                }
                let mut out = Vec::new();
                if let Some(stdout) = child.stdout.take() {
                    let _ = stdout.take(256).read_to_end(&mut out);
                }
                return out.starts_with(b"git version ");
            }
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(1));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

fn locate_real_git(
    candidate: &Path,
    wrapper_dir: &Path,
    current_exe: Option<&Path>,
) -> Option<PathBuf> {
    if !candidate.is_absolute() || candidate.starts_with(wrapper_dir) {
        return None;
    }
    let parent = candidate.parent()?;
    let filename = candidate.file_name()?;
    let canonical_parent = fs::canonicalize(parent).ok()?;
    let candidate_without_final_symlink = canonical_parent.join(filename);
    let canonical_wrapper_dir = match fs::canonicalize(wrapper_dir) {
        Ok(path) => path,
        Err(_) => wrapper_dir.to_path_buf(),
    };
    if candidate_without_final_symlink.starts_with(&canonical_wrapper_dir) {
        return None;
    }
    let canonical = fs::canonicalize(candidate).ok()?;
    if !canonical.is_file() || !is_executable(&canonical) {
        return None;
    }
    if canonical.starts_with(wrapper_dir) {
        return None;
    }
    if current_exe.is_some_and(|exe| exe == canonical) {
        return None;
    }
    Some(canonical)
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    fs::metadata(path)
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    fs::metadata(path)
        .map(|metadata| metadata.is_file())
        .unwrap_or(false)
}

/// Return whether the saved real-Git executable still exists and is not Flash's wrapper.
/// The daemon uses this to warn before the next guarded command has to repair the record.
pub(crate) fn saved_real_git_is_usable(flash_home: &Path) -> bool {
    let Ok(executable) = env::current_exe() else {
        return false;
    };
    let wrapper_dir = canonical_or_absolute(&flash_home.join("bin"));
    validate_saved_real_git(flash_home, &wrapper_dir, Some(&executable)).is_some()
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
    write_private_atomic(&marker, contents.as_bytes())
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
    write_private_atomic(&marker, b"disabled\n")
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
pub(crate) fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    Ok(PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

#[cfg(not(unix))]
pub(crate) fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    String::from_utf8(bytes.to_vec())
        .map(PathBuf::from)
        .map_err(|_| anyhow::anyhow!("path is not valid UTF-8"))
}

/// Mark a project as needing an immediate watcher reconciliation.
pub fn write_activation(vault_root: &Path, request_ms: u64) -> Result<()> {
    let path = vault_root.join("ACTIVATION");
    write_private_atomic(&path, format!("{request_ms}\n").as_bytes())
}

/// Whether the daemon has an outstanding activation request for a project.
pub fn activation_requested(vault_root: &Path) -> bool {
    vault_root.join("ACTIVATION").is_file()
}

/// Remove an activation request, ignoring a missing file.
pub fn clear_activation(vault_root: &Path) -> Result<()> {
    let path = vault_root.join("ACTIVATION");
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("remove {}", path.display())),
    }
}

/// Write the daemon heartbeat used by `flash on` to check service readiness.
pub fn write_daemon_heartbeat(flash_home: &Path) -> Result<()> {
    flash_engine::platform::create_private_dir_all(flash_home)
        .with_context(|| format!("create {}", flash_home.display()))?;
    let path = flash_home.join("DAEMON");
    // `backfill=1` tells `flash on` that this service finishes a first
    // snapshot; an older one still running would leave it unfinished.
    let contents = format!(
        "pid={}\nupdated_ms={}\nbackfill=1\n",
        std::process::id(),
        current_ms()
    );
    write_private_unsynced(&path, contents.as_bytes())
}

/// Whether the daemon heartbeat is recent enough to trust.
pub fn daemon_is_fresh(flash_home: &Path, now_ms: u64, max_age_ms: u64) -> bool {
    let contents = match fs::read_to_string(flash_home.join("DAEMON")) {
        Ok(contents) => contents,
        Err(_) => return false,
    };
    let Some(updated_ms) = contents.lines().find_map(|line| {
        line.strip_prefix("updated_ms=")
            .and_then(|value| value.parse::<u64>().ok())
    }) else {
        return false;
    };
    now_ms.saturating_sub(updated_ms) <= max_age_ms
}

/// Whether the running daemon is one that finishes a source-only snapshot.
pub(crate) fn daemon_backfills(flash_home: &Path) -> bool {
    fs::read_to_string(flash_home.join("DAEMON"))
        .is_ok_and(|contents| contents.lines().any(|line| line == "backfill=1"))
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
    write_private_atomic(&path, &path_bytes(workspace))?;
    crate::identity::record(vault_root, workspace)
}

/// Remove a stale workspace enrollment marker before creating a fresh baseline.
pub fn clear_workspace(vault_root: &Path) -> Result<()> {
    let path = vault_root.join("WORKSPACE");
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("remove {}", path.display())),
    }
}

/// Replace a rebuildable liveness marker without durability barriers.
/// A crash may leave either the old or new value; readers treat both as stale.
pub(crate) fn write_private_unsynced(path: &Path, contents: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .context("metadata path has no parent directory")?;
    flash_engine::platform::create_private_dir_all(parent)
        .with_context(|| format!("create {}", parent.display()))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("metadata");
    let sequence = NEXT_METADATA_TEMP.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(".{name}-{}-{sequence}", std::process::id()));
    let mut file = flash_engine::platform::create_temp_file(&temp)
        .with_context(|| format!("create {}", temp.display()))?;
    let written = file.write_all(contents);
    drop(file);
    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(error).with_context(|| format!("write {}", temp.display()));
    }
    fs::rename(&temp, path).with_context(|| format!("replace {}", path.display()))
}

pub(crate) fn write_private_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .context("metadata path has no parent directory")?;
    flash_engine::platform::create_private_dir_all(parent)
        .with_context(|| format!("create {}", parent.display()))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("metadata");
    let sequence = NEXT_METADATA_TEMP.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(".{name}-{}-{sequence}", std::process::id()));
    let mut file = flash_engine::platform::create_temp_file(&temp)
        .with_context(|| format!("create {}", temp.display()))?;
    let written = file
        .write_all(contents)
        .and_then(|()| flash_engine::platform::sync_file(&file));
    drop(file);
    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(error).with_context(|| format!("write {}", temp.display()));
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error).with_context(|| format!("replace {}", path.display()));
    }
    flash_engine::platform::sync_dir(parent)
        .with_context(|| format!("sync {}", parent.display()))?;
    Ok(())
}

/// Enrolled projects plus per-project metadata errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrolledProjects {
    pub projects: Vec<EnrolledProject>,
    pub errors: Vec<String>,
}

/// List enrolled projects and keep going when one vault has broken metadata.
pub fn enrolled_projects_report(flash_home: &Path) -> Result<EnrolledProjects> {
    let projects_dir = flash_home.join("projects");
    let entries = match fs::read_dir(&projects_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(EnrolledProjects {
                projects: Vec::new(),
                errors: Vec::new(),
            });
        }
        Err(error) => {
            return Err(error).with_context(|| format!("read {}", projects_dir.display()));
        }
    };
    let mut enrolled = Vec::new();
    let mut errors = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                errors.push(format!("read {}: {error}", projects_dir.display()));
                continue;
            }
        };
        let vault_root = entry.path();
        if !vault_root.is_dir() {
            continue;
        }
        let workspace_file = vault_root.join("WORKSPACE");
        let bytes = match fs::read(&workspace_file) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                errors.push(format!("read {}: {error}", workspace_file.display()));
                continue;
            }
        };
        if bytes.is_empty() {
            continue;
        }
        match path_from_bytes(&bytes) {
            Ok(workspace) => enrolled.push(EnrolledProject {
                vault_root,
                workspace,
            }),
            Err(error) => errors.push(format!(
                "decode workspace path in {}: {error}",
                workspace_file.display()
            )),
        }
    }
    enrolled.sort_by(|left, right| left.vault_root.cmp(&right.vault_root));
    Ok(EnrolledProjects {
        projects: enrolled,
        errors,
    })
}

/// List enrolled projects from `FLASH_HOME/projects`.
pub fn enrolled_projects(flash_home: &Path) -> Result<Vec<EnrolledProject>> {
    let report = enrolled_projects_report(flash_home)?;
    if let Some(error) = report.errors.into_iter().next() {
        bail!("{error}");
    }
    Ok(report.projects)
}

/// Exclusive ownership of the daemon lock file.
pub struct DaemonLock {
    _file: File,
}

/// Acquire the single-daemon lock for a Flash home.
pub fn acquire_daemon_lock(flash_home: &Path) -> Result<DaemonLock> {
    flash_engine::platform::create_private_dir_all(flash_home)
        .with_context(|| format!("create {}", flash_home.display()))?;
    let path = flash_home.join("DAEMON_LOCK");
    let file = flash_engine::platform::open_private_file(&path)
        .with_context(|| format!("open {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(DaemonLock { _file: file }),
        Err(fs::TryLockError::WouldBlock) => bail!(
            "another flash daemon is already running for {}",
            flash_home.display()
        ),
        Err(fs::TryLockError::Error(error)) => {
            Err(error).with_context(|| format!("lock {}", path.display()))
        }
    }
}

/// Directories the timeline skips that can also hold hand-written files.
const BUILD_DIRECTORIES: [&str; 3] = ["build", "dist", "target"];

/// Files the timeline keeps even inside a skipped directory: everything Git
/// tracks, and untracked files in build directories that Git does not ignore.
pub fn timeline_keep_files(flash_home: &Path, workspace: &Path) -> Result<Vec<PathBuf>> {
    let real_git = find_real_git(flash_home)?;
    let mut files = ls_files(&real_git, workspace, &[])?;
    let mut untracked = vec![
        "--others".to_string(),
        "--exclude-standard".to_string(),
        "--".to_string(),
    ];
    untracked.extend(BUILD_DIRECTORIES.map(|name| format!(":(glob)**/{name}/**")));
    files.extend(ls_files(&real_git, workspace, &untracked)?);
    Ok(files)
}

fn ls_files(real_git: &Path, workspace: &Path, args: &[String]) -> Result<Vec<PathBuf>> {
    flash_engine::perf::add("subprocess.git", 1);
    let output = Command::new(real_git)
        .arg("-C")
        .arg(workspace)
        // A background lookup must not start a program named in repo config.
        .args(["-c", "core.fsmonitor=false", "ls-files", "-z"])
        .args(args)
        .output()
        .context("run git ls-files")?;
    if !output.status.success() {
        bail!(
            "git ls-files failed in {}: {}",
            workspace.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        // A trailing slash names a nested repository, not a file.
        .filter(|bytes| !bytes.is_empty() && !bytes.ends_with(b"/"))
        .filter_map(|bytes| path_from_bytes(bytes).ok())
        .collect())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use tempfile::tempdir;

    fn executable(path: &Path) {
        fs::write(
            path,
            b"#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'git version test'; exit 0; fi\nexit 0\n",
        )
        .expect("write executable");
        let mut permissions = fs::metadata(path).expect("metadata").permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(path, permissions).expect("chmod");
    }

    #[test]
    fn validate_real_git_rejects_wrappers_and_relative_paths() {
        let temp = tempdir().expect("temp dir");
        let home = temp.path().join("flash-home");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).expect("create bin");
        let real = temp.path().join("real-git");
        executable(&real);
        let wrapper = bin.join("git");
        std::os::unix::fs::symlink(&real, &wrapper).expect("symlink wrapper");
        let current = fs::canonicalize(&real).expect("canonical real");
        let wrapper_dir = fs::canonicalize(&bin).expect("canonical bin");

        assert!(validate_real_git(Path::new("bin/git"), &wrapper_dir, None).is_none());
        assert!(validate_real_git(&wrapper, &wrapper_dir, None).is_none());
        assert_eq!(validate_real_git(&real, &wrapper_dir, None), Some(current));
    }

    #[test]
    fn validate_real_git_rejects_wrapper_through_symlinked_parent() {
        let temp = tempdir().expect("temp dir");
        let home = temp.path().join("flash-home");
        let bin = home.join("bin");
        fs::create_dir_all(&bin).expect("create bin");
        let real = temp.path().join("real-git");
        executable(&real);
        let wrapper = bin.join("git");
        std::os::unix::fs::symlink(&real, &wrapper).expect("symlink wrapper");
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&home, &alias).expect("symlink home");
        let aliased_wrapper = alias.join("bin").join("git");
        let wrapper_dir = fs::canonicalize(&bin).expect("canonical bin");

        assert!(
            validate_real_git(&aliased_wrapper, &wrapper_dir, None).is_none(),
            "wrapper reached through a symlinked parent must be rejected"
        );
    }

    #[test]
    fn find_real_git_uses_saved_absolute_executable() {
        let temp = tempdir().expect("temp dir");
        let home = temp.path().join("flash-home");
        fs::create_dir_all(&home).expect("create home");
        let real = temp.path().join("real-git");
        executable(&real);
        fs::write(home.join("real-git"), real.as_os_str().as_encoded_bytes())
            .expect("write saved path");
        let resolved = find_real_git(&home).expect("resolve real git");
        assert_eq!(resolved, fs::canonicalize(&real).expect("canonical real"));
    }

    #[test]
    fn vault_path_rejects_home_inside_workspace() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("repo");
        fs::create_dir_all(&workspace).expect("create workspace");
        let inside = workspace.join(".flash");
        let error = vault_path(&inside, &workspace).expect_err("inside home must fail");
        assert!(
            error.to_string().contains("inside or around workspace"),
            "{error}"
        );
    }

    #[test]
    fn a_hanging_executable_is_not_waited_for() {
        let temp = tempdir().expect("temp dir");
        let slow = temp.path().join("git");
        fs::write(&slow, b"#!/bin/sh\nexec sleep 30\n").expect("write slow executable");
        let mut permissions = fs::metadata(&slow).expect("metadata").permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&slow, permissions).expect("chmod");
        let started = Instant::now();
        assert!(!probe_is_git_within(&slow, Duration::from_millis(300)));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_verified_real_git_is_remembered_until_the_executable_changes() {
        let temp = tempdir().expect("temp dir");
        let home = temp.path().join("home");
        fs::create_dir_all(home.join("bin")).expect("create wrapper dir");
        let real = temp.path().join("git");
        executable(&real);
        fs::write(home.join("real-git"), path_bytes(&real)).expect("write record");
        let wrapper_dir = home.join("bin");
        assert!(validate_saved_real_git(&home, &wrapper_dir, None).is_some());
        assert!(home.join(REAL_GIT_STAMP).is_file(), "no stamp written");

        // Same stamp, so the executable is not asked again.
        assert!(validate_saved_real_git(&home, &wrapper_dir, None).is_some());

        // A different executable (new size) is asked again and rejected.
        fs::write(
            &real,
            b"#!/bin/sh\n# not git, and longer than before\nexit 0\n",
        )
        .expect("replace executable");
        assert!(validate_saved_real_git(&home, &wrapper_dir, None).is_none());
    }
}
