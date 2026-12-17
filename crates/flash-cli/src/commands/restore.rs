use std::path::Path;

use anyhow::{Context, Result, bail};
use flash_engine::{ObjectId, Vault, preview_restore, restore_in_place, restore_to_new_dir};

use crate::project;

use super::prompt::{confirm, print_preview};

pub fn run(snapshot: &str, to: Option<&Path>, in_place: bool, exact: bool, yes: bool) -> u8 {
    match run_restore(snapshot, to, in_place, exact, yes) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flash: {error}");
            1
        }
    }
}

fn run_restore(
    snapshot: &str,
    to: Option<&Path>,
    in_place: bool,
    exact: bool,
    yes: bool,
) -> Result<()> {
    let id = ObjectId::from_hex(snapshot).context("parse snapshot id")?;
    let current = std::env::current_dir().context("read current directory")?;
    let workspace = project::find_workspace(&current)?;
    let home = project::flash_home()?;
    let vault = Vault::open(&project::vault_path(&home, &workspace)?).with_context(|| {
        format!(
            "project {} is not protected; run `flash on` there",
            workspace.display()
        )
    })?;

    match (to, in_place) {
        (Some(target), false) => {
            restore_to_new_dir(&vault, id, target)?;
            println!("flash: restored {id} into {}", target.display());
        }
        (None, true) => {
            let preview = preview_restore(&vault, id, &workspace, exact)?;
            if preview.changes.is_empty() {
                println!("flash: nothing to restore");
                return Ok(());
            }
            print_preview(&preview);
            if !yes && !confirm()? {
                println!("flash: restore cancelled");
                return Ok(());
            }
            let report = restore_in_place(&vault, id, &workspace, exact)?;
            println!(
                "flash: restored {} path(s); pre-restore snapshot {}",
                report.restored.len(),
                report.pre_restore_snapshot
            );
        }
        (Some(_), true) => bail!("choose either --to or --in-place, not both"),
        (None, false) => bail!("choose --to DIR or --in-place"),
    }
    Ok(())
}
