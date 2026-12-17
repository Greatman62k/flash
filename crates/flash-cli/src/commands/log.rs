use std::path::Path;

use anyhow::{Context, Result};
use flash_engine::{Vault, history, history_for_path};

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
    let current = std::env::current_dir().context("read current directory")?;
    let workspace = project::find_workspace(&current)?;
    let home = project::flash_home()?;
    let vault = Vault::open(&project::vault_path(&home, &workspace)?).with_context(|| {
        format!(
            "project {} is not protected; run `flash on` there",
            workspace.display()
        )
    })?;
    match path {
        None => {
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
        }
        Some(path) => {
            for entry in history_for_path(&vault, path)? {
                let version = match (entry.kind, entry.blob) {
                    (Some(kind), Some(blob)) => format!("{}:{blob}", kind.as_str()),
                    _ => "deleted".to_string(),
                };
                println!(
                    "{} {} {} {} {}",
                    entry.snapshot_id,
                    entry.snapshot.kind.as_str(),
                    entry.snapshot.time_ms,
                    entry.path.display(),
                    version
                );
            }
        }
    }
    Ok(())
}
