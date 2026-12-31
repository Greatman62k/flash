//! `flash changes`: what has been deleted, moved or cut since a snapshot.

use std::path::Path;

use anyhow::{Context, Result};
use flash_engine::{Loss, ObjectId, Removal, Vault, removals_since, snapshot_at_or_before};
use serde_json::json;

use crate::json;
use crate::output::Printer;
use crate::project;
use crate::time::parse_at_ms;
use crate::trust;

use super::snapshot_id;

pub fn run(since: &str, show_lines: bool, json_output: bool) -> u8 {
    match run_changes(since, show_lines, json_output) {
        Ok(()) => 0,
        Err(error) => json::emit_error(json_output, &error),
    }
}

fn run_changes(since: &str, show_lines: bool, json_output: bool) -> Result<()> {
    let current = std::env::current_dir().context("read current directory")?;
    let home = trust::cli_home()?;
    super::not_protected::warn_if_removed(&home);
    let workspace = project::find_workspace_from_vault(&home, &current)?;
    let vault = Vault::open(&project::vault_path(&home, &workspace)?)
        .with_context(|| super::not_protected::message(&home, &workspace))?;
    let id = resolve(&vault, since)?;
    let found = removals_since(&vault, id, &workspace)?;
    if json_output {
        print_json(id, &found, show_lines)
    } else {
        print_text(id, &found, show_lines)
    }
}

/// A snapshot id, or else a time naming the newest snapshot at or before it.
fn resolve(vault: &Vault, since: &str) -> Result<ObjectId> {
    let not_id = match snapshot_id::resolve(vault, since) {
        Ok(id) => return Ok(id),
        Err(error) => error,
    };
    let Ok(time_ms) = parse_at_ms(since) else {
        return Err(not_id);
    };
    snapshot_at_or_before(vault, time_ms)?.with_context(|| {
        format!("no snapshot at or before {since}; run `flash log` to see snapshot times")
    })
}

/// Names and file text come from the project, so they must not drive the terminal.
fn printable(text: &str) -> String {
    text.chars()
        .map(|c| {
            let hidden = c.is_control() && c != '\t';
            let reorders = matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
            if hidden || reorders {
                c.escape_unicode().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

fn shown(path: &Path) -> String {
    printable(&path.to_string_lossy())
}

fn summary(removal: &Removal) -> String {
    let path = shown(&removal.path);
    match &removal.loss {
        Loss::Deleted => format!("deleted      {path}"),
        Loss::Moved(to) => format!("moved        {path} -> {}", shown(to)),
        Loss::Lines { removed, added } => format!(
            "lines cut    {path}  ({} removed or rewritten, {added} added)",
            removed.len()
        ),
        Loss::PermissionsChanged { saved, current } => {
            format!("permissions changed {path} ({saved:04o} -> {current:04o})")
        }
        Loss::Rewritten => format!("changed      {path}  (not compared line by line)"),
        Loss::NotChecked => format!("not checked  {path}  (present, but not scanned)"),
    }
}

fn print_text(id: ObjectId, found: &[Removal], show_lines: bool) -> Result<()> {
    let mut printer = Printer::new();
    let mut short = id.to_hex();
    short.truncate(12);
    if found.is_empty() {
        printer.line(format_args!("flash: nothing removed since {short}"))?;
        return Ok(());
    }
    printer.line(format_args!("Since snapshot {short}:"))?;
    for removal in found {
        if !printer.line(format_args!("{}", summary(removal)))? {
            return Ok(());
        }
        if let (true, Loss::Lines { removed, .. }) = (show_lines, &removal.loss) {
            for line in removed {
                printer.line(format_args!("    - {}", printable(line)))?;
            }
        }
    }
    printer.line(format_args!(
        "\nTo bring one back: flash restore {short} PATH"
    ))?;
    Ok(())
}

/// One object per path. Removed text is included only with `--lines`, so that
/// secrets do not land in a log by default.
fn print_json(id: ObjectId, found: &[Removal], show_lines: bool) -> Result<()> {
    for removal in found {
        let (change, moved_to, lines, modes) = match &removal.loss {
            Loss::Deleted => ("deleted", None, None, None),
            Loss::Moved(to) => ("moved", Some(to), None, None),
            Loss::Lines { removed, added } => ("lines_cut", None, Some((removed, *added)), None),
            Loss::PermissionsChanged { saved, current } => {
                ("permissions_changed", None, None, Some((*saved, *current)))
            }
            Loss::Rewritten => ("changed", None, None, None),
            Loss::NotChecked => ("not_checked", None, None, None),
        };
        let value = json!({
            "version": 1,
            "snapshot_id": id.to_hex(),
            "path": json::path_value(&removal.path),
            "change": change,
            "moved_to": moved_to.map(|to| json::path_value(to)),
            "removed_count": lines.map(|(removed, _)| removed.len()),
            "added_count": lines.map(|(_, added)| added),
            "removed_lines": lines.filter(|_| show_lines).map(|(removed, _)| removed),
            "saved_mode": modes.map(|(saved, _)| format!("{saved:04o}")),
            "current_mode": modes.map(|(_, current)| format!("{current:04o}")),
        });
        if !json::write_line(&value)? {
            break;
        }
    }
    Ok(())
}
