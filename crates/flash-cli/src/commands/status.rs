use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use flash_engine::{ProjectStatus, Vault, project_status};
use serde_json::{Value, json};

use crate::external_git;
use crate::json;
use crate::keeper_sync::{self, Health as KeeperHealth};
use crate::output::{Tone, Ui};
use crate::project;
use crate::time::{format_age_ms, format_utc_ms};
use crate::trust;

use super::status_headline::{Headline, headline};

pub fn run(json_output: bool) -> u8 {
    match run_status(json_output) {
        Ok(code) => code,
        Err(error) => json::emit_error(json_output, &error),
    }
}

fn run_status(json_output: bool) -> Result<u8> {
    let current = std::env::current_dir().context("read current directory")?;
    let home = trust::cli_home()?;
    super::not_protected::warn_if_removed(&home);
    let workspace = project::find_workspace_from_vault(&home, &current)?;
    let vault_root = project::vault_path(&home, &workspace)?;
    if !vault_root.is_dir() {
        let reason = match super::not_protected::lost_history(&home, &workspace) {
            Some(lost) => lost.to_string(),
            None => format!("no vault for {}", workspace.display()),
        };
        if json_output {
            let value = json!({
                "version": 1,
                "ok": true,
                "protected": false,
                "state": "not_protected",
                "exit_code": 1,
                "reason": reason,
                "workspace": json::path_value(&workspace),
                "flash_home": json::path_value(&home),
                "vault": json::path_value(&vault_root),
            });
            if !json::write_line(&value)? {
                return Ok(0);
            }
            return Ok(1);
        }
        let mut ui = Ui::detect();
        let printed = ui.styled_line(Tone::Fail, format_args!("flash: not protected: {reason}"))?;
        if !printed
            || !ui.line(format_args!("  flash home: {}", home.display()))?
            || !ui.line(format_args!("  vault: {}", vault_root.display()))?
        {
            return Ok(0);
        }
        return Ok(1);
    }
    let vault = Vault::open(&vault_root)?;
    let status = project_status(&vault, current_ms(), 5_000)?;
    let keeper = keeper_sync::health(&vault_root, vault.read_head()?);
    let guard_blocked = external_git::warning_for(&home, &workspace).is_some();
    let guard_installed = crate::setup::guard_wrapper_is_installed(&home)
        || crate::setup::system_wrapper_is_installed();
    let daemon_running = crate::service::daemon_is_fresh(&home);
    let headline = headline(
        &status,
        project::is_disabled(&vault_root),
        guard_blocked,
        guard_installed,
        daemon_running,
    );
    // The warnings stay under the headline: one says what is blocked and what
    // the vault still covers, the other says Git ran outside the wrapper.
    let mut warnings: Vec<String> = Vec::new();
    if let Some(warning) = external_git::warning_for(&home, &workspace) {
        warnings.push(warning.to_string());
    }
    if let Some(warning) = crate::backfill::warning(&vault_root, daemon_running) {
        warnings.push(warning);
    }
    if let Some(warning) = super::lost_repository::warning(&vault, &workspace) {
        warnings.push(warning);
    }
    if let Some(warning) = crate::bypass::warning(&vault, &workspace) {
        warnings.push(warning);
    }
    if json_output {
        let mut value = status_json(
            &status,
            &headline,
            guard_blocked,
            &workspace,
            &home,
            &vault_root,
            &warnings,
        );
        value["keeper_copy"] = keeper_json(&keeper);
        if !json::write_line(&value)? {
            return Ok(0);
        }
        return Ok(headline.exit_code());
    }
    if !print_status(&status, &headline, &warnings, &home, &vault_root, &keeper)? {
        return Ok(0);
    }
    Ok(headline.exit_code())
}

