use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use flash_engine::{
    ObjectId, Vault, preview_restore_filtered, restore_in_place_filtered,
    restore_to_new_dir_filtered, snapshot_at_or_before,
};

use crate::output::{Tone, Ui};
use crate::project;
use crate::time::parse_time_ms;

use super::prompt::{confirm, print_preview};

pub fn run(
    targets: &[OsString],
    at: Option<&str>,
    to: Option<&Path>,
    in_place: bool,
    exact: bool,
    yes: bool,
) -> u8 {
    match run_restore(targets, at, to, in_place, exact, yes) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flash: {error}");
            1
        }
    }
}

fn run_restore(
    targets: &[OsString],
    at: Option<&str>,
    to: Option<&Path>,
    in_place: bool,
    exact: bool,
    yes: bool,
) -> Result<()> {
    let mut ui = Ui::detect();
    let current = std::env::current_dir().context("read current directory")?;
    let home = project::flash_home()?;
    let workspace = project::find_workspace_from_vault(&home, &current)?;
    let vault = Vault::open(&project::vault_path(&home, &workspace)?).with_context(|| {
        format!(
            "project {} is not protected; run `flash on` there",
            workspace.display()
        )
    })?;

    let (id, paths) = resolve_snapshot(&vault, targets, at)?;
    match (to, in_place) {
        (Some(target), false) => {
            ui.step("Restoring snapshot", || {
                restore_to_new_dir_filtered(&vault, id, target, &paths)?;
                Ok(())
            })?;
            let _ = ui.styled_line(
                Tone::Ok,
                format_args!("flash: restored {id} into {}", target.display()),
            )?;
        }
        (Some(_), true) => bail!("choose either --to or --in-place, not both"),
        (None, _) => {
            let preview = preview_restore_filtered(&vault, id, &workspace, exact, &paths)?;
            if preview.changes.is_empty() {
                let _ = ui.styled_line(Tone::Normal, format_args!("flash: nothing to restore"))?;
                return Ok(());
            }
            if !print_preview(&preview)? {
                return Ok(());
            }
            if !yes && !confirm()? {
                let _ = ui.styled_line(Tone::Muted, format_args!("flash: restore cancelled"))?;
                return Ok(());
            }
            let report = ui.step("Restoring snapshot", || {
                Ok(restore_in_place_filtered(
                    &vault, id, &workspace, exact, &paths,
                )?)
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

fn resolve_snapshot(
    vault: &Vault,
    targets: &[OsString],
    at: Option<&str>,
) -> Result<(ObjectId, Vec<PathBuf>)> {
    match at {
        Some(time) => {
            let time_ms = parse_time_ms(time)?;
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
            let id = ObjectId::from_hex(text).context("parse snapshot id")?;
            let paths = paths.iter().map(PathBuf::from).collect();
            Ok((id, paths))
        }
    }
}
