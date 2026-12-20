use std::path::Path;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use flash_engine::watch::WatcherStatus;
use flash_engine::{SnapshotKind, Vault, checkpoint};

use super::status_headline::Headline;
use crate::output::{Tone, Ui};
use crate::{confirm, enrolled, events, external_git, project, setup, trust};

/// Label of the Baseline snapshot saved when protection comes back on after
/// `flash off`. `flash undo` reads it as the end of an unprotected period.
pub(crate) const AFTER_OFF_LABEL: &str = "on (after off)";

const DEFAULT_READY_WAIT_MS: u64 = 120_000;
const MAX_READY_WAIT_MS: u64 = 300_000;
const DAEMON_FRESH_MS: u64 = 2_000;
const WATCHER_FRESH_MS: u64 = 2_000;

/// How `flash on` ended, which decides its exit status.
enum Outcome {
    /// Protection is on and the watcher has reconciled.
    Ready,
    /// The baseline is saved and guarded commands checkpoint, but no daemon is
    /// running to watch the files. Same state, same status as `flash status`.
    GuardOnly,
    /// Anything else short of ready. The baseline may or may not be saved.
    NotReady,
}

pub fn run() -> u8 {
    match run_on() {
        Ok(Outcome::Ready) => 0,
        Ok(Outcome::GuardOnly) => Headline::GuardOnly.exit_code(),
        Ok(Outcome::NotReady) => 1,
        Err(error) => {
            eprintln!("flash: {error}");
            1
        }
    }
}

fn run_on() -> Result<Outcome> {
    let mut ui = Ui::detect();
    let current = std::env::current_dir().context("read current directory")?;
    let home = trust::cli_home()?;
    let workspace = project::find_workspace_from_vault(&home, &current)?;
    if !ensure_setup(&mut ui, &home)? {
        return Ok(Outcome::NotReady);
    }
    let started = start_protection(&mut ui, &home, &workspace)?;
    // Linked worktrees, submodules and separate Git directories get a vault, but
    // their guarded Git commands stay blocked. Say so after whatever was said
    // above, so "protecting" is never the last word. The exit status is not
    // changed: the vault is useful and `git worktree remove` relies on it.
    if let Some(warning) = external_git::warning_for(&home, &workspace) {
        let _ = ui.styled_line(Tone::Warn, format_args!("flash: {warning}"))?;
    }
    Ok(started)
}

/// If setup has not run, ask an interactive caller whether to run it now.
/// A caller without a terminal cannot be asked; it continues with a warning,
/// preserving the old behaviour for scripts and tests.
fn ensure_setup(ui: &mut Ui, home: &Path) -> Result<bool> {
    if trust::setup_complete(home) {
        return Ok(true);
    }
    if confirm::terminal_available() {
        let prompt = "Flash is not set up on this machine. Run `flash setup` now? [y/N] (n proceeds without setup) ";
        if confirm::ask(prompt)? {
            match crate::commands::setup::run_setup_for_home(home.to_path_buf(), false, false, ui) {
                Ok(()) => return Ok(true),
                Err(error) => {
                    let _ = ui.error_line(
                        Tone::Fail,
                        format_args!("flash: setup failed; project was not protected: {error:#}"),
                    )?;
                    return Ok(false);
                }
            }
        }
        let _ = ui.styled_line(
            Tone::Warn,
            format_args!(
                "flash: continuing without setup; run `flash setup` for the Git wrapper, shell hooks, run shims and service"
            ),
        )?;
        return Ok(true);
    }
    let _ = ui.styled_line(
        Tone::Warn,
        format_args!(
            "flash: Flash is not set up on this machine; continuing without setup (run `flash setup` for the Git wrapper, shell hooks, run shims and service)"
        ),
    )?;
    Ok(true)
}

/// What a missing daemon means here. Guard-only needs the guard to be usable:
/// the wrapper installed and this checkout not one where it is blocked, the
/// same two conditions `flash status` applies.
fn outcome_without_daemon(home: &Path, workspace: &Path) -> Outcome {
    if setup::guard_wrapper_is_installed(home)
        && external_git::warning_for(home, workspace).is_none()
    {
        Outcome::GuardOnly
    } else {
        Outcome::NotReady
    }
}

