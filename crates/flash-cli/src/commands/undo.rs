use anyhow::{Context, Result};
use flash_engine::{Vault, latest_guard_snapshot, preview_restore, restore_in_place};

use crate::output::{Tone, Ui};
use crate::project;

use super::prompt::{confirm, print_preview};

/// Run `flash undo`.
pub fn run(yes: bool) -> u8 {
    match run_undo(yes) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flash: {error}");
            1
        }
    }
}

fn run_undo(yes: bool) -> Result<()> {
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
    let guard =
        latest_guard_snapshot(&vault)?.context("no guarded command is available to undo")?;
    let preview = preview_restore(&vault, guard, &workspace, true)?;
    if preview.changes.is_empty() {
        let _ = ui.styled_line(Tone::Normal, format_args!("flash: nothing to undo"))?;
        return Ok(());
    }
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
    Ok(())
}
