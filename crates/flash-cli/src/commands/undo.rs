use anyhow::{Context, Result, bail};
use flash_engine::{
    ObjectId, RestorePreview, Vault, earlier_guard_snapshots, latest_guard_snapshot,
    preview_restore,
};
use serde_json::json;

use crate::json;
use crate::output::{Tone, Ui};
use crate::project;
use crate::time::format_age_ms;
use crate::trust;

use super::prompt::{confirm, print_preview};
use super::undo_pair::{PairedUndo, restore_both};
use super::undo_removals;
use super::undo_skip::{drop_unchanged, guard_is_read_only};
use super::undo_snapshot::{GuardInfo, stale_message, unprotected_boundary};
use super::undo_warn;

/// Guarded commands this close together are treated as one burst worth pointing out.
const EARLIER_GUARD_WINDOW_MS: u64 = 10 * 60 * 1000;
/// Earlier guarded commands listed before the rest are left to `flash log`.
const EARLIER_GUARD_LISTED: usize = 3;

struct UndoTarget {
    guard: ObjectId,
    info: GuardInfo,
    paired: Option<PairedUndo>,
    preview: RestorePreview,
    skipped: Option<GuardInfo>,
}

fn select_undo_target(
    home: &std::path::Path,
    vault: &Vault,
    workspace: &std::path::Path,
    force: bool,
) -> Result<UndoTarget> {
    let latest =
        latest_guard_snapshot(vault)?.context("no guarded command is available to undo")?;
    let now_ms = now_ms();
    let latest_info = GuardInfo::read(vault, latest, now_ms)?;
    let latest_paired = PairedUndo::plan(home, vault, workspace, latest, force)?;
    let latest_preview = preview_restore(vault, latest, workspace, true)?;
    let latest_empty =
        latest_preview.changes.is_empty() && latest_paired.as_ref().is_none_or(PairedUndo::is_noop);
    if !latest_empty || !guard_is_read_only(latest_info.label.as_deref()) {
        return Ok(UndoTarget {
            guard: latest,
            info: latest_info,
            paired: latest_paired,
            preview: latest_preview,
            skipped: None,
        });
    }
    let latest_root = vault.read_snapshot(latest)?.root;
    for earlier in earlier_guard_snapshots(vault, latest, EARLIER_GUARD_WINDOW_MS)? {
        let candidate_info = GuardInfo::read(vault, earlier.id, now_ms)?;
        // The same files as `latest`, so its preview is empty too.
        if earlier.snapshot.root == latest_root
            && guard_is_read_only(candidate_info.label.as_deref())
        {
            continue;
        }
        let candidate_paired = PairedUndo::plan(home, vault, workspace, earlier.id, force)?;
        let candidate_preview = preview_restore(vault, earlier.id, workspace, true)?;
        let candidate_empty = candidate_preview.changes.is_empty()
            && candidate_paired.as_ref().is_none_or(PairedUndo::is_noop);
        if !candidate_empty {
            return Ok(UndoTarget {
                guard: earlier.id,
                info: candidate_info,
                paired: candidate_paired,
                preview: candidate_preview,
                skipped: Some(latest_info),
            });
        }
        if !guard_is_read_only(candidate_info.label.as_deref()) {
            break;
        }
    }
    Ok(UndoTarget {
        guard: latest,
        info: latest_info,
        paired: latest_paired,
        preview: latest_preview,
        skipped: None,
    })
}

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
    super::not_protected::warn_if_removed(&home);
    let workspace = project::find_workspace_from_vault(&home, &current)?;
    let vault = Vault::open(&project::vault_path(&home, &workspace)?)
        .with_context(|| super::not_protected::message(&home, &workspace))?;
    let target = select_undo_target(&home, &vault, &workspace, force)?;
    let guard = target.guard;
    let info = target.info;
    let paired = target.paired;
    let preview = target.preview;
    let now_ms = now_ms();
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
                "warnings": [undo_warn::NOTHING],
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
            let _ = ui.styled_line(Tone::Warn, format_args!("flash: {}", undo_warn::NOTHING))?;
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
    let git_elsewhere = paired.as_ref().map_or(0, PairedUndo::admin_change_count);
    let warnings = undo_warn::warnings(&workspace, &preview, git_elsewhere);
    // Found before anything changes. When there are any, `--yes` is not enough.
    let removals = undo_removals::find(&vault, guard, &workspace, &preview, paired.as_ref())?;
    if json_output {
        if !yes {
            bail!("undo with --json requires --yes");
        }
        if !removals.is_empty() && !undo_removals::ask(&removals)? {
            bail!("undo cancelled; nothing was changed");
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
            "warnings": warnings,
        });
        info.add_to_json(&mut value);
        if let Some(skipped) = &target.skipped {
            value["skipped_snapshot_id"] = json!(skipped.id.to_hex());
            value["skipped_snapshot_label"] = json!(skipped.label);
        }
        if let Some(paired) = &paired {
            paired.add_to_json(&mut value, shared.as_ref());
        }
        let _ = json::write_line(&value)?;
        return Ok(());
    }
    if let Some(skipped) = &target.skipped {
        let _ = ui.styled_line(
            Tone::Muted,
            format_args!(
                "flash: the last guarded command ({}) changed nothing; reversing the previous guarded command",
                skipped.label_text()
            ),
        )?;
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
    // After the file list, so that it is next to the question.
    for warning in &warnings {
        let _ = ui.styled_line(Tone::Warn, format_args!("flash: warning: {warning}"))?;
    }
    let approved = if removals.is_empty() {
        yes || confirm()?
    } else {
        undo_removals::ask(&removals)?
    };
    if !approved {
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
    let mut earlier = earlier_guard_snapshots(vault, guard, EARLIER_GUARD_WINDOW_MS)?;
    drop_unchanged(vault.read_snapshot(guard)?.root, &mut earlier);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_guard_labels_are_recognised() {
        assert!(guard_is_read_only(Some("guard: git status")));
        assert!(guard_is_read_only(Some(
            "guard: git -c color.ui=always log"
        )));
        assert!(guard_is_read_only(Some("guard: git diff --stat [paired]")));
        assert!(guard_is_read_only(Some("guard: git apply --check p")));
        assert!(!guard_is_read_only(Some("guard: git apply p")));
        assert!(!guard_is_read_only(Some(
            "guard: git apply --stat --apply p"
        )));
        assert!(!guard_is_read_only(Some("guard: git reset --hard")));
        assert!(!guard_is_read_only(Some("guard: git branch -D feature")));
        assert!(!guard_is_read_only(Some("guard: alias")));
        assert!(!guard_is_read_only(None));
    }
}
