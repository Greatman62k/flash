use std::path::Path;

use anyhow::{Context, Result};
use flash_engine::{Vault, history, history_for_path};

use crate::output::Printer;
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
    let home = project::flash_home()?;
    let workspace = project::find_workspace_from_vault(&home, &current)?;
    let vault = Vault::open(&project::vault_path(&home, &workspace)?).with_context(|| {
        format!(
            "project {} is not protected; run `flash on` there",
            workspace.display()
        )
    })?;
    let mut printer = Printer::new();
    match path {
        None => {
            for entry in history(&vault)? {
                let label = entry.snapshot.label.as_deref().unwrap_or("");
                if !printer.line(format_args!(
                    "{} {} {} {}",
                    entry.id,
                    entry.snapshot.kind.as_str(),
                    entry.snapshot.time_ms,
                    label
                ))? {
                    return Ok(());
                }
            }
        }
        Some(path) => {
            for entry in history_for_path(&vault, path)? {
                let version = match (entry.kind, entry.blob) {
                    (Some(kind), Some(blob)) => format!("{}:{blob}", kind.as_str()),
                    _ => "deleted".to_string(),
                };
                if !printer.line(format_args!(
                    "{} {} {} {} {}",
                    entry.snapshot_id,
                    entry.snapshot.kind.as_str(),
                    entry.snapshot.time_ms,
                    entry.path.display(),
                    version
                ))? {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}
