//! A real watcher on a real workspace, for the benchmarks that need one.

use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use flash_engine::vault::{ObjectKind, Tree, Vault};
use flash_engine::watch::{WatchConfig, WatcherHandle, WatcherStatus};
use flash_engine::{ObjectId, history};
use tempfile::TempDir;

use crate::fixture::{Fixture, RACY_WAIT, add_git_dir, bench_root, build_workspace};
use crate::measure::{banner, cpu_secs, env_u64};

/// How long to wait for the watcher before the benchmark gives up.
pub fn timeout() -> Duration {
    Duration::from_secs(env_u64("BENCH_TIMEOUT_SECS", 1800))
}

/// Watcher settings for latency benchmarks: the engine's defaults, except a
/// short debounce so the engine's own cost is not hidden behind a 500 ms wait.
/// Every result line records the debounce so it can be subtracted.
pub fn bench_config() -> WatchConfig {
    WatchConfig {
        debounce: Duration::from_millis(env_u64("BENCH_DEBOUNCE_MS", 50)),
        max_delay: Duration::from_millis(env_u64("BENCH_MAX_DELAY_MS", 500)),
        ..WatchConfig::default()
    }
}

/// Poll `condition` every millisecond. Returns how long it took.
pub fn wait_for(what: &str, mut condition: impl FnMut() -> bool) -> Duration {
    let started = Instant::now();
    while !condition() {
        assert!(
            started.elapsed() < timeout(),
            "timed out waiting for {what}"
        );
        thread::sleep(Duration::from_millis(1));
    }
    started.elapsed()
}

pub fn head(vault: &Vault) -> Option<ObjectId> {
    vault.read_head().ok().flatten()
}

pub fn snapshot_count(vault: &Vault) -> usize {
    history(vault).map_or(0, |entries| entries.len())
}

/// The time of the watcher's last completed check, from its status file.
pub fn last_check_ms(vault: &Vault) -> u64 {
    WatcherStatus::read(vault.root())
        .ok()
        .flatten()
        .map_or(0, |status| status.last_check_ms)
}

/// The blob id stored at `rel` (slash-separated) in HEAD, or `None` when HEAD
/// has no such file.
pub fn blob_in_head(vault: &Vault, rel: &str) -> Option<ObjectId> {
    let mut id = vault.read_snapshot(head(vault)?).ok()?.root;
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        let bytes = vault.read_object(ObjectKind::Tree, id).ok()?;
        let tree = Tree::decode(&bytes).ok()?;
        id = tree
            .entries()
            .iter()
            .find(|entry| entry.name() == part.as_bytes())?
            .id();
        if parts.peek().is_none() {
            return Some(id);
        }
    }
    None
}

/// A fixture workspace with a vault and a watcher that has saved its first
/// snapshot. Dropping it stops the watcher before the files go away.
pub struct Running {
    /// Held so the directory outlives the watcher.
    _temp: TempDir,
    pub workspace: PathBuf,
    pub vault: Vault,
    pub fixture: Fixture,
    pub watcher: Option<WatcherHandle>,
    /// Start of the watcher to its first snapshot, which is a full scan.
    pub first_snapshot: Duration,
    /// CPU seconds that took.
    pub startup_cpu: Option<f64>,
}

pub fn start_running(name: &str, files: u64, config: WatchConfig) -> Running {
    let temp = bench_root();
    banner(name, temp.path());
    let workspace = temp.path().join("ws");
    println!("   building {files} files ...");
    let fixture = build_workspace(&workspace, files);
    add_git_dir(&workspace);
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    thread::sleep(RACY_WAIT);

    let cpu_before = cpu_secs();
    let watcher = WatcherHandle::start(&vault, &workspace, config).expect("start watcher");
    let first_snapshot = wait_for("the first snapshot", || head(&vault).is_some());
    let startup_cpu = cpu_secs()
        .zip(cpu_before)
        .map(|(after, before)| after - before);
    if let Some(error) = watcher.watch_error() {
        println!("   WARNING: events are not being watched: {error}");
        println!("   (the watcher fell back to scanning; raise the inotify limit)");
    }
    // Let the watcher finish writing its status and caches.
    thread::sleep(Duration::from_secs(2));
    Running {
        _temp: temp,
        workspace,
        vault,
        fixture,
        watcher: Some(watcher),
        first_snapshot,
        startup_cpu,
    }
}

impl Running {
    /// `events` when the watcher is driven by filesystem events.
    pub fn mode(&self) -> &'static str {
        match &self.watcher {
            Some(watcher) if watcher.watch_error().is_none() => "events",
            _ => "scan_only",
        }
    }

    /// Stop the watcher and start a new one on the same vault. Returns how long
    /// the new one took to finish its first check, which is a full scan that
    /// starts with the saved stat cache.
    pub fn restart(&mut self, config: WatchConfig) -> Duration {
        let before = last_check_ms(&self.vault);
        if let Some(watcher) = self.watcher.take() {
            watcher.stop();
        }
        let started = Instant::now();
        self.watcher = Some(
            WatcherHandle::start(&self.vault, &self.workspace, config).expect("restart watcher"),
        );
        wait_for("the restarted watcher's first check", || {
            last_check_ms(&self.vault) > before
        });
        started.elapsed()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(watcher) = self.watcher.take() {
            watcher.stop();
        }
    }
}
