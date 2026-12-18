use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use flash_engine::{ProjectStatus, Vault, project_status};
use serde_json::{Value, json};

use crate::json;
use crate::output::{Tone, Ui};
use crate::project;

pub fn run(json_output: bool) -> u8 {
    match run_status(json_output) {
        Ok(code) => code,
        Err(error) => json::emit_error(json_output, &error),
    }
}

fn run_status(json_output: bool) -> Result<u8> {
    let current = std::env::current_dir().context("read current directory")?;
    let home = project::flash_home()?;
    let workspace = project::find_workspace_from_vault(&home, &current)?;
    let vault_root = project::vault_path(&home, &workspace)?;
    if !vault_root.is_dir() {
        if json_output {
            let value = json!({
                "version": 1,
                "ok": true,
                "protected": false,
                "reason": format!("no vault for {}", workspace.display()),
                "workspace": json::path_value(&workspace),
            });
            if !json::write_line(&value)? {
                return Ok(0);
            }
            return Ok(1);
        }
        let mut ui = Ui::detect();
        let printed = ui.styled_line(
            Tone::Fail,
            format_args!("flash: not protected: no vault for {}", workspace.display()),
        )?;
        return Ok(if printed { 1 } else { 0 });
    }
    let vault = Vault::open(&vault_root)?;
    let mut status = project_status(&vault, current_ms(), 5_000)?;
    if project::is_disabled(&vault_root) {
        status.protected = false;
        status.reason = Some("protection is off; run `flash on` to re-enable it".to_string());
    }
    if json_output {
        let value = status_json(&status, &workspace);
        if !json::write_line(&value)? {
            return Ok(0);
        }
        return Ok(if status.protected { 0 } else { 1 });
    }
    if !print_status(&status)? {
        return Ok(0);
    }
    Ok(if status.protected { 0 } else { 1 })
}

fn status_json(status: &ProjectStatus, workspace: &std::path::Path) -> Value {
    json!({
        "version": 1,
        "ok": true,
        "protected": status.protected,
        "reason": status.reason.as_deref(),
        "workspace": json::path_value(workspace),
        "last_snapshot_ms": status.last_snapshot_ms,
        "last_check_age_ms": status.last_check_age_ms,
        "capture_lag_ms": status.capture_lag_ms,
        "pending": status.pending,
        "last_capture_ms": status.last_capture_ms,
        "last_reconcile_ms": status.last_reconcile_ms,
        "degraded": status.degraded,
        "event_error": status.event_error.as_deref(),
        "save_error": status.save_error.as_deref(),
        "watch_error": status.watch_error.as_deref(),
        "tracked_files_error": status.tracked_files_error.as_deref(),
        "status_error": status.status_error.as_deref(),
        "disk_bytes": status.disk_bytes,
        "free_bytes": status.free_bytes,
        "low_disk": status.low_disk,
        "skipped_files": json::paths_value(&status.skipped_files),
    })
}

fn print_status(status: &ProjectStatus) -> Result<bool> {
    let mut ui = Ui::detect();
    if status.protected {
        if !ui.styled_line(Tone::Ok, format_args!("flash: protected"))? {
            return Ok(false);
        }
    } else if !ui.styled_line(
        Tone::Fail,
        format_args!(
            "flash: not protected: {}",
            status.reason.as_deref().unwrap_or("unknown")
        ),
    )? {
        return Ok(false);
    }
    match status.last_snapshot_ms {
        Some(last) => {
            if !ui.line(format_args!("  last snapshot: {last} ms"))? {
                return Ok(false);
            }
        }
        None => {
            if !ui.line(format_args!("  last snapshot: none"))? {
                return Ok(false);
            }
        }
    }
    if !ui.line(format_args!(
        "  last check age: {:.1}s",
        status.last_check_age_ms as f64 / 1000.0
    ))? {
        return Ok(false);
    }
    if let Some(capture_lag_ms) = status.capture_lag_ms {
        if !ui.styled_line(
            Tone::Warn,
            format_args!(
                "  capture lag: {:.1}s (pending)",
                capture_lag_ms as f64 / 1000.0
            ),
        )? {
            return Ok(false);
        }
    } else if status.pending
        && !ui.styled_line(Tone::Warn, format_args!("  capture lag: unknown (pending)"))?
    {
        return Ok(false);
    }
    if let Some(event_error) = &status.event_error
        && !ui.styled_line(
            Tone::Fail,
            format_args!("  last watcher error: {event_error}"),
        )?
    {
        return Ok(false);
    }
    if let Some(save_error) = &status.save_error
        && !ui.styled_line(Tone::Fail, format_args!("  last save error: {save_error}"))?
    {
        return Ok(false);
    }
    if let Some(error) = &status.watch_error
        && !ui.styled_line(Tone::Warn, format_args!("  watch limit: {error}"))?
    {
        return Ok(false);
    }
    if let Some(error) = &status.tracked_files_error
        && !ui.styled_line(Tone::Warn, format_args!("  tracked files error: {error}"))?
    {
        return Ok(false);
    }
    if let Some(error) = &status.status_error
        && !ui.styled_line(Tone::Fail, format_args!("  watcher status error: {error}"))?
    {
        return Ok(false);
    }
    if !ui.line(format_args!(
        "  disk used: {} MiB",
        status.disk_bytes / (1024 * 1024)
    ))? {
        return Ok(false);
    }
    if !ui.line(format_args!(
        "  disk free: {} MiB",
        status.free_bytes / (1024 * 1024)
    ))? {
        return Ok(false);
    }
    if status.skipped_files.is_empty() {
        if !ui.line(format_args!("  skipped files: none"))? {
            return Ok(false);
        }
    } else {
        if !ui.styled_line(
            Tone::Warn,
            format_args!("  skipped files: {}", status.skipped_files.len()),
        )? {
            return Ok(false);
        }
        for path in &status.skipped_files {
            if !ui.line(format_args!("    {}", path.display()))? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn current_ms() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        Err(_) => 0,
    }
}
