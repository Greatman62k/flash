use std::io::{self, IsTerminal, Write};

use anyhow::{Context, Result, bail};
use flash_engine::{
    RestoreAction, RestorePreview, Vault, latest_guard_snapshot, preview_restore, restore_in_place,
};

use crate::project;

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
    let current = std::env::current_dir().context("read current directory")?;
    let workspace = project::find_workspace(&current)?;
    let home = project::flash_home()?;
    let vault = Vault::open(&project::vault_path(&home, &workspace)?).with_context(|| {
        format!(
            "project {} is not protected; run `flash on` there",
            workspace.display()
        )
    })?;
    let guard =
        latest_guard_snapshot(&vault)?.context("no guarded command is available to undo")?;
    let preview = preview_restore(&vault, guard, &workspace, false)?;
    if preview.changes.is_empty() {
        println!("flash: nothing to undo");
        return Ok(());
    }
    print_preview(&preview);
    if !yes && !confirm()? {
        println!("flash: undo cancelled");
        return Ok(());
    }
    let report = restore_in_place(&vault, guard, &workspace, false)?;
    println!(
        "flash: restored {} path(s); pre-restore snapshot {}",
        report.restored.len(),
        report.pre_restore_snapshot
    );
    Ok(())
}

fn print_preview(preview: &RestorePreview) {
    for change in &preview.changes {
        let marker = match change.action {
            RestoreAction::Add => '+',
            RestoreAction::Modify => '~',
            RestoreAction::Remove => '-',
        };
        println!("{marker} {}", change.path.display());
    }
}

fn confirm() -> Result<bool> {
    if !io::stdin().is_terminal() {
        bail!("undo needs an interactive terminal; pass --yes to confirm");
    }
    print!("Restore these changes? [y/N] ");
    io::stdout().flush().context("flush confirmation prompt")?;
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .context("read confirmation")?;
    let answer = line.trim().to_ascii_lowercase();
    Ok(answer == "y" || answer == "yes")
}
