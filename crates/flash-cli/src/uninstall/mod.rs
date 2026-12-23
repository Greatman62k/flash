//! Removing Flash's installed integration without touching project files.
//!
//! Default uninstall stops and removes the background service, removes the
//! shell hooks, Git wrapper, run shims, env file, real-git record and home
//! registration. Snapshots and history stay in the Flash home. `--purge`
//! deletes only Flash's own entries there (never following symlinks) after the
//! caller has confirmed.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};

use crate::service;
use crate::setup;
use crate::trust;

mod binary;
mod purge;
pub use binary::{BinaryOutcome, remove as remove_binary};
pub use purge::purge_has_data;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Progress reporting for the CLI's inline UI.
pub trait Progress {
    fn step<T>(&mut self, label: &str, action: impl FnOnce() -> Result<T>) -> Result<T>;
    fn long_step<T>(&mut self, label: &str, action: impl FnOnce() -> Result<T>) -> Result<T>;
}

/// No output; used by tests and callers that only need the result.
pub struct NoProgress;

impl Progress for NoProgress {
    fn step<T>(&mut self, _label: &str, action: impl FnOnce() -> Result<T>) -> Result<T> {
        action()
    }

    fn long_step<T>(&mut self, _label: &str, action: impl FnOnce() -> Result<T>) -> Result<T> {
        action()
    }
}

/// Paths uninstall needs. `shell_files` is built from the user's home, not
/// from the Flash home.
pub struct UninstallPaths {
    pub flash_home: PathBuf,
    pub user_home: PathBuf,
    pub shell_files: Vec<PathBuf>,
    pub current_exe: PathBuf,
}

/// What uninstall removed, for the CLI to report.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct UninstallReport {
    pub service: Option<PathBuf>,
    pub shell_files: Vec<PathBuf>,
    pub wrappers: Vec<PathBuf>,
    pub agent_hooks: Vec<PathBuf>,
    pub registration: Vec<PathBuf>,
    pub purged: Vec<PathBuf>,
    pub home_removed: bool,
    pub home_leftover: bool,
    pub daemon_running: bool,
}

/// Check everything that could make uninstall refuse before changing anything.
pub fn preflight(
    paths: &UninstallPaths,
    trust_dir: Option<&Path>,
    system_home: bool,
) -> Result<()> {
    check_shell_files(&paths.shell_files)?;
    check_wrappers(paths)?;
    crate::agent_hooks::preflight_remove(&paths.user_home)?;
    trust::check_unregister_home(trust_dir, &paths.flash_home)?;
    if system_home {
        trust::check_unregister_system_home(&paths.flash_home)?;
    }
    Ok(())
}

/// Remove the integration, and Flash's data when `purge` is true.
pub fn apply(
    paths: &UninstallPaths,
    trust_dir: Option<&Path>,
    system_home: bool,
    purge: bool,
    progress: &mut impl Progress,
) -> Result<UninstallReport> {
    let home = &paths.flash_home;
    if purge && daemon_locked(home) && service::installed_path()?.is_none() {
        bail!(
            "a flash daemon is still running for {}; stop it, then run `flash uninstall --purge`",
            home.display()
        );
    }
    let service_path =
        progress.long_step("Removing background service", || service::uninstall(home))?;
    let daemon_running = daemon_locked(home);
    if purge && daemon_running {
        bail!(
            "a flash daemon is still running for {}; stop it, then run `flash uninstall --purge`",
            home.display()
        );
    }
    let mut report = UninstallReport {
        service: service_path,
        daemon_running,
        ..Default::default()
    };
    progress.long_step("Removing shell hooks", || {
        remove_shell_hooks(&paths.shell_files, &mut report)
    })?;
    progress.long_step("Removing Git wrapper and run shims", || {
        remove_installed_files(paths, &mut report)
    })?;
    progress.long_step("Removing agent hooks", || {
        report
            .agent_hooks
            .extend(crate::agent_hooks::remove_all(&paths.user_home)?);
        Ok(())
    })?;
    progress.long_step("Removing Flash home registration", || {
        report
            .registration
            .extend(trust::unregister_home(trust_dir, home)?);
        if system_home {
            report
                .registration
                .extend(trust::unregister_system_home(home)?);
        }
        Ok(())
    })?;
    if purge {
        progress.long_step("Deleting Flash snapshots and history", || {
            purge::purge_home(home, &mut report)
        })?;
    }
    Ok(report)
}

fn remove_installed_files(paths: &UninstallPaths, report: &mut UninstallReport) -> Result<()> {
    remove_wrappers(paths, report)?;
    let home = &paths.flash_home;
    for name in [
        "env.sh",
        "real-git",
        "real-git.verified",
        "SERVICE_SKIPPED",
        "SYSTEM_WRAPPER",
        "SHELL_HOOKS",
    ] {
        let path = home.join(name);
        if remove_file_if_exists(&path)? {
            report.wrappers.push(path);
        }
    }
    remove_empty_dirs(&[home.join("bin"), home.join("run-bin")]);
    Ok(())
}

