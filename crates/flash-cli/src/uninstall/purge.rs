use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};

use super::{UninstallReport, remove_empty_dirs};

const PURGE_FILES: &[&str] = &[
    "env.sh",
    "env.fish",
    "real-git",
    "real-git.verified",
    "SERVICE_SKIPPED",
    "SYSTEM_WRAPPER",
    "SHELL_HOOKS",
    "AGENT_HOOKS",
    "events.log",
    "events.seen",
    "agents",
    "DAEMON",
    "DAEMON_LOCK",
];
const DATA_ENTRIES: &[&str] = &[
    "projects",
    "home-files",
    "outside-files",
    "enrolled",
    "events.log",
    "DAEMON",
    "DAEMON_LOCK",
];

/// Whether `--purge` would delete any snapshot or history.
pub fn purge_has_data(flash_home: &Path) -> bool {
    DATA_ENTRIES
        .iter()
        .any(|name| fs::symlink_metadata(flash_home.join(name)).is_ok())
}

pub(super) fn purge_home(home: &Path, report: &mut UninstallReport) -> Result<()> {
    for name in PURGE_FILES {
        let path = home.join(name);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error).with_context(|| format!("stat {}", path.display())),
        };
        if metadata.file_type().is_dir() && !metadata.file_type().is_symlink() {
            bail!(
                "{} is a directory, not a Flash file; refusing to delete it",
                path.display()
            );
        }
        fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
        report.purged.push(path);
    }
    purge_projects(home, report)?;
    purge_home_files(home, report)?;
    purge_enrolled(home, report)?;
    crate::enrolled_marks::forget(home)?;
    purge_terminals(home, report)?;
    remove_empty_dirs(&[home.join("bin"), home.join("run-bin")]);
    match fs::remove_dir(home) {
        Ok(()) => report.home_removed = true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
            report.home_leftover = true;
        }
        Err(error) => return Err(error).with_context(|| format!("remove {}", home.display())),
    }
    Ok(())
}

fn purge_projects(home: &Path, report: &mut UninstallReport) -> Result<()> {
    let projects = home.join("projects");
    let metadata = match fs::symlink_metadata(&projects) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(|| format!("stat {}", projects.display())),
    };
    if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
        if metadata.file_type().is_symlink() {
            fs::remove_file(&projects).with_context(|| format!("remove {}", projects.display()))?;
            report.purged.push(projects);
        }
        return Ok(());
    }
    for entry in fs::read_dir(&projects).with_context(|| format!("read {}", projects.display()))? {
        let entry = entry.with_context(|| format!("read {} entry", projects.display()))?;
        let path = entry.path();
        let metadata =
            fs::symlink_metadata(&path).with_context(|| format!("stat {}", path.display()))?;
        if metadata.file_type().is_dir()
            && !metadata.file_type().is_symlink()
            && is_vault_dir(&path)
        {
            fs::remove_dir_all(&path).with_context(|| format!("remove {}", path.display()))?;
            report.purged.push(path);
        }
    }
    match fs::remove_dir(&projects) {
        Ok(()) => report.purged.push(projects),
        Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).with_context(|| format!("remove {}", projects.display())),
    }
    Ok(())
}

/// The copies of files from outside every project: one vault per store.
fn purge_home_files(home: &Path, report: &mut UninstallReport) -> Result<()> {
    for store in crate::home_files::STORES {
        let path = home.join(store.dir());
        let real_dir = fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_dir());
        if real_dir && is_vault_dir(&path) {
            fs::remove_dir_all(&path).with_context(|| format!("remove {}", path.display()))?;
            report.purged.push(path);
        }
    }
    Ok(())
}

/// The folders agents' shells went to. Only plain files are Flash's here.
fn purge_terminals(home: &Path, report: &mut UninstallReport) -> Result<()> {
    let dir = home.join("terminals");
    if !fs::symlink_metadata(&dir).is_ok_and(|meta| meta.file_type().is_dir()) {
        return Ok(());
    }
    for entry in fs::read_dir(&dir).with_context(|| format!("read {}", dir.display()))? {
        let path = entry?.path();
        if fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file()) {
            fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
        }
    }
    if fs::remove_dir(&dir).is_ok() {
        report.purged.push(dir);
    }
    Ok(())
}

fn is_vault_dir(path: &Path) -> bool {
    ["FORMAT", "HEAD", "objects"]
        .iter()
        .any(|name| fs::symlink_metadata(path.join(name)).is_ok())
}

fn purge_enrolled(home: &Path, report: &mut UninstallReport) -> Result<()> {
    let enrolled = home.join("enrolled");
    let metadata = match fs::symlink_metadata(&enrolled) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(|| format!("stat {}", enrolled.display())),
    };
    if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
        if metadata.file_type().is_symlink() {
            fs::remove_file(&enrolled).with_context(|| format!("remove {}", enrolled.display()))?;
            report.purged.push(enrolled);
        }
        return Ok(());
    }
    for entry in fs::read_dir(&enrolled).with_context(|| format!("read {}", enrolled.display()))? {
        let entry = entry.with_context(|| format!("read {} entry", enrolled.display()))?;
        let path = entry.path();
        let name = entry.file_name();
        let is_record = name.to_str().is_some_and(|name| {
            name.len() == 64 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
        });
        if is_record && fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_file()) {
            fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
            report.purged.push(path);
        }
    }
    match fs::remove_dir(&enrolled) {
        Ok(()) => report.purged.push(enrolled),
        Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).with_context(|| format!("remove {}", enrolled.display())),
    }
    Ok(())
}
