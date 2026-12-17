//! Project status reporting.

use std::fs;
use std::path::Path;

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
}

/// Build a status summary without reporting protected when the watcher is stale.
pub fn project_status(
    vault: &Vault,
    now_ms: u64,
    max_watcher_age_ms: u64,
) -> Result<ProjectStatus> {
    let last_snapshot_ms = match vault.read_head()? {
        Some(id) => Some(vault.read_snapshot(id)?.time_ms),
        None => None,
    };
    let watcher = WatcherStatus::read(vault.root())?;
    let free_bytes = platform::available_bytes(vault.root()).map_err(|error| Error::Io {
        action: "check free space at",
        path: vault.root().to_path_buf(),
        source: error,
    })?;
    let low_disk = free_bytes < platform::FREE_SPACE_FLOOR;
    let (protected, reason, lag_ms) = match watcher {
        None => (false, Some("watcher is not running".to_string()), 0),
        Some(status) if !status.is_fresh(now_ms, max_watcher_age_ms) => (
            false,
            Some("watcher is stopped or behind".to_string()),
            now_ms.saturating_sub(status.last_check_ms),
        ),
        Some(status) if status.error.is_some() => (
            false,
            Some(format!(
                "watcher error: {}",
                status.error.as_deref().unwrap_or("unknown")
            )),
            now_ms.saturating_sub(status.last_check_ms),
        ),
        Some(status) if status.watch_error.is_some() => (
            false,
            Some(format!(
                "watch limits: {}",
                status.watch_error.as_deref().unwrap_or("unknown")
            )),
            now_ms.saturating_sub(status.last_check_ms),
        ),
        Some(status) => (true, None, now_ms.saturating_sub(status.last_check_ms)),
    };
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
    })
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