fn start_protection(ui: &mut Ui, home: &Path, workspace: &Path) -> Result<Outcome> {
    let _ = ui.running("Loading your project, please wait")?;
    let vault_root = project::vault_path(home, workspace)?;
    // A vault that vanished leaves its record behind; say what that cost.
    let vault_vanished = !vault_root.is_dir() && enrolled::exists(home, workspace)?;
    let vault = Vault::create(&vault_root)?;
    if vault.read_head()?.is_none() {
        // Do not let the daemon discover a half-enrolled vault before its
        // baseline exists; remove any stale marker first.
        project::clear_workspace(&vault_root)?;
        ui.long_step("Saving baseline snapshot", || {
            Ok(checkpoint(
                &vault,
                workspace,
                SnapshotKind::Baseline,
                Some("on".to_string()),
            )?)
        })?;
    } else if !project::is_disabled(&vault_root) {
        // The project may have been enrolled by its first guarded command.
        // `flash on` is the explicit request to protect the current workspace,
        // so capture everything now, including files the timeline skips.
        ui.long_step("Saving baseline snapshot", || {
            Ok(checkpoint(
                &vault,
                workspace,
                SnapshotKind::Baseline,
                Some("on".to_string()),
            )?)
        })?;
    }
    if project::is_disabled(&vault_root) {
        // Mark where the unprotected period ended before the marker goes, so a
        // failure here leaves protection visibly off. `undo` uses this to tell
        // a snapshot from before the gap from one after it.
        ui.long_step("Saving snapshot after protection was off", || {
            Ok(checkpoint(
                &vault,
                workspace,
                SnapshotKind::Baseline,
                Some(AFTER_OFF_LABEL.to_string()),
            )?)
        })?;
    }
    // Enroll only after the baseline exists so the daemon cannot race us with
    // a second first snapshot.
    ui.long_step("Enrolling project", || {
        project::write_workspace(&vault_root, workspace)?;
        project::enable(&vault_root)?;
        enrolled::refresh(home, workspace)
    })?;
    if vault_vanished {
        let _ = ui.styled_line(
            Tone::Warn,
            format_args!(
                "flash: this project's earlier vault was deleted; a new one was created and the earlier history is lost"
            ),
        )?;
    }
    events::record_best_effort(home, "on", Some(workspace), "");

    let request_ms = current_ms();
    if !project::daemon_is_fresh(home, request_ms, DAEMON_FRESH_MS) {
        let _ = project::clear_activation(&vault_root);
        let _ = ui.styled_line(
            Tone::Fail,
            format_args!("flash: baseline saved; watcher not active"),
        )?;
        return Ok(outcome_without_daemon(home, workspace));
    }

    project::write_activation(&vault_root, request_ms)?;
    let ready = wait_for_watcher(&vault_root, request_ms, ready_wait_ms(), ui);
    let _ = project::clear_activation(&vault_root);
    let Some(status) = ready else {
        let started = WatcherStatus::read(&vault_root)
            .ok()
            .flatten()
            .filter(|status| watcher_started_after(status, request_ms));
        if started.is_some() {
            let _ = ui.styled_line(
                Tone::Warn,
                format_args!(
                    "flash: baseline saved; watcher started, initial reconciliation not finished"
                ),
            )?;
        } else {
            let _ = ui.styled_line(
                Tone::Fail,
                format_args!("flash: baseline saved; watcher not active"),
            )?;
        }
        return Ok(Outcome::NotReady);
    };

    if let Some(error) = &status.watch_error {
        let _ = ui.styled_line(
            Tone::Warn,
            format_args!("flash: baseline saved; watcher is in scan-only mode: {error}"),
        )?;
        return Ok(Outcome::NotReady);
    }
    if let Some(error) = status
        .event_error
        .as_deref()
        .or(status.error.as_deref())
        .or(status.tracked_files_error.as_deref())
        .or(status.status_error.as_deref())
    {
        let _ = ui.styled_line(
            Tone::Warn,
            format_args!("flash: baseline saved; watcher not ready: {error}"),
        )?;
        return Ok(Outcome::NotReady);
    }
    if status.degraded || status.reconciling {
        let _ = ui.styled_line(
            Tone::Warn,
            format_args!("flash: baseline saved; watcher not ready"),
        )?;
        return Ok(Outcome::NotReady);
    }
    if external_git::warning_for(home, workspace).is_some() {
        let _ = ui.styled_line(
            Tone::Warn,
            format_args!("flash: timeline only: guarded Git commands are blocked in this checkout"),
        )?;
    } else {
        let _ = ui.styled_line(
            Tone::Ok,
            format_args!("flash: protecting {}", workspace.display()),
        )?;
    }
    Ok(Outcome::Ready)
}

fn wait_for_watcher(
    vault_root: &Path,
    request_ms: u64,
    timeout_ms: u64,
    ui: &mut Ui,
) -> Option<WatcherStatus> {
    let Some(deadline) = Instant::now().checked_add(Duration::from_millis(timeout_ms)) else {
        let _ = ui.failed("Waiting for watcher");
        return None;
    };
    let _ = ui.running("Waiting for watcher");
    loop {
        if let Ok(Some(status)) = WatcherStatus::read(vault_root)
            && watcher_started_after(&status, request_ms)
            && status
                .last_reconcile_started_ms
                .or(status.last_reconcile_ms)
                .is_some_and(|started| started >= request_ms)
            && status
                .last_reconcile_ms
                .is_some_and(|completed| completed >= request_ms)
        {
            let _ = ui.done("Waiting for watcher");
            return Some(status);
        }
        if Instant::now() >= deadline {
            let _ = ui.failed("Waiting for watcher");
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
    ready_wait_ms_from(std::env::var("FLASH_ON_WAIT_MS").ok().as_deref())
}

fn ready_wait_ms_from(value: Option<&str>) -> u64 {
    value
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value <= MAX_READY_WAIT_MS)
        .unwrap_or(DEFAULT_READY_WAIT_MS)
}

fn current_ms() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        Err(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_watcher_readiness_wait_covers_large_initial_reconciliation() {
        let default = ready_wait_ms_from(None);
        assert!(
            default >= 120_000,
            "large repositories need more than {default} ms to reconcile"
        );
        assert_eq!(default, DEFAULT_READY_WAIT_MS);
        assert_eq!(ready_wait_ms_from(Some("5000")), 5_000);
        assert_eq!(ready_wait_ms_from(Some("999999999")), DEFAULT_READY_WAIT_MS);
    }
}
