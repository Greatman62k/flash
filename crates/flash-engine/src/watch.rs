//! Filesystem watcher and automatic timeline snapshots.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher, recommended_watcher};

use crate::checkpoint::{build_snapshot_report, commit_snapshot};
use crate::error::{Error, Result};
use crate::types::{ObjectId, SnapshotKind};
use crate::vault::Vault;
use crate::workspace::ScanPolicy;

mod config;
mod events;
mod status;
pub use config::WatchConfig;
use events::should_react;
pub use status::WatcherStatus;

/// Running watcher handle.
pub struct WatcherHandle {
    stop: Arc<AtomicBool>,
    rescan_tx: Sender<Message>,
    join: Option<JoinHandle<()>>,
    last_error: Arc<Mutex<Option<String>>>,
    watch_error: Option<String>,
}

struct WatcherContext {
    vault: Vault,
    workspace: PathBuf,
    config: WatchConfig,
    last_error: Arc<Mutex<Option<String>>>,
    sender: Sender<Message>,
    watcher: Option<RecommendedWatcher>,
    scan_only: bool,
    watch_error: Option<String>,
}

enum Message {
    Event(notify::Result<Event>),
    Rescan,
}

struct SaveOutcome {
    snapshot: Option<ObjectId>,
    skipped_files: Vec<PathBuf>,
}

impl WatcherHandle {
    /// Start watching a workspace and saving automatic snapshots.
    pub fn start(vault: &Vault, workspace: &Path, config: WatchConfig) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (watcher, watch_error) = create_watcher(workspace, tx.clone());
        let scan_only = watcher.is_none();

        let stop = Arc::new(AtomicBool::new(false));
        let last_error = Arc::new(Mutex::new(None));
        let context = WatcherContext {
            vault: vault.clone(),
            workspace: workspace.to_path_buf(),
            config,
            last_error: Arc::clone(&last_error),
            sender: tx.clone(),
            watcher,
            scan_only,
            watch_error: watch_error.clone(),
        };
        let thread_stop = Arc::clone(&stop);
        let join = thread::spawn(move || {
            run_watcher(context, rx, thread_stop);
        });

        Ok(Self {
            stop,
            rescan_tx: tx,
            join: Some(join),
            last_error,
            watch_error,
        })
    }

    /// Ask the watcher to perform a full rescan now.
    pub fn request_rescan(&self) -> Result<()> {
        self.rescan_tx
            .send(Message::Rescan)
            .map_err(|_| Error::WatcherStopped)
    }

    /// Last automatic snapshot error, if any.
    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|slot| slot.clone())
    }

    /// Watch setup error, if the watcher fell back to scanning.
    pub fn watch_error(&self) -> Option<&str> {
        self.watch_error.as_deref()
    }

    /// Stop the watcher and wait for its thread.
    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for WatcherHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

fn create_watcher(
    workspace: &Path,
    sender: Sender<Message>,
) -> (Option<RecommendedWatcher>, Option<String>) {
    let mut watcher = match recommended_watcher(move |event| {
        let _ = sender.send(Message::Event(event));
    }) {
        Ok(watcher) => watcher,
        Err(error) => return (None, Some(error.to_string())),
    };
    match watcher.watch(workspace, RecursiveMode::Recursive) {
        Ok(()) => (Some(watcher), None),
        Err(error) => (None, Some(error.to_string())),
    }
}

struct LoopState {
    vault: Vault,
    workspace: PathBuf,
    config: WatchConfig,
    last_error: Arc<Mutex<Option<String>>>,
    sender: Sender<Message>,
    watcher: Option<RecommendedWatcher>,
    scan_only: bool,
    watch_error: Option<String>,
    last_check_ms: u64,
    last_snapshot_ms: Option<u64>,
    last_capture_ms: Option<u64>,
    last_reconcile_ms: Option<u64>,
    last_skipped: Vec<PathBuf>,
    pending: bool,
    oldest_pending_ms: Option<u64>,
    last_event_ms: Option<u64>,
    first_event: Option<Instant>,
    last_event: Option<Instant>,
    last_rescan: Instant,
    last_heartbeat: Instant,
    degraded: bool,
    reconciling: bool,
    event_error: Option<String>,
    error: Option<String>,
}

