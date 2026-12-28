//! Filesystem watcher and automatic timeline snapshots.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::{Config, Event, EventKindMask};

use crate::checkpoint::{build_tree_report, commit_snapshot};
use crate::error::{Error, Result};
use crate::progress::{self, Progress};
use crate::types::{ObjectId, Snapshot, SnapshotKind};
use crate::vault::{Vault, shared_cache};
use crate::workspace::ScanPolicy;

#[cfg(test)]
mod burst_tests;
mod config;
mod events;
mod git_state;
#[cfg(test)]
mod git_state_tests;
mod incremental;
#[cfg(test)]
mod incremental_tests;
mod node;
#[cfg(test)]
mod reconcile_tests;
mod set;
mod status;
mod targets;
#[cfg(test)]
mod tree_save_tests;
pub use config::WatchConfig;
pub(crate) use git_state::git_dir_of;
use set::WatchSet;
pub use status::WatcherStatus;

const EVENT_QUEUE_CAPACITY: usize = 256;
const RETRY_BASE_MS: u64 = 200;
const RETRY_MAX_MS: u64 = 10_000;
/// A full scan waits this many times as long as the last one took, which keeps
/// scanning to about one percent of the time.
const RESCAN_COST_FACTOR: u32 = 100;
/// Event paths kept for an incremental save. Past this many, a full scan is
/// cheaper than planning the paths and cannot miss one.
const MAX_PENDING_PATHS: usize = 1_000;

type TrackedFiles = std::result::Result<Vec<PathBuf>, String>;

/// Requests from the handle that must survive a full event queue. The queue
/// only wakes the loop; what was asked for is kept here until the loop takes it.
#[derive(Default)]
struct Control {
    rescan: AtomicBool,
    /// The newest tracked-file list. Older lists are superseded, so keeping
    /// only the last one loses nothing.
    tracked_files: Mutex<Option<TrackedFiles>>,
}

/// Running watcher handle.
pub struct WatcherHandle {
    stop: Arc<AtomicBool>,
    rescan_tx: SyncSender<Message>,
    control: Arc<Control>,
    join: Option<JoinHandle<()>>,
    progress: Progress,
    initial_check_complete: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    watch_error: Arc<Mutex<Option<String>>>,
}

struct WatcherContext {
    vault: Vault,
    workspace: PathBuf,
    config: WatchConfig,
    filter_config: Arc<Mutex<WatchConfig>>,
    last_error: Arc<Mutex<Option<String>>>,
    watch_error_shared: Arc<Mutex<Option<String>>>,
    sender: SyncSender<Message>,
    overflow: Arc<AtomicBool>,
    control: Arc<Control>,
    event_seq: Arc<AtomicU64>,
    watcher: Option<WatchSet>,
    scan_only: bool,
    watch_error: Option<String>,
}

enum Message {
    Event(notify::Result<Event>),
    Rescan,
    TrackedFiles(TrackedFiles),
    /// Nothing to handle: only wakes the loop to look at its flags.
    Wake,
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
        let control = Arc::new(Control::default());
        let filter_config = Arc::new(Mutex::new(config.clone()));
        let (watcher, watch_error) = create_watcher(
            workspace,
            tx.clone(),
            Arc::clone(&overflow),
            Arc::clone(&event_seq),
            Arc::clone(&filter_config),
        );
        let scan_only = watcher.is_none();

        let stop = Arc::new(AtomicBool::new(false));
        let last_error = Arc::new(Mutex::new(None));
        let watch_error_shared = Arc::new(Mutex::new(watch_error.clone()));
        let context = WatcherContext {
            vault: vault.clone(),
            workspace: workspace.to_path_buf(),
            config,
            filter_config,
            last_error: Arc::clone(&last_error),
            watch_error_shared: Arc::clone(&watch_error_shared),
            sender: tx.clone(),
            overflow: Arc::clone(&overflow),
            control: Arc::clone(&control),
            event_seq,
            watcher,
            scan_only,
            watch_error,
        };
        let thread_stop = Arc::clone(&stop);
        let progress = Progress::default();
        let thread_progress = progress.clone();
        let initial_check_complete = Arc::new(AtomicBool::new(false));
        let thread_initial_check_complete = Arc::clone(&initial_check_complete);
        let join = thread::spawn(move || {
            let _counting = thread_progress.install();
            run_watcher(context, rx, thread_stop, thread_initial_check_complete);
        });

