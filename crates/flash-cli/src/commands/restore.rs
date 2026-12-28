use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use flash_engine::{
    ObjectId, Vault, preview_restore_filtered, restore_in_place_filtered,
    restore_to_new_dir_filtered, snapshot_at_or_before,
};
use serde_json::json;

use crate::identity;
use crate::json;
use crate::output::{Tone, Ui};
use crate::project;
use crate::time::parse_at_ms;
use crate::trust;

use super::prompt::{confirm, print_preview};
use super::restore_note::paired_note;
use super::snapshot_id;

#[allow(clippy::too_many_arguments)]
pub fn run(
    targets: &[OsString],
    at: Option<&str>,
    to: Option<&Path>,
    in_place: bool,
    exact: bool,
    yes: bool,
    json_output: bool,
) -> u8 {
    match run_restore(targets, at, to, in_place, exact, yes, json_output) {
        Ok(()) => 0,
        Err(error) => json::emit_error(json_output, &error),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_restore(
    targets: &[OsString],
    at: Option<&str>,
    to: Option<&Path>,
    in_place: bool,
    exact: bool,
    yes: bool,
    json_output: bool,
) -> Result<()> {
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

    let (id, paths) = resolve_snapshot(&vault, targets, at)?;
    let note = paired_note(&vault, id);
    match (to, in_place) {
        (Some(target), false) => {
            if !json_output {
                print_note(&mut ui, note.as_deref())?;
                ui.long_step("Restoring snapshot", || {
                    restore_to_new_dir_filtered(&vault, id, target, &paths)?;
                    Ok(())
                })?;
                let _ = ui.styled_line(
                    Tone::Ok,
                    format_args!("flash: restored {id} into {}", target.display()),
                )?;
            } else {
                restore_to_new_dir_filtered(&vault, id, target, &paths)?;
                let value = json!({
                    "version": 1,
                    "ok": true,
                    "snapshot_id": id.to_hex(),
                    "in_place": false,
                    "exact": exact,
                    "to": json::path_value(target),
                    "paired": note.is_some(),
                    "note": note,
                    "restored": null,
                    "removed": null,
                    "pre_restore_snapshot": null,
                });
                let _ = json::write_line(&value)?;
            }
        }
        (Some(_), true) => bail!("choose either --to or --in-place, not both"),
        (None, _) => {
            let preview = preview_restore_filtered(&vault, id, &workspace, exact, &paths)?;
            if preview.changes.is_empty() {
                if json_output {
                    let value = json!({
                        "version": 1,
                        "ok": true,
                        "snapshot_id": id.to_hex(),
                        "in_place": true,
                        "exact": exact,
                        "to": null,
                        "paired": note.is_some(),
                        "note": note,
                        "nothing_to_restore": true,
                        "restored": [],
                        "removed": [],
                        "pre_restore_snapshot": null,
                    });
                    let _ = json::write_line(&value)?;
                } else {
                    let _ =
                        ui.styled_line(Tone::Normal, format_args!("flash: nothing to restore"))?;
                }
                return Ok(());
            }
            if json_output {
                if !yes {
                    bail!("restore with --json requires --yes");
                }
                let report = identity::keep_git_link(&workspace, || {
                    restore_in_place_filtered(&vault, id, &workspace, exact, &paths)
                })??;
                let value = json!({
                    "version": 1,
                    "ok": true,
                    "snapshot_id": id.to_hex(),
                    "in_place": true,
                    "exact": exact,
                    "to": null,
                    "paired": note.is_some(),
                    "note": note,
                    "nothing_to_restore": false,
                    "restored": json::paths_value(&report.restored),
                    "removed": json::paths_value(&report.removed),
                    "pre_restore_snapshot": report.pre_restore_snapshot.to_hex(),
                });
                let _ = json::write_line(&value)?;
                return Ok(());
            }
            print_note(&mut ui, note.as_deref())?;
            if vault
                .read_snapshot(id)
                .is_ok_and(|snapshot| flash_engine::backfill::is_source_only(&snapshot))
            {
                print_note(&mut ui, Some(SOURCE_ONLY_NOTE))?;
            }
            if !print_preview(&preview)? {
                return Ok(());
            }
            if !yes && !confirm()? {
                let _ = ui.styled_line(Tone::Muted, format_args!("flash: restore cancelled"))?;
                return Ok(());
            }
            let report = ui.long_step("Restoring snapshot", || {
                Ok(identity::keep_git_link(&workspace, || {
                    restore_in_place_filtered(&vault, id, &workspace, exact, &paths)
                })??)
            })?;
            let _ = ui.styled_line(
                Tone::Ok,
                format_args!(
                    "flash: restored {} path(s); pre-restore snapshot {}",
                    report.restored.len(),
                    report.pre_restore_snapshot
                ),
            )?;
        }
    }
    Ok(())
}

const SOURCE_ONLY_NOTE: &str =
    "this snapshot holds source only; dependency and build folders are left as they are";

/// Said before anything is changed, so a person confirming sees it first.
fn print_note(ui: &mut Ui, note: Option<&str>) -> Result<()> {
    if let Some(note) = note {
        let _ = ui.styled_line(Tone::Warn, format_args!("flash: note: {note}"))?;
    }
    Ok(())
}

fn resolve_snapshot(
    vault: &Vault,
    targets: &[OsString],
    at: Option<&str>,
) -> Result<(ObjectId, Vec<PathBuf>)> {
    match at {
        Some(time) => {
            let time_ms = parse_at_ms(time)?;
            let id = snapshot_at_or_before(vault, time_ms)?.with_context(|| {
                format!("no snapshot at or before {time}; run `flash log` to see snapshot times")
            })?;
            let paths = targets.iter().map(PathBuf::from).collect();
            Ok((id, paths))
        }
        None => {
            let Some((snapshot, paths)) = targets.split_first() else {
                bail!("provide a snapshot id or --at TIME; run `flash log` to see snapshots");
            };
            let text = snapshot
                .to_str()
                .context("snapshot id is not valid UTF-8")?;
            let id = snapshot_id::resolve(vault, text)?;
            let paths = paths.iter().map(PathBuf::from).collect();
            Ok((id, paths))
        }
    }
}
