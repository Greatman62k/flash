use std::ffi::OsString;
use std::time::Duration;

use crate::workspace::TrackedList;

/// Timeline watcher settings.
#[derive(Debug, Clone)]
pub struct WatchConfig {
    pub debounce: Duration,
    pub max_delay: Duration,
    /// The longest wait between full scans.
    pub rescan_interval: Duration,
    /// The shortest. In between, the wait is in proportion to what the last
    /// full scan took, so that small projects are scanned often and large
    /// ones are not scanned all the time.
    pub rescan_min_interval: Duration,
    pub fallback_scan_interval: Duration,
    pub heartbeat_interval: Duration,
    pub skip_directories: Vec<OsString>,
    /// Files kept even inside a skipped directory: those Git tracks, plus
    /// any others the caller wants saved.
    pub tracked_files: TrackedList,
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
            rescan_min_interval: Duration::from_secs(30),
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
            tracked_files: TrackedList::default(),
            tracked_files_error: None,
            max_timeline_bytes: u64::MAX,
        }
    }
}
