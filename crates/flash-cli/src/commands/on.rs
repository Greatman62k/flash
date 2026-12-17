use std::path::Path;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use flash_engine::watch::WatcherStatus;
use flash_engine::{SnapshotKind, Vault, checkpoint};

use crate::output;
use crate::project;

const DEFAULT_READY_WAIT_MS: u64 = 10_000;
const DAEMON_FRESH_MS: u64 = 2_000;
const WATCHER_FRESH_MS: u64 = 2_000;

pub fn run() -> u8 {
    match run_on() {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(error) => {
            eprintln!("flash: {error}");
            1
        }
    }
}

fn run_on() -> Result<bool> {
    let current = std::env::current_dir().context("read current directory")?;
    let workspace = project::find_workspace(&current)?;
    let home = project::flash_home()?;
    let vault_root = project::vault_path(&home, &workspace)?;
    let vault = Vault::create(&vault_root)?;
    project::write_workspace(&vault_root, &workspace)?;
    if vault.read_head()?.is_none() {
        checkpoint(
            &vault,
            &workspace,
            SnapshotKind::Baseline,
            Some("on".to_string()),
        )?;
    }
    project::enable(&vault_root)?;

    let request_ms = current_ms();
    if !project::daemon_is_fresh(&home, request_ms, DAEMON_FRESH_MS) {
        let _ = project::clear_activation(&vault_root);
        let _ = output::line(format_args!("flash: baseline saved; watcher not active"))?;
        return Ok(false);
    }

    project::write_activation(&vault_root, request_ms)?;
    let ready = wait_for_watcher(&vault_root, request_ms, ready_wait_ms());
    let _ = project::clear_activation(&vault_root);
    let Some(status) = ready else {
        let started = WatcherStatus::read(&vault_root)
            .ok()
            .flatten()
            .filter(|status| watcher_started_after(status, request_ms));
        if started.is_some() {
            let _ = output::line(format_args!(
                "flash: baseline saved; watcher started, initial reconciliation not finished"
            ))?;
        } else {
            let _ = output::line(format_args!("flash: baseline saved; watcher not active"))?;
        }
        return Ok(false);
    };

    if let Some(error) = &status.watch_error {
        let _ = output::line(format_args!(
            "flash: baseline saved; watcher is in scan-only mode: {error}"
        ))?;
        return Ok(false);
    }
    if let Some(error) = status.event_error.as_deref().or(status.error.as_deref()) {
        let _ = output::line(format_args!(
            "flash: baseline saved; watcher not ready: {error}"
        ))?;
        return Ok(false);
    }
    if status.degraded || status.reconciling {
        let _ = output::line(format_args!("flash: baseline saved; watcher not ready"))?;
        return Ok(false);
    }
    let _ = output::line(format_args!("flash: protecting {}", workspace.display()))?;
    Ok(true)
}

fn wait_for_watcher(vault_root: &Path, request_ms: u64, timeout_ms: u64) -> Option<WatcherStatus> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if let Ok(Some(status)) = WatcherStatus::read(vault_root)
            && watcher_started_after(&status, request_ms)
            && status
                .last_reconcile_ms
                .is_some_and(|completed| completed >= request_ms)
        {
            return Some(status);
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn watcher_started_after(status: &WatcherStatus, request_ms: u64) -> bool {
    status.pid != std::process::id()
        && status.updated_ms >= request_ms
        && status.is_fresh(current_ms(), WATCHER_FRESH_MS)
}

fn ready_wait_ms() -> u64 {
    std::env::var("FLASH_ON_WAIT_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(DEFAULT_READY_WAIT_MS)
}

fn current_ms() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        Err(_) => 0,
    }
}
