//! Filesystem watcher and automatic timeline snapshots.

use std::ffi::OsString;
use std::fmt::Write as _;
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
use crate::vault::fs::write_atomic_path;

/// Timeline watcher settings.
#[derive(Debug, Clone)]
pub struct WatchConfig {
    pub debounce: Duration,
    pub max_delay: Duration,
    pub rescan_interval: Duration,
    pub fallback_scan_interval: Duration,
    pub heartbeat_interval: Duration,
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
            heartbeat_interval: Duration::from_secs(1),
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

/// Last reported watcher state, stored for `flash status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatcherStatus {
    pub pid: u32,
    pub updated_ms: u64,
    pub last_check_ms: u64,
    pub last_snapshot_ms: Option<u64>,
    pub error: Option<String>,
    pub watch_error: Option<String>,
}

impl WatcherStatus {
    /// Persist this status atomically in the vault.
    pub fn write(&self, vault_root: &Path) -> Result<()> {
        let mut text = String::from("flash-watcher 1\n");
        let _ = writeln!(&mut text, "pid={}", self.pid);
        let _ = writeln!(&mut text, "updated_ms={}", self.updated_ms);
        let _ = writeln!(&mut text, "last_check_ms={}", self.last_check_ms);
        let _ = writeln!(
            &mut text,
            "last_snapshot_ms={}",
            self.last_snapshot_ms
                .map(|value| value.to_string())
                .unwrap_or_default()
        );
        let _ = writeln!(
            &mut text,
            "error={}",
            single_line(self.error.as_deref().unwrap_or(""))
        );
        let _ = writeln!(
            &mut text,
            "watch_error={}",
            single_line(self.watch_error.as_deref().unwrap_or(""))
        );
        write_atomic_path(&vault_root.join("WATCHER"), text.as_bytes())
    }

    /// Read the status file, returning `None` when it does not exist.
    pub fn read(vault_root: &Path) -> Result<Option<Self>> {
        let path = vault_root.join("WATCHER");
        let contents = match fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(Error::Io {
                    action: "read",
                    path,
                    source: error,
                });
            }
        };
        let mut lines = contents.lines();
        if lines.next() != Some("flash-watcher 1") {
            return Err(Error::InvalidWatcherStatus {
                path,
                reason: "missing or unsupported header",
            });
        }
        let mut pid = None;
        let mut updated_ms = None;
        let mut last_check_ms = None;
        let mut last_snapshot_ms = None;
        let mut error = None;
        let mut watch_error = None;
        for line in lines {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key {
                "pid" => pid = value.parse::<u32>().ok(),
                "updated_ms" => updated_ms = value.parse::<u64>().ok(),
                "last_check_ms" => last_check_ms = value.parse::<u64>().ok(),
                "last_snapshot_ms" if !value.is_empty() => {
                    last_snapshot_ms = value.parse::<u64>().ok()
                }
                "error" if !value.is_empty() => error = Some(value.to_string()),
                "watch_error" if !value.is_empty() => watch_error = Some(value.to_string()),
                _ => {}
            }
        }
        let (Some(pid), Some(updated_ms), Some(last_check_ms)) = (pid, updated_ms, last_check_ms)
        else {
            return Err(Error::InvalidWatcherStatus {
                path,
                reason: "missing required fields",
            });
        };
        Ok(Some(Self {
            pid,
            updated_ms,
            last_check_ms,
            last_snapshot_ms,
            error,
            watch_error,
        }))
    }

    /// Whether the heartbeat is recent enough to trust.
    pub fn is_fresh(&self, now_ms: u64, max_age_ms: u64) -> bool {
        now_ms.saturating_sub(self.updated_ms) <= max_age_ms
    }

    /// Whether the watcher is fresh and has no known problem.
    pub fn is_protected(&self, now_ms: u64, max_age_ms: u64) -> bool {
        self.is_fresh(now_ms, max_age_ms) && self.error.is_none() && self.watch_error.is_none()
    }
}

fn single_line(value: &str) -> String {
    value.replace(['\n', '\r'], " ")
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
        let context = WatcherContext {
            vault: thread_vault,
            workspace: thread_workspace,
            config,
            last_error: thread_error,
            scan_only,
            watch_error: watch_error.clone(),
        };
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

fn run_watcher(context: WatcherContext, rx: Receiver<Message>, stop: Arc<AtomicBool>) {
    let WatcherContext {
        vault,
        workspace,
        config,
        last_error,
        scan_only,
        watch_error,
    } = context;
    let mut last_snapshot_ms = match vault.read_head() {
        Ok(Some(id)) => vault
            .read_snapshot(id)
            .ok()
            .map(|snapshot| snapshot.time_ms),
        _ => None,
    };
    let (mut last_check_ms, snapshot) = perform_save(
        &vault,
        &workspace,
        &last_error,
        watch_error.as_deref(),
        last_snapshot_ms,
    );
    last_snapshot_ms = snapshot;
    let mut pending = false;
    let mut first_event: Option<Instant> = None;
    let mut last_event: Option<Instant> = None;
    let mut last_rescan = Instant::now();
    let mut last_heartbeat = Instant::now();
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
                let (check, snapshot) = perform_save(
                    &vault,
                    &workspace,
                    &last_error,
                    watch_error.as_deref(),
                    last_snapshot_ms,
                );
                last_check_ms = check;
                last_snapshot_ms = snapshot;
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
            let (check, snapshot) = perform_save(
                &vault,
                &workspace,
                &last_error,
                watch_error.as_deref(),
                last_snapshot_ms,
            );
            last_check_ms = check;
            last_snapshot_ms = snapshot;
            pending = false;
            first_event = None;
            last_event = None;
            last_rescan = now;
        }
        if now.duration_since(last_rescan) >= rescan_interval {
            let (check, snapshot) = perform_save(
                &vault,
                &workspace,
                &last_error,
                watch_error.as_deref(),
                last_snapshot_ms,
            );
            last_check_ms = check;
            last_snapshot_ms = snapshot;
            last_rescan = now;
        }
        if now.duration_since(last_heartbeat) >= config.heartbeat_interval {
            write_heartbeat(
                &vault,
                &last_error,
                watch_error.as_deref(),
                last_check_ms,
                last_snapshot_ms,
            );
            last_heartbeat = now;
        }
    }
}

fn perform_save(
    vault: &Vault,
    workspace: &Path,
    last_error: &Mutex<Option<String>>,
    watch_error: Option<&str>,
    previous_snapshot_ms: Option<u64>,
) -> (u64, Option<u64>) {
    let now = crate::vault::cache::now_ms();
    let result = save_if_changed(vault, workspace);
    let mut error = None;
    let snapshot_ms = match result {
        Ok(Some(_)) => Some(now),
        Ok(None) => previous_snapshot_ms,
        Err(failure) => {
            error = Some(failure.to_string());
            previous_snapshot_ms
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
    };
    let _ = status.write(vault.root());
    (now, snapshot_ms)
}

fn write_heartbeat(
    vault: &Vault,
    last_error: &Mutex<Option<String>>,
    watch_error: Option<&str>,
    last_check_ms: u64,
    last_snapshot_ms: Option<u64>,
) {
    let error = last_error.lock().ok().and_then(|slot| slot.clone());
    let status = WatcherStatus {
        pid: std::process::id(),
        updated_ms: crate::vault::cache::now_ms(),
        last_check_ms,
        last_snapshot_ms,
        error,
        watch_error: watch_error.map(str::to_string),
    };
    let _ = status.write(vault.root());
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
