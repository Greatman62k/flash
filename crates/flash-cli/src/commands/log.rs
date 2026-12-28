use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use flash_engine::{
    HistoryEntry, ObjectId, PathHistoryEntry, SnapshotKind, Vault, history, history_for_path,
};
use serde_json::json;

use crate::json;
use crate::output::{Printer, Ui};
use crate::project;
use crate::time::format_ago_ms;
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
    // People get short ids and readable times; pipes and `--json` keep the exact
    // format scripts already parse.
    if !json_output && Ui::detect().is_interactive() {
        return print_for_people(&mut printer, &vault, path);
    }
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

/// Hex characters shown for a snapshot id on a terminal.
const SHORT_ID_LEN: usize = 12;

fn print_for_people(printer: &mut Printer, vault: &Vault, path: Option<&Path>) -> Result<()> {
    let now_ms = now_ms();
    let lines: Vec<String> = match path {
        None => history(vault)?
            .iter()
            .map(|entry| snapshot_line(entry, now_ms))
            .collect(),
        Some(path) => history_for_path(vault, path)?
            .iter()
            .map(|entry| path_line(entry, now_ms))
            .collect(),
    };
    for line in &lines {
        if !printer.line(format_args!("{line}"))? {
            return Ok(());
        }
    }
    if !lines.is_empty() {
        printer.line(format_args!(
            "\nTo bring a copy back: flash restore ID [file]  (ID is the first column)"
        ))?;
    }
    Ok(())
}

fn line_start(id: ObjectId, time_ms: u64, now_ms: u64) -> String {
    let mut short = id.to_hex();
    short.truncate(SHORT_ID_LEN);
    format!(
        "{short}  {:<11}",
        format_ago_ms(now_ms.saturating_sub(time_ms))
    )
}

fn snapshot_line(entry: &HistoryEntry, now_ms: u64) -> String {
    let snapshot = &entry.snapshot;
    let start = line_start(entry.id, snapshot.time_ms, now_ms);
    // A guard's label names the command, which says more than the word "guard".
    let what = match (snapshot.kind, snapshot.label.as_deref()) {
        (SnapshotKind::Guard, Some(label)) => label.strip_prefix("guard: ").unwrap_or(label),
        (kind, _) => kind.as_str(),
    };
    format!("{start}  {what}")
}

fn path_line(entry: &PathHistoryEntry, now_ms: u64) -> String {
    let start = line_start(entry.snapshot_id, entry.snapshot.time_ms, now_ms);
    let state = if entry.blob.is_some() {
        ""
    } else {
        "  (deleted)"
    };
    format!(
        "{start}  {}  {}{state}",
        entry.snapshot.kind.as_str(),
        entry.path.display()
    )
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}
