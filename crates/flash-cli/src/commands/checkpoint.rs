use anyhow::{Context, Result};
use flash_engine::{SnapshotKind, Vault, checkpoint};

use crate::output::{Tone, Ui};
use crate::progress_line;
use crate::project;
use crate::trust;

pub fn run() -> u8 {
    match run_checkpoint() {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flash: {error}");
            1
        }
    }
}

fn run_checkpoint() -> Result<()> {
    let mut ui = Ui::detect();
    let current = std::env::current_dir().context("read current directory")?;
    let home = trust::cli_home()?;
    let workspace = project::find_workspace_from_vault(&home, &current)?;
    let vault_root = project::vault_path(&home, &workspace)?;
    let vault = Vault::open(&vault_root).with_context(|| {
        format!(
            "project {} is not protected; run `flash on` there",
            workspace.display()
        )
    })?;
    // Only a mark from before this save is covered by it.
    let was_pending = crate::backfill::is_pending(&vault_root);
    let id = ui.long_step("Saving checkpoint", || {
        Ok(progress_line::watch("saving the checkpoint", || {
            checkpoint(
                &vault,
                &workspace,
                SnapshotKind::Manual,
                Some("manual".to_string()),
            )
        })?)
    })?;
    // This one saved every folder, so nothing is left for the service.
    if was_pending {
        crate::backfill::clear(&vault_root)?;
    }
    let _ = ui.styled_line(Tone::Ok, format_args!("flash: checkpoint {id}"))?;
    Ok(())
}
