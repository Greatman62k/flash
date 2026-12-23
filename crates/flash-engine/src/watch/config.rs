use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

/// Timeline watcher settings.
#[derive(Debug, Clone)]
pub struct WatchConfig {
    pub debounce: Duration,
    pub max_delay: Duration,
    pub rescan_interval: Duration,
    pub fallback_scan_interval: Duration,
    pub heartbeat_interval: Duration,
    pub skip_directories: Vec<OsString>,
    /// Files kept even inside a skipped directory: those Git tracks, plus
    /// any others the caller wants saved.
    pub tracked_files: Vec<PathBuf>,
    pub tracked_files_error: Option<String>,
    /// Regular files larger than this many bytes are left out of timeline
    /// snapshots. `u64::MAX` (the default) keeps every regular file.
    pub max_timeline_bytes: u64,
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            debounce: Duration::from_millis(500),
            max_delay: Duration::from_secs(5),
            rescan_interval: Duration::from_secs(10 * 60),
            fallback_scan_interval: Duration::from_secs(5),
            heartbeat_interval: Duration::from_secs(1),
            skip_directories: [
                "node_modules",
                "target",
                "dist",
                "build",
                ".next",
                ".venv",
                "__pycache__",
            ]
            .into_iter()
            .map(OsString::from)
            .collect(),
            tracked_files: Vec::new(),
            tracked_files_error: None,
            max_timeline_bytes: u64::MAX,
        }
    }
}
