//! Filesystem watcher and automatic timeline snapshots.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher, recommended_watcher};

use crate::checkpoint::{build_tree_report, commit_snapshot};
use crate::error::{Error, Result};
use crate::types::{ObjectId, Snapshot, SnapshotKind};
use crate::vault::Vault;
use crate::workspace::ScanPolicy;

mod config;
mod events;
mod incremental;
mod status;
pub use config::WatchConfig;
pub use status::WatcherStatus;

const EVENT_QUEUE_CAPACITY: usize = 256;
const RETRY_BASE_MS: u64 = 200;
const RETRY_MAX_MS: u64 = 10_000;

/// Running watcher handle.
pub struct WatcherHandle {
    stop: Arc<AtomicBool>,
    rescan_tx: SyncSender<Message>,
    overflow: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    last_error: Arc<Mutex<Option<String>>>,
    watch_error: Arc<Mutex<Option<String>>>,
}

struct WatcherContext {
    vault: Vault,
    workspace: PathBuf,
    config: WatchConfig,
    last_error: Arc<Mutex<Option<String>>>,
    watch_error_shared: Arc<Mutex<Option<String>>>,
    sender: SyncSender<Message>,
    overflow: Arc<AtomicBool>,
    event_seq: Arc<AtomicU64>,
    watcher: Option<RecommendedWatcher>,
    scan_only: bool,
    watch_error: Option<String>,
}

enum Message {
    Event(notify::Result<Event>),
    Rescan,
    TrackedFiles(std::result::Result<Vec<PathBuf>, String>),
}

struct SaveOutcome {
    snapshot: Option<ObjectId>,
    skipped_files: Vec<PathBuf>,
}

impl WatcherHandle {
    /// Start watching a workspace and saving automatic snapshots.
    pub fn start(vault: &Vault, workspace: &Path, config: WatchConfig) -> Result<Self> {
        let (tx, rx) = mpsc::sync_channel(EVENT_QUEUE_CAPACITY);
        let overflow = Arc::new(AtomicBool::new(false));
        let event_seq = Arc::new(AtomicU64::new(0));
        let (watcher, watch_error) = create_watcher(
            workspace,
            tx.clone(),
            Arc::clone(&overflow),
            Arc::clone(&event_seq),
        );
        let scan_only = watcher.is_none();

        let stop = Arc::new(AtomicBool::new(false));
        let last_error = Arc::new(Mutex::new(None));
        let watch_error_shared = Arc::new(Mutex::new(watch_error.clone()));
        let context = WatcherContext {
            vault: vault.clone(),
            workspace: workspace.to_path_buf(),
            config,
            last_error: Arc::clone(&last_error),
            watch_error_shared: Arc::clone(&watch_error_shared),
            sender: tx.clone(),
            overflow: Arc::clone(&overflow),
            event_seq,
            watcher,
            scan_only,
            watch_error,
        };
        let thread_stop = Arc::clone(&stop);
        let join = thread::spawn(move || {
            run_watcher(context, rx, thread_stop);
        });

        Ok(Self {
            stop,
            rescan_tx: tx,
            overflow,
            join: Some(join),
            last_error,
            watch_error: watch_error_shared,
        })
    }

