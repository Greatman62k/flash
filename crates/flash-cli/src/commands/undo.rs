use anyhow::{Context, Result, bail};
use flash_engine::{
    ObjectId, Vault, earlier_guard_snapshots, latest_guard_snapshot, preview_restore,
    restore_in_place,
};
use serde_json::json;

use crate::json;
use crate::output::{Tone, Ui};
use crate::project;
use crate::time::format_age_ms;
use crate::trust;

use super::prompt::{confirm, print_preview};
use super::undo_snapshot::{GuardInfo, stale_message, unprotected_boundary};

/// Guarded commands this close together are treated as one burst worth pointing out.
const EARLIER_GUARD_WINDOW_MS: u64 = 10 * 60 * 1000;
/// Earlier guarded commands listed before the rest are left to `flash log`.
const EARLIER_GUARD_LISTED: usize = 3;

/// Run `flash undo`.
pub fn run(yes: bool, json_output: bool, force: bool) -> u8 {
    match run_undo(yes, json_output, force) {
        Ok(()) => 0,
        Err(error) => json::emit_error(json_output, &error),
    }
}

fn run_undo(yes: bool, json_output: bool, force: bool) -> Result<()> {
    let mut ui = Ui::detect();
    let current = std::env::current_dir().context("read current directory")?;
    let home = trust::cli_home()?;
    let workspace = project::find_workspace_from_vault(&home, &current)?;
    let vault = Vault::open(&project::vault_path(&home, &workspace)?).with_context(|| {
        format!(
            "project {} is not protected; run `flash on` there",
            workspace.display()
        )
    })?;
    let guard =
        latest_guard_snapshot(&vault)?.context("no guarded command is available to undo")?;
    let now_ms = now_ms();
    let info = GuardInfo::read(&vault, guard, now_ms)?;
    let preview = preview_restore(&vault, guard, &workspace, true)?;
    if preview.changes.is_empty() {
        if json_output {
            let mut value = json!({
                "version": 1,
                "ok": true,
                "snapshot_id": guard.to_hex(),
                "nothing_to_undo": true,
                "restored": [],
                "removed": [],
                "pre_restore_snapshot": null,
            });
            info.add_to_json(&mut value);
            let _ = json::write_line(&value)?;
        } else {
            let _ = ui.styled_line(Tone::Normal, format_args!("flash: nothing to undo"))?;
            let _ = ui.styled_line(
                Tone::Muted,
                format_args!("  last guarded command: {}", info.summary()),
            )?;
            print_earlier_guard_hint(&mut ui, &vault, guard);
        }
        return Ok(());
    }
    if !force && let Some(boundary) = unprotected_boundary(&vault, guard)? {
        bail!(
            "{}",
            stale_message(
                &info,
                &boundary,
                now_ms,
                crate::guard::hint::caller_is_interactive(),
            )
        );
    }
    if json_output {
        if !yes {
            bail!("undo with --json requires --yes");
        }
        let report = restore_in_place(&vault, guard, &workspace, true)?;
        let mut value = json!({
            "version": 1,
            "ok": true,
            "snapshot_id": guard.to_hex(),
            "nothing_to_undo": false,
            "restored": json::paths_value(&report.restored),
            "removed": json::paths_value(&report.removed),
            "pre_restore_snapshot": report.pre_restore_snapshot.to_hex(),
        });
        info.add_to_json(&mut value);
        let _ = json::write_line(&value)?;
        return Ok(());
    }
    // Shown in every mode, `--yes` included: the person should see which
    // command is being reversed and how old it is, not only a file list.
    let _ = ui.styled_line(
        Tone::Normal,
        format_args!("flash: undoing {}", info.summary()),
    )?;
    if !print_preview(&preview)? {
        return Ok(());
    }
    if !yes && !confirm()? {
        let _ = ui.styled_line(Tone::Muted, format_args!("flash: undo cancelled"))?;
        return Ok(());
    }
    let report = ui.step("Restoring guard snapshot", || {
        Ok(restore_in_place(&vault, guard, &workspace, true)?)
    })?;
    let _ = ui.styled_line(
        Tone::Ok,
        format_args!(
            "flash: restored {} path(s); pre-restore snapshot {}",
            report.restored.len(),
            report.pre_restore_snapshot
        ),
    )?;
    print_earlier_guard_hint(&mut ui, &vault, guard);
    Ok(())
}

/// `undo` reverses only the last guarded command, and running it again says
/// "nothing to undo". Point at earlier guarded commands from the same burst so
/// that is not a dead end. This is advice printed after the work is done, so a
/// failure to look up history is not allowed to fail the undo.
fn print_earlier_guard_hint(ui: &mut Ui, vault: &Vault, guard: ObjectId) {
    let _ = try_print_earlier_guard_hint(ui, vault, guard);
}

fn try_print_earlier_guard_hint(ui: &mut Ui, vault: &Vault, guard: ObjectId) -> Result<()> {
    let earlier = earlier_guard_snapshots(vault, guard, EARLIER_GUARD_WINDOW_MS)?;
    if earlier.is_empty() {
        return Ok(());
    }
    let guard_time = vault.read_snapshot(guard)?.time_ms;
    let (noun, verb) = if earlier.len() == 1 {
        ("command", "is")
    } else {
        ("commands", "are")
    };
    if !ui.styled_line(
        Tone::Muted,
        format_args!(
            "flash: undo reverses only the last guarded command; {} earlier guarded {noun} {verb} still saved:",
            earlier.len()
        ),
    )? {
        return Ok(());
    }
    for entry in earlier.iter().take(EARLIER_GUARD_LISTED) {
        let label = entry.snapshot.label.as_deref().unwrap_or("guard");
        let age = format_age_ms(guard_time.saturating_sub(entry.snapshot.time_ms));
        if !ui.styled_line(
            Tone::Muted,
            format_args!("  {label} ({age} earlier): flash restore {}", entry.id),
        )? {
            return Ok(());
        }
    }
    if earlier.len() > EARLIER_GUARD_LISTED {
        let more = earlier.len() - EARLIER_GUARD_LISTED;
        ui.styled_line(
            Tone::Muted,
            format_args!("  ...and {more} more; see `flash log`"),
        )?;
    }
    Ok(())
}

fn now_ms() -> u64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        Err(_) => 0,
    }
}
