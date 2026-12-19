use std::path::Path;

use anyhow::{Context, Result};
use flash_engine::{Vault, history, history_for_path};
use serde_json::json;

use crate::json;
use crate::output::Printer;
use crate::project;
use crate::trust;

pub fn run(path: Option<&Path>, json_output: bool) -> u8 {
    match run_log(path, json_output) {
        Ok(()) => 0,
        Err(error) => json::emit_error(json_output, &error),
    }
}

fn run_log(path: Option<&Path>, json_output: bool) -> Result<()> {
    let current = std::env::current_dir().context("read current directory")?;
    let home = trust::cli_home()?;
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
                if json_output {
                    let value = json!({
                        "version": 1,
                        "snapshot_id": entry.id.to_hex(),
                        "kind": entry.snapshot.kind.as_str(),
                        "time_ms": entry.snapshot.time_ms,
                        "label": entry.snapshot.label.as_deref(),
                    });
                    if !json::write_line(&value)? {
                        return Ok(());
                    }
                } else if !printer.line(format_args!(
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
                if json_output {
                    let value = json!({
                        "version": 1,
                        "snapshot_id": entry.snapshot_id.to_hex(),
                        "kind": entry.snapshot.kind.as_str(),
                        "time_ms": entry.snapshot.time_ms,
                        "path": json::path_value(&entry.path),
                        "state": if entry.blob.is_some() { "present" } else { "deleted" },
                        "entry_kind": entry.kind.map(|kind| kind.as_str()),
                        "blob": entry.blob.map(|blob| blob.to_hex()),
                    });
                    if !json::write_line(&value)? {
                        return Ok(());
                    }
                } else {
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
    }
    Ok(())
}
