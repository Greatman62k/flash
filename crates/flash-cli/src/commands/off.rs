use anyhow::{Context, Result};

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
    let current = std::env::current_dir().context("read current directory")?;
    let workspace = project::find_workspace(&current)?;
    let home = project::flash_home()?;
    let vault_root = project::vault_path(&home, &workspace)?;
    if !vault_root.is_dir() {
        println!("flash: {} is not protected", workspace.display());
        return Ok(());
    }
    project::disable(&vault_root)?;
    println!("flash: protection off for {}", workspace.display());
    Ok(())
}