impl LoopState {
    fn new(context: WatcherContext) -> Self {
        let previous = WatcherStatus::read(context.vault.root()).ok().flatten();
        let head_snapshot_ms = match context.vault.read_head() {
            Ok(Some(id)) => context
                .vault
                .read_snapshot(id)
                .ok()
                .map(|snapshot| snapshot.time_ms),
            _ => None,
        };
        let last_snapshot_ms = previous
            .as_ref()
            .and_then(|status| status.last_snapshot_ms)
            .or(head_snapshot_ms);
        let last_check_ms = previous
            .as_ref()
            .map(|status| status.last_check_ms)
            .unwrap_or(0);
        let last_capture_ms = previous.as_ref().and_then(|status| status.last_capture_ms);
        let last_reconcile_ms = previous
            .as_ref()
            .and_then(|status| status.last_reconcile_ms);
        Self {
            vault: context.vault,
            workspace: context.workspace,
            config: context.config,
            last_error: context.last_error,
            sender: context.sender,
            watcher: context.watcher,
            scan_only: context.scan_only,
            watch_error: context.watch_error,
            last_check_ms,
            last_snapshot_ms,
            last_capture_ms,
            last_reconcile_ms,
            last_skipped: Vec::new(),
            pending: false,
            oldest_pending_ms: None,
            last_event_ms: None,
            first_event: None,
            last_event: None,
            last_rescan: Instant::now(),
            last_heartbeat: Instant::now(),
            degraded: false,
            reconciling: false,
            event_error: None,
            error: None,
        }
    }

    fn save(&mut self) -> bool {
        let result = save_if_changed(&self.vault, &self.workspace, &self.config);
        let completed_ms = crate::vault::cache::now_ms();
        self.last_check_ms = completed_ms;
        let success = match result {
            Ok(outcome) => {
                self.last_capture_ms = Some(completed_ms);
                self.last_reconcile_ms = Some(completed_ms);
                if outcome.snapshot.is_some() {
                    self.last_snapshot_ms = Some(completed_ms);
                }
                self.last_skipped = outcome.skipped_files;
                self.error = None;
                true
            }
            Err(failure) => {
                self.error = Some(failure.to_string());
                false
            }
        };
        if let Ok(mut slot) = self.last_error.lock() {
            *slot = self.error.clone();
        }
        success
    }

    fn coverage_ok(&self) -> bool {
        self.watcher.is_some() && !self.scan_only && self.watch_error.is_none()
    }

    fn repair_watch_coverage(&mut self) {
        self.watcher = None;
        let (watcher, watch_error) = create_watcher(&self.workspace, self.sender.clone());
        self.scan_only = watcher.is_none();
        self.watch_error = watch_error;
        self.watcher = watcher;
    }

    fn save_and_report(&mut self) -> bool {
        let success = self.save();
        if success && self.coverage_ok() {
            self.degraded = false;
            self.event_error = None;
            self.reconciling = false;
        } else {
            self.reconciling = false;
        }
        self.write_status(crate::vault::cache::now_ms());
        success
    }

    fn write_status(&mut self, updated_ms: u64) {
        let status = WatcherStatus {
            pid: std::process::id(),
            updated_ms,
            last_check_ms: self.last_check_ms,
            last_snapshot_ms: self.last_snapshot_ms,
            last_capture_ms: self.last_capture_ms,
            last_reconcile_ms: self.last_reconcile_ms,
            pending: self.pending,
            oldest_pending_ms: self.oldest_pending_ms,
            last_event_ms: self.last_event_ms,
            degraded: self.degraded,
            reconciling: self.reconciling,
            error: self.error.clone(),
            event_error: self.event_error.clone(),
            watch_error: self.watch_error.clone(),
            skipped_files: self.last_skipped.clone(),
        };
        let _ = status.write(self.vault.root());
    }

    fn handle(&mut self, message: Message) -> bool {
        match message {
            Message::Event(Ok(event)) => {
                if should_react(&event, &self.workspace, &self.config) {
                    self.mark_pending();
                }
                true
            }
            Message::Event(Err(error)) => {
                self.event_error = Some(error.to_string());
                self.degraded = true;
                self.reconciling = true;
                self.mark_pending();
                self.write_status(crate::vault::cache::now_ms());
                self.repair_watch_coverage();
                self.write_status(crate::vault::cache::now_ms());
                let success = self.save_and_report();
                if success {
                    self.clear_pending();
                } else {
                    self.first_event = None;
                    self.last_event = None;
                }
                true
            }
            Message::Rescan => {
                let success = self.save_and_report();
                if success {
                    self.clear_pending();
                }
                self.last_rescan = Instant::now();
                true
            }
        }
    }