fn status_json(
    status: &ProjectStatus,
    headline: &Headline,
    guard_blocked: bool,
    workspace: &std::path::Path,
    home: &std::path::Path,
    vault_root: &std::path::Path,
    warnings: &[String],
) -> Value {
    json!({
        "version": 1,
        "ok": true,
        "protected": headline.is_protected(),
        "state": headline.state(),
        "exit_code": headline.exit_code(),
        "reason": headline.reason(),
        "guard_blocked": guard_blocked,
        "warnings": warnings,
        "workspace": json::path_value(workspace),
        "flash_home": json::path_value(home),
        "vault": json::path_value(vault_root),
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

fn keeper_json(keeper: &KeeperHealth) -> Value {
    json!({
        "configured": keeper.configured,
        "last_snapshot_id": keeper.record.snapshot.map(|id| id.to_hex()),
        "last_success_ms": keeper.record.copied_at_ms,
        "behind": keeper.behind,
        "redirected": keeper.redirected,
        "error": keeper.config_error.as_deref()
            .or(keeper.status_error.as_deref())
            .or(keeper.connection_error.as_deref())
            .or(keeper.record.error.as_deref()),
    })
}

fn print_status(
    status: &ProjectStatus,
    headline: &Headline,
    warnings: &[String],
    home: &std::path::Path,
    vault_root: &std::path::Path,
    keeper: &KeeperHealth,
) -> Result<bool> {
    let mut ui = Ui::detect();
    if !ui.styled_line(headline.tone(), format_args!("{}", headline.line()))? {
        return Ok(false);
    }
    for warning in warnings {
        if !ui.styled_line(Tone::Warn, format_args!("  warning: {warning}"))? {
            return Ok(false);
        }
    }
    if !ui.line(format_args!("  flash home: {}", home.display()))?
        || !ui.line(format_args!("  vault: {}", vault_root.display()))?
    {
        return Ok(false);
    }
    if !print_keeper(&mut ui, keeper)? {
        return Ok(false);
    }
    match status.last_snapshot_ms {
        Some(last) => {
            let age = format_age_ms(current_ms().saturating_sub(last));
            if !ui.line(format_args!(
                "  last snapshot: {} ({age} ago)",
                format_utc_ms(last)
            ))? {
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

fn print_keeper(ui: &mut Ui, keeper: &KeeperHealth) -> Result<bool> {
    if let Some(error) = &keeper.config_error {
        if !ui.styled_line(Tone::Warn, format_args!("  keeper configuration: {error}"))? {
            return Ok(false);
        }
    } else if keeper.configured {
        if !ui.line(format_args!("  keeper copy: configured"))? {
            return Ok(false);
        }
    } else if !ui.line(format_args!("  keeper copy: not configured"))? {
        return Ok(false);
    }
    if let Some(id) = keeper.record.snapshot {
        let at = keeper.record.copied_at_ms.map_or_else(
            || "time unknown".to_owned(),
            |time| {
                let age = format_age_ms(current_ms().saturating_sub(time));
                format!("{} ({age} ago)", format_utc_ms(time))
            },
        );
        if !ui.line(format_args!("  last keeper copy: {id} at {at}"))? {
            return Ok(false);
        }
    } else if keeper.configured
        && !ui.styled_line(Tone::Warn, format_args!("  last keeper copy: none yet"))?
    {
        return Ok(false);
    }
    if keeper.behind
        && !ui.styled_line(
            Tone::Warn,
            format_args!("  keeper copy: behind the newest local snapshot"),
        )?
    {
        return Ok(false);
    }
    if keeper.redirected
        && !ui.styled_line(
            Tone::Warn,
            format_args!(
                "  keeper copy: configured endpoint differs from the last successful copy"
            ),
        )?
    {
        return Ok(false);
    }
    if let Some(error) = keeper
        .status_error
        .as_ref()
        .or(keeper.connection_error.as_ref())
        .or(keeper.record.error.as_ref())
        && !ui.styled_line(Tone::Warn, format_args!("  keeper copy error: {error}"))?
    {
        return Ok(false);
    }
    Ok(true)
}

fn current_ms() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        Err(_) => 0,
    }
}
