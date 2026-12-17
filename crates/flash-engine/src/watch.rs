//! Filesystem watcher and automatic timeline snapshots.

use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notify::{Event, RecursiveMode, Watcher, recommended_watcher};

use crate::checkpoint::{build_snapshot, commit_snapshot};
use crate::error::{Error, Result};
use crate::types::{ObjectId, SnapshotKind};
use crate::vault::Vault;

/// Timeline watcher settings.
#[derive(Debug, Clone)]
pub struct WatchConfig {
    pub debounce: Duration,
    pub max_delay: Duration,
    pub rescan_interval: Duration,
    pub fallback_scan_interval: Duration,
    pub skip_directories: Vec<OsString>,
    pub tracked_files: Vec<PathBuf>,
    pub max_timeline_bytes: u64,
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            debounce: Duration::from_millis(500),
            max_delay: Duration::from_secs(5),
            rescan_interval: Duration::from_secs(10 * 60),
            fallback_scan_interval: Duration::from_secs(5),
            skip_directories: [
                "node_modules",
                "target",
                "dist",
                "build",
                ".next",
                ".venv",
                "__pycache__",
                ".git",
            ]
            .into_iter()
            .map(OsString::from)
            .collect(),
            tracked_files: Vec::new(),
            max_timeline_bytes: 256 * 1024 * 1024,
        }
    }
}

/// Running watcher handle.
pub struct WatcherHandle {
    stop: Arc<AtomicBool>,
    rescan_tx: Sender<Message>,
    join: Option<JoinHandle<()>>,
    last_error: Arc<Mutex<Option<String>>>,
    watch_error: Option<String>,
}

enum Message {
    Event(notify::Result<Event>),
    Rescan,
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
        let thread_vault = vault.clone();
        let thread_workspace = workspace.to_path_buf();
        let thread_stop = Arc::clone(&stop);
        let thread_error = Arc::clone(&last_error);
        let join = thread::spawn(move || {
            let _watcher = watcher;
            run_watcher(
                thread_vault,
                thread_workspace,
                config,
                rx,
                thread_stop,
                thread_error,
                scan_only,
            );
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

fn run_watcher(
    vault: Vault,
    workspace: PathBuf,
    config: WatchConfig,
    rx: Receiver<Message>,
    stop: Arc<AtomicBool>,
    last_error: Arc<Mutex<Option<String>>>,
    scan_only: bool,
) {
    save_and_record(&vault, &workspace, &last_error);
    let mut pending = false;
    let mut first_event: Option<Instant> = None;
    let mut last_event: Option<Instant> = None;
    let mut last_rescan = Instant::now();
    let rescan_interval = if scan_only {
        config.fallback_scan_interval
    } else {
        config.rescan_interval
    };

    while !stop.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Message::Event(Ok(event))) => {
                if should_react(&event, &workspace, &config) {
                    let now = Instant::now();
                    pending = true;
                    first_event.get_or_insert(now);
                    last_event = Some(now);
                }
            }
            Ok(Message::Event(Err(_))) => {
                let now = Instant::now();
                pending = true;
                first_event.get_or_insert(now);
                last_event = Some(now);
            }
            Ok(Message::Rescan) => {
                save_and_record(&vault, &workspace, &last_error);
                pending = false;
                first_event = None;
                last_event = None;
                last_rescan = Instant::now();
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }

        let now = Instant::now();
        let quiet = last_event.is_some_and(|last| now.duration_since(last) >= config.debounce);
        let continuous =
            first_event.is_some_and(|first| now.duration_since(first) >= config.max_delay);
        if pending && (quiet || continuous) {
            save_and_record(&vault, &workspace, &last_error);
            pending = false;
            first_event = None;
            last_event = None;
            last_rescan = now;
        }
        if now.duration_since(last_rescan) >= rescan_interval {
            save_and_record(&vault, &workspace, &last_error);
            last_rescan = now;
        }
    }
}

fn save_and_record(vault: &Vault, workspace: &Path, last_error: &Mutex<Option<String>>) {
    let result = save_if_changed(vault, workspace);
    if let Ok(mut slot) = last_error.lock() {
        *slot = match result {
            Ok(_) => None,
            Err(error) => Some(error.to_string()),
        };
    }
}

fn save_if_changed(vault: &Vault, workspace: &Path) -> Result<Option<ObjectId>> {
    let _lock = vault.lock()?;
    let previous_root = match vault.read_head()? {
        Some(id) => Some(vault.read_snapshot(id)?.root),
        None => None,
    };
    let built = build_snapshot(vault, workspace, SnapshotKind::Auto, None)?;
    if previous_root == Some(built.root_tree) {
        return Ok(None);
    }
    commit_snapshot(vault, built.snapshot_id)?;
    Ok(Some(built.snapshot_id))
}

fn should_react(event: &Event, workspace: &Path, config: &WatchConfig) -> bool {
    if event.need_rescan() || event.paths.is_empty() {
        return true;
    }
    event
        .paths
        .iter()
        .any(|path| path_should_react(path, workspace, config))
}

fn path_should_react(path: &Path, workspace: &Path, config: &WatchConfig) -> bool {
    let Ok(relative) = path.strip_prefix(workspace) else {
        return false;
    };
    if is_skipped(relative, config) {
        return false;
    }
    !matches!(
        fs::metadata(path),
        Ok(metadata) if metadata.is_file() && metadata.len() > config.max_timeline_bytes
    )
}

fn is_skipped(relative: &Path, config: &WatchConfig) -> bool {
    let Some(Component::Normal(name)) = relative.components().next() else {
        return false;
    };
    if !config.skip_directories.iter().any(|skip| skip == name) {
        return false;
    }
    let prefix = Path::new(name);
    !config
        .tracked_files
        .iter()
        .any(|tracked| tracked.starts_with(prefix))
}