    fn mark_pending(&mut self) {
        let now = Instant::now();
        self.mark_pending_at(crate::vault::cache::now_ms(), now);
    }

    fn mark_pending_at(&mut self, wall_ms: u64, now: Instant) {
        self.pending = true;
        self.oldest_pending_ms.get_or_insert(wall_ms);
        self.last_event_ms = Some(wall_ms);
        self.first_event.get_or_insert(now);
        self.last_event = Some(now);
    }

    fn clear_pending(&mut self) {
        self.pending = false;
        self.oldest_pending_ms = None;
        self.last_event_ms = None;
        self.first_event = None;
        self.last_event = None;
    }

    fn maybe_save(&mut self, now: Instant) {
        let quiet = self
            .last_event
            .is_some_and(|last| now.duration_since(last) >= self.config.debounce);
        let continuous = self
            .first_event
            .is_some_and(|first| now.duration_since(first) >= self.config.max_delay);
        if self.pending && (quiet || continuous) {
            let success = self.save_and_report();
            self.last_rescan = now;
            if success {
                self.clear_pending();
            } else {
                self.first_event = None;
                self.last_event = None;
            }
        }
    }

    fn maybe_rescan(&mut self, now: Instant, interval: Duration) {
        if now.duration_since(self.last_rescan) >= interval {
            if self.scan_only && self.watch_error.is_some() {
                self.repair_watch_coverage();
            }
            let success = self.save_and_report();
            self.last_rescan = now;
            if success {
                self.clear_pending();
            }
        }
    }

    fn maybe_heartbeat(&mut self, now: Instant) {
        if now.duration_since(self.last_heartbeat) >= self.config.heartbeat_interval {
            self.write_status(crate::vault::cache::now_ms());
            self.last_heartbeat = now;
        }
    }

    fn rescan_interval(&self) -> Duration {
        if self.scan_only {
            self.config.fallback_scan_interval
        } else {
            self.config.rescan_interval
        }
    }
}

