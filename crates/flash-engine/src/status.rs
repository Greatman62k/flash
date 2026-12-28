//! Project status reporting.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::platform;
use crate::vault::fs::write_atomic_path_unsynced;
use crate::vault::{Vault, quota};
use crate::watch::WatcherStatus;

/// Health summary for one project vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectStatus {
    pub protected: bool,
    pub reason: Option<String>,
    pub last_snapshot_ms: Option<u64>,
    pub last_check_age_ms: u64,
    pub capture_lag_ms: Option<u64>,
    pub pending: bool,
    pub last_capture_ms: Option<u64>,
    pub last_reconcile_ms: Option<u64>,
    pub degraded: bool,
    pub event_error: Option<String>,
    pub save_error: Option<String>,
    pub watch_error: Option<String>,
    pub tracked_files_error: Option<String>,
    pub status_error: Option<String>,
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
    let health = watcher_health(watcher.as_ref(), now_ms, max_watcher_age_ms);
    let disk_bytes = cached_directory_size(vault, now_ms)?;
    let (protected, reason) = if low_disk {
        (
            false,
            Some(format!(
                "low disk space: {} MiB free",
                free_bytes / (1024 * 1024)
            )),
        )
    } else if let Some(problem) = quota::problem_for_status(vault, disk_bytes) {
        // A checkpoint is refused, so guarded commands are blocked: not protected.
        (false, Some(problem))
    } else {
        (health.protected, health.reason)
    };
    Ok(ProjectStatus {
        protected,
        reason,
        last_snapshot_ms,
        last_check_age_ms: health.last_check_age_ms,
        capture_lag_ms: health.capture_lag_ms,
        pending: health.pending,
        last_capture_ms: health.last_capture_ms,
        last_reconcile_ms: health.last_reconcile_ms,
        degraded: health.degraded,
        event_error: health.event_error,
        save_error: health.save_error,
        watch_error: health.watch_error,
        tracked_files_error: health.tracked_files_error,
        status_error: health.status_error,
        disk_bytes,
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

struct WatcherHealth {
    protected: bool,
    reason: Option<String>,
    last_check_age_ms: u64,
    capture_lag_ms: Option<u64>,
    pending: bool,
    last_capture_ms: Option<u64>,
    last_reconcile_ms: Option<u64>,
    degraded: bool,
    event_error: Option<String>,
    save_error: Option<String>,
    watch_error: Option<String>,
    tracked_files_error: Option<String>,
    status_error: Option<String>,
}

fn watcher_health(
    watcher: Option<&WatcherStatus>,
    now_ms: u64,
    max_watcher_age_ms: u64,
) -> WatcherHealth {
    let Some(status) = watcher else {
        return WatcherHealth {
            protected: false,
            reason: Some("watcher is not running".to_string()),
            last_check_age_ms: 0,
            capture_lag_ms: None,
            pending: false,
            last_capture_ms: None,
            last_reconcile_ms: None,
            degraded: false,
            event_error: None,
            save_error: None,
            watch_error: None,
            tracked_files_error: None,
            status_error: None,
        };
    };
    let last_check_age_ms = now_ms.saturating_sub(status.last_check_ms);
    let capture_lag_ms = if status.pending {
        status
            .oldest_pending_ms
            .map(|oldest| now_ms.saturating_sub(oldest))
    } else {
        None
    };
    let health = WatcherHealth {
        protected: true,
        reason: None,
        last_check_age_ms,
        capture_lag_ms,
        pending: status.pending,
        last_capture_ms: status.last_capture_ms,
        last_reconcile_ms: status.last_reconcile_ms,
        degraded: status.degraded,
        event_error: status.event_error.clone(),
        save_error: status.error.clone(),
        watch_error: status.watch_error.clone(),
        tracked_files_error: status.tracked_files_error.clone(),
        status_error: status.status_error.clone(),
    };
    if !status.is_fresh(now_ms, max_watcher_age_ms) {
        return WatcherHealth {
            protected: false,
            reason: Some("watcher is stopped or behind".to_string()),
            ..health
        };
    }
    if status.degraded || status.reconciling || status.event_error.is_some() {
        let error = status
            .event_error
            .as_deref()
            .unwrap_or("event delivery interrupted");
        let mut reason = if status.reconciling {
            format!("watcher degraded and reconciling: {error}")
        } else {
            format!("watcher degraded: {error}")
        };
        if let Some(save_error) = &status.error {
            reason.push_str(&format!("; last save error: {save_error}"));
        }
        return WatcherHealth {
            protected: false,
            reason: Some(reason),
            ..health
        };
    }
    if let Some(error) = &status.error {
        return WatcherHealth {
            protected: false,
            reason: Some(format!("watcher error: {error}")),
            ..health
        };
    }
    if let Some(error) = &status.watch_error {
        return WatcherHealth {
            protected: false,
            reason: Some(format!("watch limits: {error}")),
            ..health
        };
    }
    if let Some(error) = &status.tracked_files_error {
        return WatcherHealth {
            protected: false,
            reason: Some(format!("tracked files error: {error}")),
            ..health
        };
    }
    if let Some(error) = &status.status_error {
        return WatcherHealth {
            protected: false,
            reason: Some(format!("watcher status error: {error}")),
            ..health
        };
    }
    if status.pending
        || status
            .last_event_ms
            .zip(status.last_reconcile_ms)
            .is_some_and(|(event_ms, reconcile_ms)| event_ms > reconcile_ms)
    {
        return WatcherHealth {
            protected: false,
            reason: Some("watcher is behind: changes are pending".to_string()),
            ..health
        };
    }
    if status.last_reconcile_ms.is_none() || status.last_capture_ms.is_none() {
        return WatcherHealth {
            protected: false,
            reason: Some("watcher has not completed a reconciliation".to_string()),
            ..health
        };
    }
    health
}

const DISK_SIZE_CACHE_MS: u64 = 5_000;

fn cached_directory_size(vault: &Vault, now_ms: u64) -> Result<u64> {
    let cache_path = vault.root().join("SIZE_CACHE");
    if let Ok(contents) = fs::read_to_string(&cache_path) {
        let mut updated = None;
        let mut bytes = None;
        for line in contents.lines() {
            if let Some(value) = line.strip_prefix("updated_ms=") {
                updated = value.parse::<u64>().ok();
            } else if let Some(value) = line.strip_prefix("disk_bytes=") {
                bytes = value.parse::<u64>().ok();
            }
        }
        if let (Some(updated), Some(bytes)) = (updated, bytes)
            && now_ms.saturating_sub(updated) <= DISK_SIZE_CACHE_MS
        {
            return Ok(bytes);
        }
    }
    let bytes = directory_size(vault.root())?;
    let contents = format!("updated_ms={now_ms}\ndisk_bytes={bytes}\n");
    let _ = write_atomic_path_unsynced(&cache_path, contents.as_bytes());
    Ok(bytes)
}

pub(crate) fn directory_size(path: &Path) -> Result<u64> {
    let _perf_fn = crate::perf::span("status.directory_size");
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
