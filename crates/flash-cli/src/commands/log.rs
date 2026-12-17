use std::path::Path;

use anyhow::{Context, Result, bail};
use flash_engine::{Vault, history};

use crate::project;

pub fn run(path: Option<&Path>) -> u8 {
    match run_log(path) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flash: {error}");
            1
        }
    }
}

fn run_log(path: Option<&Path>) -> Result<()> {
    if path.is_some() {
        bail!("path filtering is not implemented in this build");
    }
    let current = std::env::current_dir().context("read current directory")?;
    let workspace = project::find_workspace(&current)?;
    let home = project::flash_home()?;
    let vault = Vault::open(&project::vault_path(&home, &workspace)?).with_context(|| {
        format!(
            "project {} is not protected; run `flash on` there",
            workspace.display()
        )
    })?;
    for entry in history(&vault)? {
        let label = entry.snapshot.label.as_deref().unwrap_or("");
        println!(
            "{} {} {} {}",
            entry.id,
            entry.snapshot.kind.as_str(),
            entry.snapshot.time_ms,
            label
        );
    }
    Ok(())
}
