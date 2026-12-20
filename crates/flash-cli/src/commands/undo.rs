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
use super::undo_pair::{PairedUndo, SharedReport};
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
    // A guard snapshot taken in a linked worktree has a partner in the main
    // repository's vault. Planning refuses (or, with --force, records what it
    // skips) before anything is changed.
    let paired = PairedUndo::plan(&home, &vault, &workspace, guard, force)?;
    let preview = preview_restore(&vault, guard, &workspace, true)?;
    if preview.changes.is_empty() && paired.as_ref().is_none_or(PairedUndo::is_noop) {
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
            if let Some(paired) = &paired {
                paired.add_to_json(&mut value, None);
            }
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
        let (report, shared) = restore_both(&vault, guard, &workspace, paired.as_ref())?;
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
        if let Some(paired) = &paired {
            paired.add_to_json(&mut value, shared.as_ref());
        }
        let _ = json::write_line(&value)?;
        return Ok(());
    }
    // Shown in every mode, `--yes` included: the person should see which
    // command is being reversed and how old it is, not only a file list.
    let _ = ui.styled_line(
        Tone::Normal,
        format_args!("flash: undoing {}", info.summary()),
    )?;
    if let Some(paired) = &paired {
        print_pair_plan(&mut ui, paired)?;
    }
    if !print_preview(&preview)? {
        return Ok(());
    }
    if !yes && !confirm()? {
        let _ = ui.styled_line(Tone::Muted, format_args!("flash: undo cancelled"))?;
        return Ok(());
    }
    let (report, shared) = ui.long_step("Restoring guard snapshot", || {
        restore_both(&vault, guard, &workspace, paired.as_ref())
    })?;
    let _ = ui.styled_line(
        Tone::Ok,
        format_args!(
            "flash: restored {} path(s); pre-restore snapshot {}",
            report.restored.len(),
            report.pre_restore_snapshot
        ),
    )?;
    if let Some(shared) = &shared {
        let _ = ui.styled_line(
            Tone::Ok,
            format_args!(
                "flash: also put back {} branch head(s) and {} path(s) of the main repository's record of this worktree{}",
                shared.refs.len(),
                shared.admin_restored + shared.admin_removed,
                shared
                    .partner_pre_restore
                    .map(|id| format!("; main repository pre-restore snapshot {id}"))
                    .unwrap_or_default()
            ),
        )?;
    }
    print_earlier_guard_hint(&mut ui, &vault, guard);
    Ok(())
}

/// Restore the shared side of a pair (branch heads, the main repository's
/// record of the worktree), then this worktree's files. Two operations, not
/// one: a failure of the second says the first was done.
fn restore_both(
    vault: &Vault,
    guard: ObjectId,
    workspace: &std::path::Path,
    paired: Option<&PairedUndo>,
) -> Result<(flash_engine::RestoreReport, Option<SharedReport>)> {
    let shared = paired.map(PairedUndo::restore_shared_side).transpose()?;
    match restore_in_place(vault, guard, workspace, true) {
        Ok(report) => Ok((report, shared)),
        Err(error) => match &shared {
            None => Err(error.into()),
            Some(shared) => Err(anyhow::Error::new(error).context(format!(
                "this worktree's files were not restored, but the shared side already was ({} branch head(s), {} path(s) of the main repository's record{}); the two checkouts may now disagree",
                shared.refs.len(),
                shared.admin_restored + shared.admin_removed,
                shared
                    .partner_pre_restore
                    .map(|id| format!("; main repository pre-restore snapshot {id}"))
                    .unwrap_or_default()
            ))),
        },
    }
}

fn print_pair_plan(ui: &mut Ui, paired: &PairedUndo) -> Result<()> {
    if let Some(partner) = paired.partner_snapshot() {
        let _ = ui.styled_line(
            Tone::Muted,
            format_args!(
                "  paired with main repository snapshot {partner}: {} path(s) of this worktree's Git state",
                paired.admin_change_count()
            ),
        )?;
    }
    for line in paired.ref_lines() {
        let _ = ui.styled_line(Tone::Muted, format_args!("  branch {line}"))?;
    }
    for skipped in &paired.skipped {
        let _ = ui.styled_line(Tone::Warn, format_args!("  not restored: {skipped}"))?;
    }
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
