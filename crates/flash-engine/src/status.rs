//! Project status reporting.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::platform;
use crate::vault::Vault;
use crate::watch::WatcherStatus;

/// Health summary for one project vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectStatus {
    pub protected: bool,
    pub reason: Option<String>,
    pub last_snapshot_ms: Option<u64>,
    pub lag_ms: u64,
    pub disk_bytes: u64,
    pub free_bytes: u64,
    pub low_disk: bool,
    pub skipped_files: Vec<PathBuf>,
}

/// Build a status summary without reporting protected when the watcher is stale.
pub fn project_status(
    vault: &Vault,
    now_ms: u64,
    max_watcher_age_ms: u64,
) -> Result<ProjectStatus> {
    let last_snapshot_ms = last_snapshot_ms(vault)?;
    let watcher = WatcherStatus::read(vault.root())?;
    let free_bytes = available_bytes(vault.root())?;
    let low_disk = free_bytes < platform::FREE_SPACE_FLOOR;
    let skipped_files = watcher
        .as_ref()
        .map(|status| status.skipped_files.clone())
        .unwrap_or_default();
    let (protected, reason, lag_ms) = watcher_health(watcher.as_ref(), now_ms, max_watcher_age_ms);
    let (protected, reason) = if low_disk {
        (
            false,
            Some(format!(
                "low disk space: {} MiB free",
                free_bytes / (1024 * 1024)
            )),
        )
    } else {
        (protected, reason)
    };
    Ok(ProjectStatus {
        protected,
        reason,
        last_snapshot_ms,
        lag_ms,
        disk_bytes: directory_size(vault.root())?,
        free_bytes,
        low_disk,
        skipped_files,
    })
}

fn last_snapshot_ms(vault: &Vault) -> Result<Option<u64>> {
    match vault.read_head()? {
        Some(id) => Ok(Some(vault.read_snapshot(id)?.time_ms)),
        None => Ok(None),
    }
}

fn available_bytes(path: &Path) -> Result<u64> {
    platform::available_bytes(path).map_err(|error| Error::Io {
        action: "check free space at",
        path: path.to_path_buf(),
        source: error,
    })
}

fn watcher_health(
    watcher: Option<&WatcherStatus>,
    now_ms: u64,
    max_watcher_age_ms: u64,
) -> (bool, Option<String>, u64) {
    let Some(status) = watcher else {
        return (false, Some("watcher is not running".to_string()), 0);
    };
    let lag_ms = now_ms.saturating_sub(status.last_check_ms);
    if !status.is_fresh(now_ms, max_watcher_age_ms) {
        return (
            false,
            Some("watcher is stopped or behind".to_string()),
            lag_ms,
        );
    }
    if let Some(error) = &status.error {
        return (false, Some(format!("watcher error: {error}")), lag_ms);
    }
    if let Some(error) = &status.watch_error {
        return (false, Some(format!("watch limits: {error}")), lag_ms);
    }
    (true, None, lag_ms)
}

fn directory_size(path: &Path) -> Result<u64> {
    let mut total: u64 = 0;
    let entries = fs::read_dir(path).map_err(|error| Error::Io {
        action: "read",
        path: path.to_path_buf(),
        source: error,
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| Error::Io {
            action: "read directory entry",
            path: path.to_path_buf(),
            source: error,
        })?;
        let entry_path = entry.path();
        let metadata = fs::symlink_metadata(&entry_path).map_err(|error| Error::Io {
            action: "stat",
            path: entry_path.clone(),
            source: error,
        })?;
        if metadata.is_dir() {
            total = total.saturating_add(directory_size(&entry_path)?);
        } else if metadata.is_file() {
            total = total.saturating_add(metadata.len());
        }
    }
    Ok(total)
}
