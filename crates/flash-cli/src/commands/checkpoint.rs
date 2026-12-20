use anyhow::{Context, Result};
use flash_engine::{SnapshotKind, Vault, checkpoint};

use crate::output::{Tone, Ui};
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
    let id = ui.long_step("Saving checkpoint", || {
        Ok(checkpoint(
            &vault,
            &workspace,
            SnapshotKind::Manual,
            Some("manual".to_string()),
        )?)
    })?;
    let _ = ui.styled_line(Tone::Ok, format_args!("flash: checkpoint {id}"))?;
    Ok(())
}
