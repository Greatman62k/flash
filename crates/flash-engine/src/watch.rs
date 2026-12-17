//! Filesystem watcher and automatic timeline snapshots.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::{Event, RecursiveMode, Watcher, recommended_watcher};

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
        let callback_tx = tx.clone();
        let mut watcher = recommended_watcher(move |event| {
            let _ = callback_tx.send(Message::Event(event));
        })
        .map_err(|error| Error::Io {
            action: "create filesystem watcher",
            path: workspace.to_path_buf(),
            source: std::io::Error::other(error.to_string()),
        })?;
        let watch_result = watcher.watch(workspace, RecursiveMode::Recursive);
        let (watch_error, scan_only) = match watch_result {
            Ok(()) => (None, false),
            Err(error) => (Some(error.to_string()), true),
        };
        let watcher = if scan_only { None } else { Some(watcher) };

        let stop = Arc::new(AtomicBool::new(false));
        let last_error = Arc::new(Mutex::new(None));
        let context = WatcherContext {
            vault: vault.clone(),
            workspace: workspace.to_path_buf(),
            config,
            last_error: Arc::clone(&last_error),
            scan_only,
            watch_error: watch_error.clone(),
        };
        let thread_stop = Arc::clone(&stop);
        let join = thread::spawn(move || {
            let _watcher = watcher;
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

struct LoopState {
    vault: Vault,
    workspace: PathBuf,
    config: WatchConfig,
    last_error: Arc<Mutex<Option<String>>>,
    watch_error: Option<String>,
    scan_only: bool,
    last_check_ms: u64,
    last_snapshot_ms: Option<u64>,
    last_skipped: Vec<PathBuf>,
    pending: bool,
    first_event: Option<Instant>,
    last_event: Option<Instant>,
    last_rescan: Instant,
    last_heartbeat: Instant,
}

impl LoopState {
    fn new(context: WatcherContext) -> Self {
        let last_snapshot_ms = match context.vault.read_head() {
            Ok(Some(id)) => context
                .vault
                .read_snapshot(id)
                .ok()
                .map(|snapshot| snapshot.time_ms),
            _ => None,
        };
        Self {
            vault: context.vault,
            workspace: context.workspace,
            config: context.config,
            last_error: context.last_error,
            watch_error: context.watch_error,
            scan_only: context.scan_only,
            last_check_ms: 0,
            last_snapshot_ms,
            last_skipped: Vec::new(),
            pending: false,
            first_event: None,
            last_event: None,
            last_rescan: Instant::now(),
            last_heartbeat: Instant::now(),
        }
    }

    fn save(&mut self) {
        let (check, snapshot, skipped) = perform_save(
            &self.vault,
            &self.workspace,
            &self.last_error,
            self.watch_error.as_deref(),
            self.last_snapshot_ms,
            &self.last_skipped,
            self.config.max_timeline_bytes,
        );
        self.last_check_ms = check;
        self.last_snapshot_ms = snapshot;
        self.last_skipped = skipped;
    }

    fn handle(&mut self, message: Message) -> bool {
        match message {
            Message::Event(Ok(event)) => {
                if should_react(&event, &self.workspace, &self.config) {
                    self.mark_pending();
                }
                true
            }
            Message::Event(Err(_)) => {
                self.mark_pending();
                true
            }
            Message::Rescan => {
                self.save();
                self.pending = false;
                self.first_event = None;
                self.last_event = None;
                self.last_rescan = Instant::now();
                true
            }
        }
    }

    fn mark_pending(&mut self) {
        let now = Instant::now();
        self.pending = true;
        self.first_event.get_or_insert(now);
        self.last_event = Some(now);
    }

    fn maybe_save(&mut self, now: Instant) {
        let quiet = self
            .last_event
            .is_some_and(|last| now.duration_since(last) >= self.config.debounce);
        let continuous = self
            .first_event
            .is_some_and(|first| now.duration_since(first) >= self.config.max_delay);
        if self.pending && (quiet || continuous) {
            self.save();
            self.pending = false;
            self.first_event = None;
            self.last_event = None;
            self.last_rescan = now;
        }
    }

    fn maybe_rescan(&mut self, now: Instant, interval: Duration) {
        if now.duration_since(self.last_rescan) >= interval {
            self.save();
            self.last_rescan = now;
        }
    }

    fn maybe_heartbeat(&mut self, now: Instant) {
        if now.duration_since(self.last_heartbeat) >= self.config.heartbeat_interval {
            write_heartbeat(
                &self.vault,
                &self.last_error,
                self.watch_error.as_deref(),
                self.last_check_ms,
                self.last_snapshot_ms,
                &self.last_skipped,
            );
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
    state.save();
    let rescan_interval = state.rescan_interval();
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
        state.maybe_rescan(now, rescan_interval);
        state.maybe_heartbeat(now);
    }
}

fn perform_save(
    vault: &Vault,
    workspace: &Path,
    last_error: &Mutex<Option<String>>,
    watch_error: Option<&str>,
    previous_snapshot_ms: Option<u64>,
    previous_skipped: &[PathBuf],
    max_timeline_bytes: u64,
) -> (u64, Option<u64>, Vec<PathBuf>) {
    let now = crate::vault::cache::now_ms();
    let result = save_if_changed(vault, workspace, max_timeline_bytes);
    let mut error = None;
    let (snapshot_ms, skipped_files) = match result {
        Ok(outcome) => (
            if outcome.snapshot.is_some() {
                Some(now)
            } else {
                previous_snapshot_ms
            },
            outcome.skipped_files,
        ),
        Err(failure) => {
            error = Some(failure.to_string());
            (previous_snapshot_ms, previous_skipped.to_vec())
        }
    };
    if let Ok(mut slot) = last_error.lock() {
        *slot = error.clone();
    }
    let status = WatcherStatus {
        pid: std::process::id(),
        updated_ms: now,
        last_check_ms: now,
        last_snapshot_ms: snapshot_ms,
        error,
        watch_error: watch_error.map(str::to_string),
        skipped_files: skipped_files.clone(),
    };
    let _ = status.write(vault.root());
    (now, snapshot_ms, skipped_files)
}

fn write_heartbeat(
    vault: &Vault,
    last_error: &Mutex<Option<String>>,
    watch_error: Option<&str>,
    last_check_ms: u64,
    last_snapshot_ms: Option<u64>,
    skipped_files: &[PathBuf],
) {
    let error = last_error.lock().ok().and_then(|slot| slot.clone());
    let status = WatcherStatus {
        pid: std::process::id(),
        updated_ms: crate::vault::cache::now_ms(),
        last_check_ms,
        last_snapshot_ms,
        error,
        watch_error: watch_error.map(str::to_string),
        skipped_files: skipped_files.to_vec(),
    };
    let _ = status.write(vault.root());
}

fn save_if_changed(
    vault: &Vault,
    workspace: &Path,
    max_timeline_bytes: u64,
) -> Result<SaveOutcome> {
    let _lock = vault.lock()?;
    let previous_root = match vault.read_head()? {
        Some(id) => Some(vault.read_snapshot(id)?.root),
        None => None,
    };
    let policy = ScanPolicy {
        max_file_bytes: Some(max_timeline_bytes),
        ..ScanPolicy::checkpoint()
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
