use anyhow::{Context, Result};
use flash_engine::{SnapshotKind, Vault, checkpoint};

use crate::output;
use crate::project;

pub fn run() -> u8 {
    match run_on() {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flash: {error}");
            1
        }
    }
}

fn run_on() -> Result<()> {
    let current = std::env::current_dir().context("read current directory")?;
    let workspace = project::find_workspace(&current)?;
    let home = project::flash_home()?;
    let vault_root = project::vault_path(&home, &workspace)?;
    let vault = Vault::create(&vault_root)?;
    project::write_workspace(&vault_root, &workspace)?;
    if vault.read_head()?.is_none() {
        checkpoint(
            &vault,
            &workspace,
            SnapshotKind::Baseline,
            Some("on".to_string()),
        )?;
    }
    project::enable(&vault_root)?;
    let _ = output::line(format_args!("flash: protecting {}", workspace.display()))?;
    Ok(())
}
