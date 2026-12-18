use anyhow::{Context, Result};

use crate::output::{Tone, Ui};
use crate::project;

pub fn run() -> u8 {
    match run_off() {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flash: {error}");
            1
        }
    }
}

fn run_off() -> Result<()> {
    let mut ui = Ui::detect();
    let current = std::env::current_dir().context("read current directory")?;
    let home = project::flash_home()?;
    let workspace = project::find_workspace_from_vault(&home, &current)?;
    let vault_root = project::vault_path(&home, &workspace)?;
    if !vault_root.is_dir() {
        let _ = ui.styled_line(
            Tone::Muted,
            format_args!("flash: {} is not protected", workspace.display()),
        )?;
        return Ok(());
    }
    project::disable(&vault_root)?;
    let _ = ui.styled_line(
        Tone::Ok,
        format_args!("flash: protection off for {}", workspace.display()),
    )?;
    Ok(())
}