    /// Ask the watcher to perform a full rescan now.
    pub fn request_rescan(&self) -> Result<()> {
        match self.rescan_tx.try_send(Message::Rescan) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                self.overflow.store(true, Ordering::Relaxed);
                Ok(())
            }
            Err(TrySendError::Disconnected(_)) => Err(Error::WatcherStopped),
        }
    }

    /// Replace the tracked-file list, or report why it could not be read.
    pub fn update_tracked_files(
        &self,
        result: std::result::Result<Vec<PathBuf>, String>,
    ) -> Result<()> {
        match self.rescan_tx.try_send(Message::TrackedFiles(result)) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                self.overflow.store(true, Ordering::Relaxed);
                Ok(())
            }
            Err(TrySendError::Disconnected(_)) => Err(Error::WatcherStopped),
        }
    }

    /// Last automatic snapshot error, if any.
    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|slot| slot.clone())
    }

    /// Live watch setup error, if the watcher fell back to scanning.
    pub fn watch_error(&self) -> Option<String> {
        self.watch_error.lock().ok().and_then(|slot| slot.clone())
    }

    /// Whether the watcher thread is still alive.
    pub fn is_running(&self) -> bool {
        self.join.as_ref().is_some_and(|join| !join.is_finished())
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
    sender: SyncSender<Message>,
    overflow: Arc<AtomicBool>,
    event_seq: Arc<AtomicU64>,
) -> (Option<RecommendedWatcher>, Option<String>) {
    let mut watcher =
        match recommended_watcher(move |event| match sender.try_send(Message::Event(event)) {
            Ok(()) => {
                event_seq.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Full(_)) => {
                event_seq.fetch_add(1, Ordering::Relaxed);
                overflow.store(true, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(_)) => {}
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
    watch_error_shared: Arc<Mutex<Option<String>>>,
    sender: SyncSender<Message>,
    overflow: Arc<AtomicBool>,
    event_seq: Arc<AtomicU64>,
    watcher: Option<RecommendedWatcher>,
    scan_only: bool,
    watch_error: Option<String>,
    tracked_files_error: Option<String>,
    status_error: Option<String>,
    last_check_ms: u64,
    last_snapshot_ms: Option<u64>,
    last_capture_ms: Option<u64>,
    last_reconcile_ms: Option<u64>,
    last_reconcile_started_ms: Option<u64>,
    last_skipped: Vec<PathBuf>,
    pending_paths: HashSet<PathBuf>,
    force_full_save: bool,
    pending: bool,
    oldest_pending_ms: Option<u64>,
    last_event_ms: Option<u64>,
    first_event: Option<Instant>,
    last_event: Option<Instant>,
    retry_at: Option<Instant>,
    retry_attempts: u32,
    last_rescan: Instant,
    last_heartbeat: Instant,
    degraded: bool,
    reconciling: bool,
    event_error: Option<String>,
    error: Option<String>,
}

impl LoopState {
    fn new(context: WatcherContext) -> Self {
        let head_snapshot_ms = match context.vault.read_head() {
            Ok(Some(id)) => context
                .vault
                .read_snapshot(id)
                .ok()
                .map(|snapshot| snapshot.time_ms),
            _ => None,
        };
        let previous = WatcherStatus::read(context.vault.root()).ok().flatten();
        let last_snapshot_ms = previous
            .as_ref()
            .and_then(|status| status.last_snapshot_ms)
            .or(head_snapshot_ms);
        let watch_error = context.watch_error;
        let tracked_files_error = context.config.tracked_files_error.clone();
        let coverage_ok = context.watcher.is_some() && !context.scan_only && watch_error.is_none();
        let degraded = !coverage_ok || tracked_files_error.is_some();
        Self {
            vault: context.vault,
            workspace: context.workspace,
            config: context.config,
            last_error: context.last_error,
            watch_error_shared: context.watch_error_shared,
            sender: context.sender,
            overflow: context.overflow,
            event_seq: context.event_seq,
            watcher: context.watcher,
            scan_only: context.scan_only,
            watch_error,
            tracked_files_error,
            status_error: None,
            last_check_ms: 0,
            last_snapshot_ms,
            last_capture_ms: None,
            last_reconcile_ms: None,
            last_reconcile_started_ms: None,
            last_skipped: Vec::new(),
            pending_paths: HashSet::new(),
            force_full_save: true,
            pending: false,
            oldest_pending_ms: None,
            last_event_ms: None,
            first_event: None,
            last_event: None,
            retry_at: None,
            retry_attempts: 0,
            last_rescan: Instant::now(),
            last_heartbeat: Instant::now(),
            degraded,
            reconciling: true,
            event_error: None,
            error: None,
        }
    }

    fn save(&mut self, full: bool, paths: &[PathBuf]) -> bool {
        let started_ms = crate::vault::cache::now_ms();
        let result =
            save_if_changed_events(&self.vault, &self.workspace, &self.config, full, paths);
        let completed_ms = crate::vault::cache::now_ms();
        self.last_check_ms = completed_ms;
        let success = match result {
            Ok(outcome) => {
                self.last_capture_ms = Some(completed_ms);
                self.last_reconcile_started_ms = Some(started_ms);
                self.last_reconcile_ms = Some(completed_ms);
                if outcome.snapshot.is_some() {
                    self.last_snapshot_ms = Some(completed_ms);
                }
                self.last_skipped = outcome.skipped_files;
                self.error = None;
                self.retry_at = None;
                self.retry_attempts = 0;
                true
            }
            Err(failure) => {
                self.error = Some(failure.to_string());
                self.pending = true;
                self.oldest_pending_ms.get_or_insert(started_ms);
                self.last_event_ms.get_or_insert(started_ms);
                self.schedule_retry();
                false
            }
        };
        if let Ok(mut slot) = self.last_error.lock() {
            *slot = self.error.clone();
        }
        success
    }

    fn schedule_retry(&mut self) {
        let exponent = self.retry_attempts.min(6);
        let delay_ms = RETRY_BASE_MS
            .saturating_mul(1u64 << exponent)
            .min(RETRY_MAX_MS);
        self.retry_attempts = self.retry_attempts.saturating_add(1);
        self.retry_at = Some(Instant::now() + Duration::from_millis(delay_ms));
    }

    fn coverage_ok(&self) -> bool {
        self.watcher.is_some() && !self.scan_only && self.watch_error.is_none()
    }

    fn recompute_degraded(&mut self) {
        self.degraded = !self.coverage_ok()
            || self.error.is_some()
            || self.event_error.is_some()
            || self.tracked_files_error.is_some()
            || self.status_error.is_some()
            || self.watch_error.is_some();
    }

    fn repair_watch_coverage(&mut self) {
        self.watcher = None;
        let (watcher, watch_error) = create_watcher(
            &self.workspace,
            self.sender.clone(),
            Arc::clone(&self.overflow),
            Arc::clone(&self.event_seq),
        );
        self.scan_only = watcher.is_none();
        self.watch_error = watch_error;
        if let Ok(mut slot) = self.watch_error_shared.lock() {
            *slot = self.watch_error.clone();
        }
        self.watcher = watcher;
    }

    fn save_and_report(&mut self, full: bool, paths: &[PathBuf]) -> bool {
        let success = self.save(full, paths);
        if success && self.coverage_ok() {
            self.event_error = None;
        }
        self.reconciling = false;
        self.recompute_degraded();
        success
    }

    fn write_status(&mut self, updated_ms: u64) -> bool {
        self.recompute_degraded();
        let status = self.build_status(updated_ms);
        match status.write(self.vault.root()) {
            Ok(()) => {
                if self.status_error.is_some() {
                    self.status_error = None;
                    self.recompute_degraded();
                    let status = self.build_status(updated_ms);
                    if let Err(error) = status.write(self.vault.root()) {
                        self.status_error = Some(format!("write watcher status: {error}"));
                        self.recompute_degraded();
                        let _ = fs::remove_file(self.vault.root().join("WATCHER"));
                        return false;
                    }
                }
                true
            }
            Err(error) => {
                self.status_error = Some(format!("write watcher status: {error}"));
                self.recompute_degraded();
                let _ = fs::remove_file(self.vault.root().join("WATCHER"));
                false
            }
        }
    }

    fn build_status(&self, updated_ms: u64) -> WatcherStatus {
        WatcherStatus {
            pid: std::process::id(),
            updated_ms,
            last_check_ms: self.last_check_ms,
            last_snapshot_ms: self.last_snapshot_ms,
            last_capture_ms: self.last_capture_ms,
            last_reconcile_ms: self.last_reconcile_ms,
            last_reconcile_started_ms: self.last_reconcile_started_ms,
            pending: self.pending,
            oldest_pending_ms: self.oldest_pending_ms,
            last_event_ms: self.last_event_ms,
            degraded: self.degraded,
            reconciling: self.reconciling,
            error: self.error.clone(),
            event_error: self.event_error.clone(),
            watch_error: self.watch_error.clone(),
            tracked_files_error: self.tracked_files_error.clone(),
            status_error: self.status_error.clone(),
            skipped_files: self.last_skipped.clone(),
        }
    }

    fn handle(&mut self, message: Message) -> bool {
        match message {
            Message::Event(Ok(event)) => {
                if event.need_rescan() || event.paths.is_empty() {
                    self.force_full_save = true;
                    self.mark_pending();
                    return true;
                }
                let mut paths = Vec::new();
                for path in &event.paths {
                    let Ok(relative) = path.strip_prefix(&self.workspace) else {
                        continue;
                    };
                    if relative.as_os_str().is_empty() {
                        self.force_full_save = true;
                        continue;
                    }
                    if events::path_should_react(path, &self.workspace, &self.config) {
                        paths.push(relative.to_path_buf());
                    }
                }
                if paths.is_empty() {
                    return true;
                }
                if paths.len() > 1_000 {
                    self.force_full_save = true;
                } else {
                    for path in paths {
                        self.pending_paths.insert(path);
                    }
                }
                self.mark_pending();
                true
            }
            Message::Event(Err(error)) => {
                self.event_error = Some(error.to_string());
                self.force_full_save = true;
                self.degraded = true;
                self.reconciling = true;
                self.mark_pending();
                self.write_status(crate::vault::cache::now_ms());
                self.repair_watch_coverage();
                self.write_status(crate::vault::cache::now_ms());
                self.attempt_save(Instant::now());
                true
            }
            Message::Rescan => {
                self.force_full_save = true;
                self.attempt_save(Instant::now());
                true
            }
            Message::TrackedFiles(result) => {
                match result {
                    Ok(files) => {
                        if self.tracked_files_error.is_none()
                            && tracked_files_equal(&self.config.tracked_files, &files)
                        {
                            return true;
                        }
                        self.config.tracked_files = files;
                        self.tracked_files_error = None;
                    }
                    Err(error) => {
                        if self.tracked_files_error.as_deref() == Some(error.as_str()) {
                            return true;
                        }
                        self.tracked_files_error = Some(error);
                    }
                }
                self.mark_pending();
                self.force_full_save = true;
                self.recompute_degraded();
                self.write_status(crate::vault::cache::now_ms());
                true
            }
        }
    }

    fn attempt_save(&mut self, now: Instant) {
        let sequence_before = self.event_seq.load(Ordering::Relaxed);
        let full = self.force_full_save || !self.coverage_ok() || self.pending_paths.is_empty();
        let paths: Vec<PathBuf> = self.pending_paths.iter().cloned().collect();
        let success = self.save_and_report(full, &paths);
        self.last_rescan = now;
        if success {
            self.pending_paths.clear();
            self.force_full_save = false;
            if self.event_seq.load(Ordering::Relaxed) == sequence_before {
                self.clear_pending();
            }
        } else {
            self.force_full_save = true;
        }
        self.write_status(crate::vault::cache::now_ms());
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
        self.retry_at = None;
        self.retry_attempts = 0;
    }

    fn maybe_save(&mut self, now: Instant) {
        if self.overflow.swap(false, Ordering::Relaxed) {
            self.mark_pending_at(crate::vault::cache::now_ms(), now);
        }
        if !self.pending {
            return;
        }
        let due = match self.retry_at {
            Some(retry_at) => now >= retry_at,
            None => {
                let quiet = self
                    .last_event
                    .is_some_and(|last| now.duration_since(last) >= self.config.debounce);
                let continuous = self
                    .first_event
                    .is_some_and(|first| now.duration_since(first) >= self.config.max_delay);
                quiet || continuous || (self.first_event.is_none() && self.last_event.is_none())
            }
        };
        if due {
            self.attempt_save(now);
        }
    }

    fn maybe_rescan(&mut self, now: Instant, interval: Duration) {
        if now.duration_since(self.last_rescan) >= interval {
            if self.retry_at.is_some_and(|retry_at| now < retry_at) {
                return;
            }
            if self.scan_only && self.watch_error.is_some() {
                self.repair_watch_coverage();
            }
            self.attempt_save(now);
        }
    }

    fn maybe_heartbeat(&mut self, now: Instant) {
        if now.duration_since(self.last_heartbeat) >= self.config.heartbeat_interval {
            let _ = self.write_status(crate::vault::cache::now_ms());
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
    let _ = state.write_status(crate::vault::cache::now_ms());
    let initial_sequence = state.event_seq.load(Ordering::Relaxed);
    let initial_success = state.save_and_report(true, &[]);
    state.last_rescan = Instant::now();
    if initial_success {
        state.force_full_save = false;
        if state.event_seq.load(Ordering::Relaxed) == initial_sequence {
            state.clear_pending();
        }
    }
    let _ = state.write_status(crate::vault::cache::now_ms());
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

fn tracked_files_equal(current: &[PathBuf], next: &[PathBuf]) -> bool {
    current.len() == next.len() && current.iter().zip(next).all(|(left, right)| left == right)
}

#[cfg(test)]
fn save_if_changed(vault: &Vault, workspace: &Path, config: &WatchConfig) -> Result<SaveOutcome> {
    save_if_changed_events(vault, workspace, config, true, &[])
}

fn save_if_changed_events(
    vault: &Vault,
    workspace: &Path,
    config: &WatchConfig,
    full: bool,
    event_paths: &[PathBuf],
) -> Result<SaveOutcome> {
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
    let Some(previous_root) = previous_root.filter(|_| !full) else {
        return save_full_tree(vault, workspace, &policy);
    };
    let (root_tree, skipped_files) =
        incremental::incremental_tree(vault, workspace, previous_root, event_paths, &policy)?;
    if previous_root == root_tree {
        return Ok(SaveOutcome {
            snapshot: None,
            skipped_files,
        });
    }
    commit_auto_tree(vault, root_tree, skipped_files)
}

fn save_full_tree(vault: &Vault, workspace: &Path, policy: &ScanPolicy) -> Result<SaveOutcome> {
    let report = build_tree_report(vault, workspace, policy)?;
    let previous_root = match vault.read_head()? {
        Some(id) => Some(vault.read_snapshot(id)?.root),
        None => None,
    };
    if previous_root == Some(report.root_tree) {
        return Ok(SaveOutcome {
            snapshot: None,
            skipped_files: report.skipped_files,
        });
    }
    commit_auto_tree(vault, report.root_tree, report.skipped_files)
}

fn commit_auto_tree(
    vault: &Vault,
    root_tree: ObjectId,
    skipped_files: Vec<PathBuf>,
) -> Result<SaveOutcome> {
    let snapshot = Snapshot {
        root: root_tree,
        parent: vault.read_head()?,
        time_ms: crate::vault::cache::now_ms(),
        kind: SnapshotKind::Auto,
        label: None,
    };
    let snapshot_id = vault.put_snapshot(&snapshot)?;
    commit_snapshot(vault, snapshot_id)?;
    Ok(SaveOutcome {
        snapshot: Some(snapshot_id),
        skipped_files,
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
        let (tx, _rx) = mpsc::sync_channel(16);
        let overflow = Arc::new(AtomicBool::new(false));
        let event_seq = Arc::new(AtomicU64::new(0));
        let (watcher, watch_error) = create_watcher(
            workspace,
            tx.clone(),
            Arc::clone(&overflow),
            Arc::clone(&event_seq),
        );
        let scan_only = watcher.is_none();
        LoopState::new(WatcherContext {
            vault: vault.clone(),
            workspace: workspace.to_path_buf(),
            config: fast_config(),
            last_error: Arc::new(Mutex::new(None)),
            watch_error_shared: Arc::new(Mutex::new(watch_error.clone())),
            sender: tx,
            overflow,
            event_seq,
            watcher,
            scan_only,
            watch_error,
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
        assert!(state.save_and_report(true, &[]));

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
        state.retry_at = None;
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
    fn pending_changes_are_not_reported_protected_and_expose_capture_lag() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::write(workspace.join("file.txt"), b"content").expect("write file");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let mut state = test_state(&workspace, &vault);
        assert!(state.save_and_report(true, &[]));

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
        assert!(!project.protected, "{project:?}");
        assert_eq!(project.last_check_age_ms, 1_500);
        assert_eq!(project.capture_lag_ms, Some(2_500));
        assert!(project.pending);
        assert!(
            project
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("behind")),
            "{project:?}"
        );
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
        assert!(state.save_and_report(true, &[]));
        state.write_status(crate::vault::cache::now_ms());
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
        assert!(
            status
                .last_reconcile_started_ms
                .is_some_and(|time| time <= snapshot.time_ms),
            "status={status:?} snapshot={snapshot:?}"
        );
    }

    #[test]
    fn failed_save_schedules_retry_without_a_new_event() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::write(workspace.join("file.txt"), b"content").expect("write file");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let mut state = test_state(&workspace, &vault);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let blob_dir = vault.root().join("objects/blob");
            fs::set_permissions(&blob_dir, fs::Permissions::from_mode(0o500))
                .expect("lock blob dir");
        }
        assert!(!state.save_and_report(true, &[]));
        assert!(state.pending);
        assert!(state.retry_at.is_some());
        assert!(state.oldest_pending_ms.is_some());
        assert!(state.last_error.lock().expect("lock").is_some());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let blob_dir = vault.root().join("objects/blob");
            fs::set_permissions(&blob_dir, fs::Permissions::from_mode(0o700))
                .expect("unlock blob dir");
        }
        state.retry_at = Some(Instant::now() - Duration::from_secs(1));
        state.maybe_save(Instant::now());
        assert!(!state.pending, "retry should clear pending after success");
        assert!(vault.read_head().expect("head").is_some());
        assert!(state.last_error.lock().expect("lock").is_none());
    }

    #[test]
    fn status_write_failure_degrades_the_watcher() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        fs::create_dir(vault.root().join("WATCHER")).expect("block status path with dir");
        let mut state = test_state(&workspace, &vault);
        assert!(!state.write_status(10_000));
        assert!(state.degraded);
        assert!(
            state
                .status_error
                .as_deref()
                .is_some_and(|error| error.contains("write watcher status")),
            "{:?}",
            state.status_error
        );
    }

    #[test]
    fn tracked_files_update_clears_and_sets_errors() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let mut state = test_state(&workspace, &vault);
        state.handle(Message::TrackedFiles(
            Err("git ls-files failed".to_string()),
        ));
        assert_eq!(
            state.tracked_files_error.as_deref(),
            Some("git ls-files failed")
        );
        assert!(state.degraded);
        state.handle(Message::TrackedFiles(Ok(vec![PathBuf::from(
            "tracked.txt",
        )])));
        assert_eq!(state.tracked_files_error, None);
        assert_eq!(
            state.config.tracked_files,
            vec![PathBuf::from("tracked.txt")]
        );
    }

    #[test]
    fn relevant_event_paths_are_retained_for_incremental_save() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        let file = workspace.join("file.txt");
        fs::write(&file, b"content").expect("write file");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let mut state = test_state(&workspace, &vault);
        state.force_full_save = false;
        let event = notify::Event {
            kind: notify::EventKind::Any,
            paths: vec![file],
            attrs: Default::default(),
        };
        state.handle(Message::Event(Ok(event)));
        assert!(!state.force_full_save);
        assert!(
            state.pending_paths.contains(Path::new("file.txt")),
            "relevant event path was not retained"
        );
    }

    #[test]
    fn incremental_save_updates_changed_paths_and_removals() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(workspace.join("nested")).expect("create workspace");
        fs::write(workspace.join("nested/file.txt"), b"old").expect("write old");
        fs::write(workspace.join("deleted.txt"), b"delete").expect("write delete");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        assert!(
            save_if_changed(&vault, &workspace, &fast_config())
                .expect("baseline")
                .snapshot
                .is_some()
        );

        fs::write(workspace.join("nested/file.txt"), b"new").expect("modify");
        fs::remove_file(workspace.join("deleted.txt")).expect("remove");
        fs::write(workspace.join("created.txt"), b"created").expect("create");
        let outcome = save_if_changed_events(
            &vault,
            &workspace,
            &fast_config(),
            false,
            &[
                PathBuf::from("nested/file.txt"),
                PathBuf::from("deleted.txt"),
                PathBuf::from("created.txt"),
            ],
        )
        .expect("incremental save");
        assert!(outcome.snapshot.is_some());

        let target = temp.path().join("restored");
        let snapshot_id = vault.read_head().expect("head").expect("snapshot");
        crate::restore::restore_to_new_dir(&vault, snapshot_id, &target)
            .expect("restore incremental snapshot");
        assert_eq!(
            fs::read(target.join("nested/file.txt")).expect("read nested"),
            b"new"
        );
        assert_eq!(
            fs::read(target.join("created.txt")).expect("read created"),
            b"created"
        );
        assert!(!target.join("deleted.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn incremental_save_preserves_parent_directory_mode() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        let nested = workspace.join("private");
        fs::create_dir_all(&nested).expect("create workspace");
        fs::write(nested.join("file.txt"), b"old").expect("write file");
        fs::set_permissions(&nested, fs::Permissions::from_mode(0o700)).expect("set private mode");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        save_if_changed(&vault, &workspace, &fast_config()).expect("baseline");

        fs::write(nested.join("file.txt"), b"new").expect("modify");
        save_if_changed_events(
            &vault,
            &workspace,
            &fast_config(),
            false,
            &[PathBuf::from("private/file.txt")],
        )
        .expect("incremental save");
        let target = temp.path().join("restored");
        let snapshot_id = vault.read_head().expect("head").expect("snapshot");
        crate::restore::restore_to_new_dir(&vault, snapshot_id, &target)
            .expect("restore incremental snapshot");
        let mode = fs::metadata(target.join("private"))
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn unchanged_tracked_refresh_does_not_mark_pending() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::write(workspace.join("file.txt"), b"content").expect("write file");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let mut state = test_state(&workspace, &vault);
        assert!(state.save_and_report(true, &[]));
        let head_before = vault.read_head().expect("read head");
        let snap_count_before = object_count(&vault, "snap");
        state.pending = false;
        state.handle(Message::TrackedFiles(Ok(state
            .config
            .tracked_files
            .clone())));
        assert!(
            !state.pending,
            "unchanged tracked files must not be pending"
        );
        assert_eq!(vault.read_head().expect("read head"), head_before);
        assert_eq!(object_count(&vault, "snap"), snap_count_before);
    }

    #[test]
    fn no_op_timeline_save_does_not_write_snapshot_object() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::write(workspace.join("file.txt"), b"content").expect("write file");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        assert!(
            save_if_changed(&vault, &workspace, &fast_config())
                .expect("baseline")
                .snapshot
                .is_some()
        );
        let head_before = vault.read_head().expect("read head");
        let snap_count_before = object_count(&vault, "snap");
        let outcome = save_if_changed(&vault, &workspace, &fast_config()).expect("no-op save");
        assert_eq!(outcome.snapshot, None);
        assert_eq!(vault.read_head().expect("read head"), head_before);
        assert_eq!(object_count(&vault, "snap"), snap_count_before);
    }

    fn object_count(vault: &Vault, kind: &str) -> usize {
        std::fs::read_dir(vault.root().join("objects").join(kind))
            .expect("read object directory")
            .count()
    }

    #[test]
    fn watcher_handle_exposes_live_watch_error() {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, _rx) = mpsc::sync_channel(1);
        let shared = Arc::new(Mutex::new(Some("initial".to_string())));
        let handle = WatcherHandle {
            stop,
            rescan_tx: tx,
            overflow: Arc::new(AtomicBool::new(false)),
            join: None,
            last_error: Arc::new(Mutex::new(None)),
            watch_error: Arc::clone(&shared),
        };
        assert_eq!(handle.watch_error().as_deref(), Some("initial"));
        *shared.lock().expect("lock") = Some("repaired".to_string());
        assert_eq!(handle.watch_error().as_deref(), Some("repaired"));
        *shared.lock().expect("lock") = None;
        assert_eq!(handle.watch_error(), None);
    }

    fn assert_eq_optional<T: PartialEq + std::fmt::Debug>(left: Option<T>, right: Option<T>) {
        assert_eq!(left, right);
    }
}