        Ok(Self {
            stop,
            rescan_tx: tx,
            control,
            join: Some(join),
            progress,
            initial_check_complete,
            last_error,
            watch_error: watch_error_shared,
        })
    }

    /// Ask the watcher to perform a full rescan now.
    pub fn request_rescan(&self) -> Result<()> {
        self.control.rescan.store(true, Ordering::Relaxed);
        self.wake()
    }

    /// Replace the tracked-file list, or report why it could not be read.
    pub fn update_tracked_files(&self, result: TrackedFiles) -> Result<()> {
        *self
            .control
            .tracked_files
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(result);
        self.wake()
    }

    /// Nudge the loop to look at its flags. A full queue means the loop is
    /// busy and will look as soon as it is free, so that is not a failure.
    fn wake(&self) -> Result<()> {
        match self.rescan_tx.try_send(Message::Wake) {
            Ok(()) | Err(TrySendError::Full(_)) => Ok(()),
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

    /// Steps the watcher thread has finished: every turn of its loop, and each
    /// file, block or directory of a save. A count that stops moving means the
    /// thread is stuck, although it is still running.
    pub fn progress(&self) -> Progress {
        self.progress.clone()
    }

    /// Whether the first full reconciliation attempt has finished.
    pub fn initial_check_complete(&self) -> bool {
        self.initial_check_complete.load(Ordering::Acquire)
    }

    /// Stop the watcher and wait for its thread.
    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.rescan_tx.try_send(Message::Wake);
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

/// What the backend is asked to report.
///
/// A save reads the workspace: it lists directories and opens files. With
/// notify's default mask those reads come back as `Access(Open)` events, which
/// count as workspace activity, which schedules another save, which reads the
/// workspace again, with no edit anywhere. Reads are not changes, so the
/// backend is asked not to report them (and not a close after reading either).
/// A close after writing is still reported. `tests/watch_idle.rs` runs the
/// real watcher with nothing happening and fails if this loop comes back.
fn watcher_config() -> Config {
    Config::default().with_event_kinds(EventKindMask::CORE | EventKindMask::ACCESS_CLOSE)
}

fn create_watcher(
    workspace: &Path,
    sender: SyncSender<Message>,
    overflow: Arc<AtomicBool>,
    event_seq: Arc<AtomicU64>,
    filter_config: Arc<Mutex<WatchConfig>>,
) -> (Option<WatchSet>, Option<String>) {
    match WatchSet::start(workspace, sender, overflow, event_seq, filter_config) {
        Ok(watcher) => (Some(watcher), None),
        Err(error) => (None, Some(error)),
    }
}

struct LoopState {
    vault: Vault,
    workspace: PathBuf,
    config: WatchConfig,
    filter_config: Arc<Mutex<WatchConfig>>,
    last_error: Arc<Mutex<Option<String>>>,
    watch_error_shared: Arc<Mutex<Option<String>>>,
    sender: SyncSender<Message>,
    overflow: Arc<AtomicBool>,
    control: Arc<Control>,
    event_seq: Arc<AtomicU64>,
    /// Event messages the loop has handled. Compared with `event_seq`, it
    /// shows whether events are still waiting in the queue.
    seen_seq: u64,
    watcher: Option<WatchSet>,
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
    /// A full scan triggered by an overflow or the periodic rescan must also
    /// rebuild the watch set: directories deleted and recreated while events
    /// were lost keep no kernel watch, even though the old WatchSet still
    /// lists them.
    repair_watches_after_save: bool,
    /// Whether the last failed save was caused by a workspace that kept
    /// changing, which an incremental retry can outlast.
    last_failure_transient: bool,
    pending: bool,
    oldest_pending_ms: Option<u64>,
    last_event_ms: Option<u64>,
    first_event: Option<Instant>,
    last_event: Option<Instant>,
    retry_at: Option<Instant>,
    retry_attempts: u32,
    /// When the last full scan was attempted. Incremental saves do not move it.
    last_full_scan: Instant,
    /// How long the last full scan took.
    last_scan_cost: Duration,
    /// When the watch set was last built. Kept apart from the scans: changes
    /// made while it is rebuilt raise no event, so it is not rebuilt each time.
    last_watch_repair: Instant,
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
            filter_config: context.filter_config,
            last_error: context.last_error,
            watch_error_shared: context.watch_error_shared,
            sender: context.sender,
            overflow: context.overflow,
            control: context.control,
            event_seq: context.event_seq,
            seen_seq: 0,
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
            repair_watches_after_save: false,
            last_failure_transient: false,
            pending: false,
            oldest_pending_ms: None,
            last_event_ms: None,
            first_event: None,
            last_event: None,
            retry_at: None,
            retry_attempts: 0,
            last_full_scan: Instant::now(),
            last_scan_cost: Duration::ZERO,
            last_watch_repair: Instant::now(),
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
                self.last_failure_transient = is_transient_save_failure(&failure);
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

    #[cfg(test)]
    fn is_watching(&self, path: &Path) -> bool {
        self.watcher
            .as_ref()
            .is_some_and(|watcher| watcher.is_watching(path))
    }

    fn repair_watch_coverage(&mut self) {
        self.watcher = None;
        let (watcher, watch_error) = create_watcher(
            &self.workspace,
            self.sender.clone(),
            Arc::clone(&self.overflow),
            Arc::clone(&self.event_seq),
            Arc::clone(&self.filter_config),
        );
        self.scan_only = watcher.is_none();
        self.watch_error = watch_error;
        if let Ok(mut slot) = self.watch_error_shared.lock() {
            *slot = self.watch_error.clone();
        }
        self.watcher = watcher;
        self.last_watch_repair = Instant::now();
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
                self.seen_seq = self.seen_seq.saturating_add(1);
                let watcher_error = self
                    .watcher
                    .as_mut()
                    .and_then(|watcher| watcher.on_event(&event).err());
                if let Some(error) = watcher_error {
                    self.watch_error = Some(error.to_string());
                    self.reconciling = true;
                    self.mark_pending();
                }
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
                    if self.force_full_save {
                        self.mark_pending();
                    }
                    return true;
                }
                self.remember_paths(paths);
                self.mark_pending();
                true
            }
            Message::Event(Err(error)) => {
                self.seen_seq = self.seen_seq.saturating_add(1);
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
            Message::Wake => true,
            Message::TrackedFiles(result) => {
                match result {
                    Ok(files) => {
                        if self.tracked_files_error.is_none()
                            && tracked_files_equal(&self.config.tracked_files, &files)
                        {
                            return true;
                        }
                        self.config.tracked_files = files.into();
                        if let Ok(mut shared) = self.filter_config.lock() {
                            shared.tracked_files = self.config.tracked_files.clone();
                        }
                        let watcher_error = self
                            .watcher
                            .as_mut()
                            .and_then(|watcher| watcher.refresh_tracked().err());
                        if let Some(error) = watcher_error {
                            self.watch_error = Some(error.to_string());
                        }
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

    /// Keep event paths for an incremental save, within a bound. A save that
    /// is going to be full anyway has no use for them.
    fn remember_paths(&mut self, paths: Vec<PathBuf>) {
        if self.force_full_save {
            return;
        }
        self.pending_paths.extend(paths);
        if self.pending_paths.len() > MAX_PENDING_PATHS {
            self.pending_paths.clear();
            self.force_full_save = true;
        }
    }

    /// Whether a save would have anything to do.
    fn has_unsaved_work(&self) -> bool {
        self.force_full_save || !self.pending_paths.is_empty()
    }

    /// Whether events have reached the loop's queue, or been dropped from it,
    /// without being handled yet.
    fn events_in_flight(&self) -> bool {
        self.event_seq.load(Ordering::Relaxed) > self.seen_seq
            || self.overflow.load(Ordering::Relaxed)
    }

    /// A successful save covered everything the loop had handled. A fresh
    /// pending window starts only if more events are on their way, so a burst
    /// that overlapped the save is debounced again from now rather than
    /// counted from its first event.
    fn finish_covering_save(&mut self) {
        self.pending_paths.clear();
        self.force_full_save = false;
        self.clear_pending();
        if self.events_in_flight() {
            self.mark_pending();
        }
    }

    fn attempt_save(&mut self, now: Instant) {
        let full = self.force_full_save || !self.coverage_ok() || self.pending_paths.is_empty();
        let paths: Vec<PathBuf> = self.pending_paths.iter().cloned().collect();
        let started = Instant::now();
        let success = self.save_and_report(full, &paths);
        if full {
            self.last_full_scan = now;
            self.last_scan_cost = started.elapsed();
        }
        if success {
            self.finish_covering_save();
            if full && self.repair_watches_after_save {
                self.repair_watches_after_save = false;
                self.repair_watch_coverage();
                self.recompute_degraded();
            }
        } else {
            // A failed full save stays full. A failed incremental save keeps its
            // pending paths and retries incrementally when the workspace was
            // merely changing; any other failure escalates to a full save.
            self.force_full_save = full || !self.last_failure_transient;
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
            // Events were dropped, so the paths collected are not the whole
            // story. Only a full scan is sure to find what they described.
            self.force_full_save = true;
            self.repair_watches_after_save = true;
            self.mark_pending_at(crate::vault::cache::now_ms(), now);
        }
        if !self.pending {
            return;
        }
        let quiet = self
            .last_event
            .is_some_and(|last| now.duration_since(last) >= self.config.debounce);
        let continuous = self
            .first_event
            .is_some_and(|first| now.duration_since(first) >= self.config.max_delay);
        if self.retry_at.is_none() && !self.has_unsaved_work() {
            // Nothing waits to be saved: every event seen so far was for a path
            // the watcher ignores. Settle once the events still on their way
            // have been looked at, or if they never come.
            if !self.events_in_flight() || quiet || continuous {
                self.clear_pending();
            }
            return;
        }
        let due = match self.retry_at {
            Some(retry_at) => now >= retry_at,
            None => {
                quiet || continuous || (self.first_event.is_none() && self.last_event.is_none())
            }
        };
        if due {
            self.attempt_save(now);
        }
    }

    /// Act on what the handle asked for through its flags. The tracked-file
    /// list goes first so a rescan asked for with it already uses it.
    fn take_control(&mut self) {
        let tracked = self
            .control
            .tracked_files
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(result) = tracked {
            self.handle(Message::TrackedFiles(result));
        }
        if self.control.rescan.swap(false, Ordering::Relaxed) {
            self.handle(Message::Rescan);
        }
    }

    /// How long the loop may sleep before something needs doing: the nearest
    /// of the heartbeat, the periodic rescan, a due save, and the cache flush.
    /// A message, or a wake from the handle, ends the wait sooner.
    fn next_wait(&self, now: Instant) -> Duration {
        let until = |deadline: Instant| deadline.saturating_duration_since(now);
        let retry_wait = self.retry_at.map(until);
        let mut wait = shared_cache::FLUSH_INTERVAL
            .min(until(self.last_heartbeat + self.config.heartbeat_interval));

        let mut rescan_wait = until(self.last_full_scan + self.rescan_interval());
        if rescan_wait.is_zero() {
            // A rescan that is due but held back by a retry must not spin.
            rescan_wait = retry_wait.unwrap_or(Duration::ZERO);
        }
        wait = wait.min(rescan_wait);

        if self.pending {
            let save_wait = match (retry_wait, self.first_event, self.last_event) {
                (Some(retry), _, _) => retry,
                (None, Some(first), Some(last)) => {
                    until((last + self.config.debounce).min(first + self.config.max_delay))
                }
                _ => Duration::ZERO,
            };
            wait = wait.min(save_wait);
        }
        wait.max(Duration::from_millis(1))
    }

    fn maybe_rescan(&mut self, now: Instant, interval: Duration) {
        if now.duration_since(self.last_full_scan) >= interval {
            if self.retry_at.is_some_and(|retry_at| now < retry_at) {
                return;
            }
            if self.scan_only && self.watch_error.is_some() {
                self.repair_watch_coverage();
            } else if now.duration_since(self.last_watch_repair) >= self.config.rescan_interval {
                // Re-arm watches after a periodic full scan as well: a
                // delete/recreate burst can leave them stale without a live
                // watch error.
                self.repair_watches_after_save = true;
            }
            // Events are only hints: the periodic rescan must look at everything
            // even when event paths are waiting.
            self.force_full_save = true;
            self.attempt_save(now);
        }
    }

    fn maybe_heartbeat(&mut self, now: Instant) {
        if now.duration_since(self.last_heartbeat) >= self.config.heartbeat_interval {
            let _ = self.write_status(crate::vault::cache::now_ms());
            self.last_heartbeat = now;
        }
    }

    /// Write the held stat cache and the verified-object record once they are
    /// due. Both are rebuildable, so a failed write is simply tried again at the
    /// next interval.
    fn maybe_flush_cache(&self, now: Instant) {
        let _ = shared_cache::flush(&self.vault.root().join("cache"), now, false);
        let _ = self.vault.flush_verified_cache(now, false);
    }

    fn rescan_interval(&self) -> Duration {
        if self.scan_only {
            self.config.fallback_scan_interval
        } else {
            self.last_scan_cost
                .saturating_mul(RESCAN_COST_FACTOR)
                .max(self.config.rescan_min_interval)
                .min(self.config.rescan_interval)
        }
    }
}

fn run_watcher(
    context: WatcherContext,
    rx: Receiver<Message>,
    stop: Arc<AtomicBool>,
    initial_check_complete: Arc<AtomicBool>,
) {
    let mut state = LoopState::new(context);
    let _ = state.write_status(crate::vault::cache::now_ms());
    let started = Instant::now();
    let initial_success = state.save_and_report(true, &[]);
    state.last_scan_cost = started.elapsed();
    state.last_full_scan = Instant::now();
    if initial_success {
        state.finish_covering_save();
    }
    initial_check_complete.store(true, Ordering::Release);
    crate::perf::flush("daemon-watcher-initial");
    let _ = state.write_status(crate::vault::cache::now_ms());
    while !stop.load(Ordering::Relaxed) {
        progress::step();
        match rx.recv_timeout(state.next_wait(Instant::now())) {
            Ok(message) => {
                if !state.handle(message) {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        state.take_control();
        let now = Instant::now();
        state.maybe_save(now);
        state.maybe_rescan(now, state.rescan_interval());
        state.maybe_heartbeat(now);
        state.maybe_flush_cache(now);
        crate::perf::flush("daemon-watcher");
    }
    // Leaving the loop: write what is still held so a restart starts warm.
    let _ = shared_cache::flush(&state.vault.root().join("cache"), Instant::now(), true);
    let _ = state.vault.flush_verified_cache(Instant::now(), true);
}

/// Failures that come from files changing during the save, not from the vault
/// or the previous tree. Retrying the same incremental save can succeed.
fn is_transient_save_failure(error: &Error) -> bool {
    matches!(
        error,
        Error::WorkspaceChanged { .. } | Error::UnstableFile { .. }
    )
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
    let _perf_fn = crate::perf::span("watch.save_total");
    let _lock = vault.lock()?;
    let previous_root = match vault.read_head()? {
        Some(id) => Some(vault.read_snapshot(id)?.root),
        None => None,
    };
    let policy = ScanPolicy {
        skip_directories: config.skip_directories.clone(),
        tracked_files: config.tracked_files.clone(),
        skip_git_locks: true,
        max_file_bytes: (config.max_timeline_bytes != u64::MAX)
            .then_some(config.max_timeline_bytes),
    };
    let event_paths = git_state::whole_git_dirs(event_paths);
    let previous = previous_root.filter(|_| !full);
    let saved = save_tree(vault, workspace, previous, &event_paths, &policy);
    if saved.is_err() {
        // Git's files must not hold back everything else. The error is still
        // returned, so the watcher reports it and tries again.
        save_without_git(vault, workspace, previous_root, full, &event_paths, policy)?;
    }
    saved
}

/// Save incrementally on top of `previous`, or scan everything without one.
fn save_tree(
    vault: &Vault,
    workspace: &Path,
    previous: Option<ObjectId>,
    event_paths: &[PathBuf],
    policy: &ScanPolicy,
) -> Result<SaveOutcome> {
    let Some(previous) = previous else {
        return save_full_tree(vault, workspace, policy);
    };
    let (root_tree, skipped_files) = crate::perf::time("watch.incremental_tree", || {
        incremental::incremental_tree(vault, workspace, previous, event_paths, policy)
    })?;
    if previous == root_tree {
        return Ok(SaveOutcome {
            snapshot: None,
            skipped_files,
        });
    }
    commit_auto_tree(vault, root_tree, skipped_files)
}

/// Save the workspace's files and keep the last saved `.git` as it was.
fn save_without_git(
    vault: &Vault,
    workspace: &Path,
    previous_root: Option<ObjectId>,
    full: bool,
    event_paths: &[PathBuf],
    mut policy: ScanPolicy,
) -> Result<()> {
    if let Some(previous) = previous_root.filter(|_| !full) {
        let others: Vec<PathBuf> = event_paths
            .iter()
            .filter(|path| git_dir_of(path).is_none())
            .cloned()
            .collect();
        if !others.is_empty() {
            save_tree(vault, workspace, Some(previous), &others, &policy)?;
        }
        return Ok(());
    }
    policy.skip_directories.push(".git".into());
    let report = build_tree_report(vault, workspace, &policy)?;
    let tree = match previous_root {
        Some(previous) => git_state::with_previous_git(vault, report.root_tree, previous)?,
        None => report.root_tree,
    };
    if previous_root != Some(tree) {
        commit_auto_tree(vault, tree, report.skipped_files)?;
    }
    Ok(())
}

fn save_full_tree(vault: &Vault, workspace: &Path, policy: &ScanPolicy) -> Result<SaveOutcome> {
    let _perf_fn = crate::perf::span("watch.save_full_tree");
    // A full scan reads the cache file and replaces it. Write what is held
    // first so the scan starts from it; if that fails the entries are only
    // rehashed.
    let _ = shared_cache::flush(&vault.root().join("cache"), Instant::now(), true);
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
        let filter_config = Arc::new(Mutex::new(fast_config()));
        let (watcher, watch_error) = create_watcher(
            workspace,
            tx.clone(),
            Arc::clone(&overflow),
            Arc::clone(&event_seq),
            Arc::clone(&filter_config),
        );
        let scan_only = watcher.is_none();
        LoopState::new(WatcherContext {
            vault: vault.clone(),
            workspace: workspace.to_path_buf(),
            config: fast_config(),
            filter_config,
            last_error: Arc::new(Mutex::new(None)),
            watch_error_shared: Arc::new(Mutex::new(watch_error.clone())),
            sender: tx,
            overflow,
            control: Arc::default(),
            event_seq,
            watcher,
            scan_only,
            watch_error,
        })
    }

    #[test]
    fn rescan_wait_follows_the_cost_of_the_last_scan() {
        let workspace = tempdir().unwrap();
        let home = tempdir().unwrap();
        let vault = Vault::create(&home.path().join("vault")).unwrap();
        let mut state = test_state(workspace.path(), &vault);
        state.scan_only = false;
        state.config.rescan_min_interval = Duration::from_secs(30);
        state.config.rescan_interval = Duration::from_secs(600);

        for (cost_ms, wait_s) in [(20, 30), (810, 81), (60_000, 600)] {
            state.last_scan_cost = Duration::from_millis(cost_ms);
            assert_eq!(state.rescan_interval(), Duration::from_secs(wait_s));
        }
    }

    #[test]
    fn a_sooner_rescan_leaves_the_watch_set_alone() {
        let workspace = tempdir().unwrap();
        let home = tempdir().unwrap();
        let vault = Vault::create(&home.path().join("vault")).unwrap();
        let mut state = test_state(workspace.path(), &vault);
        state.config.rescan_interval = Duration::from_secs(600);
        let built = state.last_watch_repair;
        let soon = Duration::from_secs(30);

        state.maybe_rescan(state.last_full_scan + soon, soon);
        assert_eq!(state.last_watch_repair, built);

        let late = built + Duration::from_secs(600);
        state.maybe_rescan(late, soon);
        assert!(state.last_watch_repair > built);
    }

    /// Make every write of a new object fail, whoever runs the test: the blob
    /// directory is replaced by a plain file. Permission bits would not do,
    /// because root writes into a `0500` directory anyway.
    fn break_blob_dir(vault: &Vault) {
        let blob = vault.root().join("objects/blob");
        fs::rename(&blob, vault.root().join("objects/blob.broken")).expect("move blob dir");
        fs::write(&blob, b"not a directory").expect("replace blob dir");
    }

    /// Undo [`break_blob_dir`].
    fn repair_blob_dir(vault: &Vault) {
        let blob = vault.root().join("objects/blob");
        fs::remove_file(&blob).expect("remove the stand-in file");
        fs::rename(vault.root().join("objects/blob.broken"), &blob).expect("restore blob dir");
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
        break_blob_dir(&vault);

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

        repair_blob_dir(&vault);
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
        break_blob_dir(&vault);
        assert!(!state.save_and_report(true, &[]));
        assert!(state.pending);
        assert!(state.retry_at.is_some());
        assert!(state.oldest_pending_ms.is_some());
        assert!(state.last_error.lock().expect("lock").is_some());

        repair_blob_dir(&vault);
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
            state.config.tracked_files.to_vec(),
            vec![PathBuf::from("tracked.txt")]
        );
    }

    /// Start a bare watcher on `workspace` and hand back its event counter.
    fn bare_watcher(workspace: &Path) -> (Option<WatchSet>, Arc<AtomicU64>, Receiver<Message>) {
        let (tx, rx) = mpsc::sync_channel(EVENT_QUEUE_CAPACITY);
        let event_seq = Arc::new(AtomicU64::new(0));
        let (watcher, error) = create_watcher(
            workspace,
            tx,
            Arc::new(AtomicBool::new(false)),
            Arc::clone(&event_seq),
            Arc::new(Mutex::new(WatchConfig::default())),
        );
        assert_eq!(error, None, "watcher failed to start");
        (watcher, event_seq, rx)
    }

    #[test]
    fn reading_the_workspace_raises_no_events() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(workspace.join("nested")).expect("create workspace");
        fs::write(workspace.join("file.txt"), b"content").expect("write file");
        fs::write(workspace.join("nested/inner.txt"), b"content").expect("write inner");
        let (watcher, event_seq, rx) = bare_watcher(&workspace);
        assert!(watcher.is_some());

        // Everything a save does to the workspace: list directories, read files.
        for dir in [workspace.clone(), workspace.join("nested")] {
            for entry in fs::read_dir(&dir).expect("list directory") {
                let path = entry.expect("entry").path();
                if path.is_file() {
                    fs::read(&path).expect("read file");
                }
            }
        }
        std::thread::sleep(Duration::from_millis(300));

        assert_eq!(
            event_seq.load(Ordering::Relaxed),
            0,
            "reads must not look like workspace changes"
        );
        assert!(rx.try_recv().is_err(), "no event should be queued");
    }

    #[test]
    fn writing_a_file_still_raises_events() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        let (watcher, event_seq, _rx) = bare_watcher(&workspace);
        assert!(watcher.is_some());

        fs::write(workspace.join("file.txt"), b"content").expect("write file");
        let start = Instant::now();
        while event_seq.load(Ordering::Relaxed) == 0 {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "a write produced no event"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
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
            .to_vec())));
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
    fn watcher_does_not_ask_to_be_told_about_reads() {
        let kinds = watcher_config().event_kinds();
        assert!(
            !kinds.intersects(EventKindMask::ACCESS_OPEN),
            "a save opens files; reporting opens makes every save schedule the next"
        );
        assert!(
            !kinds.intersects(EventKindMask::ACCESS_CLOSE_NOWRITE),
            "a save closes files it only read; reporting that has the same effect"
        );
        assert!(
            kinds.contains(EventKindMask::CORE | EventKindMask::ACCESS_CLOSE),
            "creates, changes, removes and a close after writing must still be reported"
        );
    }

    #[test]
    fn watcher_handle_exposes_live_watch_error() {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, _rx) = mpsc::sync_channel(1);
        let shared = Arc::new(Mutex::new(Some("initial".to_string())));
        let handle = WatcherHandle {
            stop,
            rescan_tx: tx,
            control: Arc::default(),
            join: None,
            progress: Default::default(),
            initial_check_complete: Arc::new(AtomicBool::new(false)),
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

    #[cfg(unix)]
    #[test]
    fn an_idle_tick_writes_a_due_stat_cache() {
        use std::os::unix::fs::MetadataExt;
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::write(workspace.join("file.txt"), b"old").expect("write file");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        save_if_changed(&vault, &workspace, &fast_config()).expect("baseline");
        let cache_file = vault.root().join("cache");
        let baseline = fs::metadata(&cache_file).expect("cache exists").ino();
        fs::write(workspace.join("file.txt"), b"new").expect("modify");
        save_if_changed_events(
            &vault,
            &workspace,
            &fast_config(),
            false,
            &[PathBuf::from("file.txt")],
        )
        .expect("incremental save");
        let state = test_state(&workspace, &vault);

        state.maybe_flush_cache(Instant::now());
        let early = fs::metadata(&cache_file).expect("cache exists").ino();
        assert_eq!(baseline, early, "written before the interval passed");

        state.maybe_flush_cache(Instant::now() + crate::vault::shared_cache::FLUSH_INTERVAL);
        let cache = crate::vault::StatCache::load(&cache_file).expect("load cache");
        assert!(
            cache.contains(&workspace.join("file.txt")),
            "entry never written"
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_idle_tick_writes_a_due_verified_record() {
        use std::os::unix::fs::MetadataExt;
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::write(workspace.join("file.txt"), b"old").expect("write file");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        save_if_changed(&vault, &workspace, &fast_config()).expect("baseline");
        let record = vault.root().join("VERIFIED");
        let baseline = fs::metadata(&record).expect("saved by the full save").ino();
        fs::write(workspace.join("file.txt"), b"newer").expect("modify");
        save_if_changed_events(
            &vault,
            &workspace,
            &fast_config(),
            false,
            &[PathBuf::from("file.txt")],
        )
        .expect("incremental save");
        let state = test_state(&workspace, &vault);

        state.maybe_flush_cache(Instant::now());
        let early = fs::metadata(&record).expect("record exists").ino();
        assert_eq!(baseline, early, "written before the interval passed");

        state.maybe_flush_cache(Instant::now() + crate::vault::shared_cache::FLUSH_INTERVAL);
        let bytes = fs::read(&record).expect("verified record");
        let new_blob = crate::types::ObjectId::from_content(b"newer");
        assert!(
            bytes
                .windows(32)
                .any(|window| window == new_blob.as_bytes()),
            "entry never written"
        );
    }
}