fn run_watcher(context: WatcherContext, rx: Receiver<Message>, stop: Arc<AtomicBool>) {
    let mut state = LoopState::new(context);
    let _ = state.save_and_report();
    while !stop.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(message) => {
                if !state.handle(message) {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        let now = Instant::now();
        state.maybe_save(now);
        state.maybe_rescan(now, state.rescan_interval());
        state.maybe_heartbeat(now);
    }
}

fn save_if_changed(vault: &Vault, workspace: &Path, config: &WatchConfig) -> Result<SaveOutcome> {
    let _lock = vault.lock()?;
    let previous_root = match vault.read_head()? {
        Some(id) => Some(vault.read_snapshot(id)?.root),
        None => None,
    };
    let policy = ScanPolicy {
        skip_directories: config.skip_directories.clone(),
        tracked_files: config.tracked_files.clone(),
        skip_git_locks: true,
        max_file_bytes: Some(config.max_timeline_bytes),
    };
    let report = build_snapshot_report(vault, workspace, SnapshotKind::Auto, None, &policy)?;
    if previous_root == Some(report.built.root_tree) {
        return Ok(SaveOutcome {
            snapshot: None,
            skipped_files: report.skipped_files,
        });
    }
    commit_snapshot(vault, report.built.snapshot_id)?;
    Ok(SaveOutcome {
        snapshot: Some(report.built.snapshot_id),
        skipped_files: report.skipped_files,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::status::project_status;
    use crate::vault::Vault;
    use tempfile::tempdir;

    fn fast_config() -> WatchConfig {
        WatchConfig {
            debounce: Duration::from_millis(50),
            max_delay: Duration::from_millis(200),
            rescan_interval: Duration::from_millis(200),
            fallback_scan_interval: Duration::from_millis(200),
            heartbeat_interval: Duration::from_millis(50),
            ..WatchConfig::default()
        }
    }

    fn test_state(workspace: &Path, vault: &Vault) -> LoopState {
        let (tx, _rx) = mpsc::channel();
        LoopState::new(WatcherContext {
            vault: vault.clone(),
            workspace: workspace.to_path_buf(),
            config: fast_config(),
            last_error: Arc::new(Mutex::new(None)),
            sender: tx,
            watcher: None,
            scan_only: false,
            watch_error: None,
        })
    }

    #[test]
    fn async_watcher_error_degrades_until_successful_reconciliation() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::write(workspace.join("initial.txt"), b"initial").expect("write initial");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let mut state = test_state(&workspace, &vault);
        assert!(state.save_and_report());

        fs::write(workspace.join("new.txt"), b"new").expect("write new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let blob_dir = vault.root().join("objects/blob");
            fs::set_permissions(&blob_dir, fs::Permissions::from_mode(0o500))
                .expect("lock blob dir");
        }

        assert!(state.handle(Message::Event(Err(notify::Error::generic(
            "simulated backend failure"
        )))));
        let degraded = WatcherStatus::read(vault.root())
            .expect("read status")
            .expect("status exists");
        assert!(degraded.degraded, "{degraded:?}");
        assert_eq!(
            degraded.event_error.as_deref(),
            Some("simulated backend failure")
        );
        assert!(degraded.error.is_some(), "{degraded:?}");
        let project = project_status(&vault, degraded.updated_ms, 5_000).expect("status");
        assert!(!project.protected, "{project:?}");
        assert!(
            project
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("degraded")),
            "{project:?}"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let blob_dir = vault.root().join("objects/blob");
            fs::set_permissions(&blob_dir, fs::Permissions::from_mode(0o700))
                .expect("unlock blob dir");
        }
        assert!(state.handle(Message::Rescan));
        let recovered = WatcherStatus::read(vault.root())
            .expect("read status")
            .expect("status exists");
        assert!(!recovered.degraded, "{recovered:?}");
        assert_eq!(recovered.event_error, None);
        assert_eq!(recovered.error, None);
        assert!(recovered.last_capture_ms.is_some(), "{recovered:?}");
        assert!(recovered.last_reconcile_ms.is_some(), "{recovered:?}");
        let project = project_status(&vault, recovered.updated_ms, 5_000).expect("status");
        assert!(project.protected, "{project:?}");
    }

    #[test]
    fn pending_changes_report_capture_lag_and_last_check_age() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::write(workspace.join("file.txt"), b"content").expect("write file");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let mut state = test_state(&workspace, &vault);
        assert!(state.save_and_report());

        state.last_check_ms = 10_000;
        state.last_capture_ms = Some(10_000);
        state.last_reconcile_ms = Some(10_000);
        state.mark_pending_at(9_000, Instant::now());
        state.write_status(10_000);

        let status = WatcherStatus::read(vault.root())
            .expect("read status")
            .expect("status exists");
        assert!(status.pending);
        assert_eq_optional(status.oldest_pending_ms, Some(9_000));
        let project = project_status(&vault, 11_500, 5_000).expect("status");
        assert!(project.protected, "{project:?}");
        assert_eq!(project.last_check_age_ms, 1_500);
        assert_eq!(project.capture_lag_ms, Some(2_500));
        assert!(project.pending);
    }

    #[test]
    fn snapshot_timestamp_is_recorded_after_capture_completes() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        for index in 0..200 {
            fs::write(workspace.join(format!("file-{index:03}.txt")), b"content")
                .expect("write file");
        }
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let mut state = test_state(&workspace, &vault);
        let before = crate::vault::cache::now_ms();
        assert!(state.save_and_report());
        let status = WatcherStatus::read(vault.root())
            .expect("read status")
            .expect("status exists");
        let snapshot_id = vault.read_head().expect("head").expect("snapshot");
        let snapshot = vault.read_snapshot(snapshot_id).expect("snapshot");
        assert!(snapshot.time_ms >= before, "{snapshot:?}");
        assert!(
            status
                .last_snapshot_ms
                .is_some_and(|time| time >= snapshot.time_ms),
            "status={status:?} snapshot={snapshot:?}"
        );
        assert!(
            status
                .last_capture_ms
                .is_some_and(|time| time >= snapshot.time_ms),
            "status={status:?} snapshot={snapshot:?}"
        );
    }

    fn assert_eq_optional<T: PartialEq + std::fmt::Debug>(left: Option<T>, right: Option<T>) {
        assert_eq!(left, right);
    }
}