/// Remove `/usr/local/bin/git` only when it is a Flash wrapper symlink.
pub fn remove_system_wrapper(system_bin_dir: &Path, current_exe: &Path) -> Result<Option<PathBuf>> {
    let wrapper = system_bin_dir.join("git");
    match fs::symlink_metadata(&wrapper) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            if !points_to_flash(&wrapper, current_exe)? {
                let target = fs::read_link(&wrapper).unwrap_or_default();
                bail!(
                    "system wrapper {} points to {}, not the Flash binary; refusing to remove it",
                    wrapper.display(),
                    target.display()
                );
            }
            fs::remove_file(&wrapper).with_context(|| format!("remove {}", wrapper.display()))?;
            Ok(Some(wrapper))
        }
        Ok(_) => bail!(
            "{} is not a Flash wrapper; refusing to remove it",
            wrapper.display()
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("stat {}", wrapper.display())),
    }
}

fn daemon_locked(flash_home: &Path) -> bool {
    let path = flash_home.join("DAEMON_LOCK");
    let Ok(file) = OpenOptions::new().read(true).write(true).open(&path) else {
        return false;
    };
    matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock))
}

fn wrapper_paths(home: &Path) -> [PathBuf; 3] {
    [
        home.join("bin/git"),
        home.join("run-bin/rm"),
        home.join("run-bin/mv"),
    ]
}

fn check_wrappers(paths: &UninstallPaths) -> Result<()> {
    for wrapper in wrapper_paths(&paths.flash_home) {
        match fs::symlink_metadata(&wrapper) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                if !points_to_flash(&wrapper, &paths.current_exe)? {
                    let target = fs::read_link(&wrapper).unwrap_or_default();
                    bail!(
                        "{} points to {}, not the Flash binary; move it aside before uninstalling",
                        wrapper.display(),
                        target.display()
                    );
                }
            }
            Ok(_) => bail!(
                "{} is not a Flash wrapper; move it aside before uninstalling",
                wrapper.display()
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).with_context(|| format!("stat {}", wrapper.display())),
        }
    }
    Ok(())
}

fn remove_wrappers(paths: &UninstallPaths, report: &mut UninstallReport) -> Result<()> {
    for wrapper in wrapper_paths(&paths.flash_home) {
        if remove_file_if_exists(&wrapper)? {
            report.wrappers.push(wrapper);
        }
    }
    Ok(())
}

fn points_to_flash(wrapper: &Path, current_exe: &Path) -> Result<bool> {
    let target =
        fs::read_link(wrapper).with_context(|| format!("read wrapper {}", wrapper.display()))?;
    let resolved = setup::resolve_link_target(wrapper, target);
    if let (Ok(current), Ok(actual)) = (fs::canonicalize(current_exe), fs::canonicalize(&resolved))
        && current == actual
    {
        return Ok(true);
    }
    Ok(resolved.file_name() == Some(OsStr::new("flash")))
}

fn check_shell_files(files: &[PathBuf]) -> Result<()> {
    for file in files {
        let existing = match fs::read(file) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error).with_context(|| format!("read {}", file.display())),
        };
        strip_managed_block(&existing)
            .with_context(|| format!("check Flash hook in {}", file.display()))?;
    }
    Ok(())
}

fn remove_shell_hooks(files: &[PathBuf], report: &mut UninstallReport) -> Result<()> {
    for file in files {
        let existing = match fs::read(file) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error).with_context(|| format!("read {}", file.display())),
        };
        let Some(updated) = strip_managed_block(&existing)
            .with_context(|| format!("check Flash hook in {}", file.display()))?
        else {
            continue;
        };
        write_shell_file(file, &updated)?;
        report.shell_files.push(file.clone());
    }
    Ok(())
}

fn strip_managed_block(existing: &[u8]) -> Result<Option<Vec<u8>>> {
    let Some((start, end)) = setup::find_block(existing)? else {
        return Ok(None);
    };
    let end = if existing.get(end) == Some(&b'\n') {
        end + 1
    } else {
        end
    };
    let mut out = Vec::with_capacity(existing.len().saturating_sub(end - start));
    out.extend_from_slice(&existing[..start]);
    out.extend_from_slice(&existing[end..]);
    Ok(Some(out))
}

fn write_shell_file(file: &Path, contents: &[u8]) -> Result<()> {
    let metadata =
        fs::symlink_metadata(file).with_context(|| format!("stat {}", file.display()))?;
    if metadata.file_type().is_symlink() {
        fs::write(file, contents).with_context(|| format!("write {}", file.display()))?;
        return Ok(());
    }
    let parent = file
        .parent()
        .context("shell file has no parent directory")?;
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("shellfile");
    let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(
        ".{name}.flash-uninstall.{}.{sequence}",
        std::process::id()
    ));
    let written = (|| -> Result<()> {
        let mut out = flash_engine::platform::create_temp_file(&temp)
            .with_context(|| format!("create {}", temp.display()))?;
        out.write_all(contents)
            .with_context(|| format!("write {}", temp.display()))?;
        flash_engine::platform::sync_file(&out)
            .with_context(|| format!("sync {}", temp.display()))?;
        drop(out);
        fs::set_permissions(&temp, metadata.permissions())
            .with_context(|| format!("set permissions on {}", temp.display()))?;
        fs::rename(&temp, file).with_context(|| format!("replace {}", file.display()))?;
        flash_engine::platform::sync_dir(parent)
            .with_context(|| format!("sync {}", parent.display()))?;
        Ok(())
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}

fn remove_file_if_exists(path: &Path) -> Result<bool> {
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error).with_context(|| format!("remove {}", path.display())),
    }
}

pub(super) fn remove_empty_dirs(dirs: &[PathBuf]) {
    for dir in dirs {
        let _ = fs::remove_dir(dir);
    }
}
