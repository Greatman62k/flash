//! What `flash doctor` says about pair records.
//!
//! Two things, both found by the same rules the code that suffers from them
//! uses: a record the paired undo could not use (checked with
//! [`partner_vault`], the lookup `flash undo` itself makes), and a record the
//! garbage collection pass cannot read (found by [`scan`], the loop that pass
//! runs).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use flash_engine::ObjectKind;

use super::PairRecord;
use super::scan::{Found, OpenVaults, Parsed, scan};
use crate::project;
use crate::setup::{DoctorCheckState, DoctorReport, path_from_bytes};

const CHECK: &str = "Worktree pairs";

/// The vault of the main repository a record names, when the paired undo can
/// use it: it must exist and protection must not be off there.
pub fn partner_vault(home: &Path, record: &PairRecord) -> Result<PathBuf> {
    let workspace = &record.partner_workspace;
    let vault_path = project::vault_path(home, workspace)
        .with_context(|| format!("main repository {} cannot be found", workspace.display()))?;
    if !vault_path.is_dir() {
        bail!(
            "the vault of main repository {} is gone",
            workspace.display()
        );
    }
    if project::is_disabled(&vault_path) {
        bail!(
            "protection is off for main repository {}; `flash on` there first",
            workspace.display()
        );
    }
    Ok(vault_path)
}

/// Add the `Worktree pairs` row: nothing when no pair record exists, ok when
/// every one is usable, a warning per problem otherwise.
pub fn add_to_report(report: &mut DoctorReport, home: &Path) {
    match problems(home) {
        Ok(None) => {}
        Ok(Some(problems)) if problems.is_empty() => {
            report.add_state(CHECK, DoctorCheckState::Ok, problems);
        }
        Ok(Some(problems)) => report.add_state(CHECK, DoctorCheckState::Warn, problems),
        Err(error) => report.add_state(
            CHECK,
            DoctorCheckState::Warn,
            vec![format!(
                "cannot read the pair records: {error:#}; garbage collection collects nothing until they can be read"
            )],
        ),
    }
}

/// `None` when there is no pair record anywhere.
fn problems(home: &Path) -> Result<Option<Vec<String>>> {
    let found = scan(home, None)?;
    if found.is_empty() {
        return Ok(None);
    }
    let mut problems = Vec::new();
    let mut vaults = OpenVaults::default();
    for entry in &found {
        match &entry.parsed {
            Err(error) => problems.push(format!(
                "{error:#}; until it is repaired or removed, garbage collection of every other vault collects nothing"
            )),
            Ok(parsed) => problems.extend(undo_problem(home, entry, parsed, &mut vaults)),
        }
    }
    Ok(Some(problems))
}

/// Why `flash undo` of this record's worktree snapshot would fail, if it
/// would. A record whose worktree snapshot is gone cannot be undone and its
/// partner is not kept for it, so it has nothing to report.
fn undo_problem(
    home: &Path,
    entry: &Found,
    parsed: &Parsed,
    vaults: &mut OpenVaults,
) -> Option<String> {
    let record = &parsed.record;
    if vaults.snapshot_is_gone(&entry.vault_root, record.worktree_snapshot) {
        return None;
    }
    let why = match partner_vault(home, record) {
        Err(error) => format!("{error:#}"),
        Ok(vault_path) => match vaults.get(&vault_path) {
            Err(error) => format!(
                "the vault of main repository {} cannot be opened: {error}",
                record.partner_workspace.display()
            ),
            Ok(vault) => {
                let id = record.partner_snapshot;
                if vault.object_path(ObjectKind::Snapshot, id).exists() {
                    return None;
                }
                format!(
                    "the main repository's snapshot {} is gone from its vault",
                    id.to_hex().chars().take(12).collect::<String>()
                )
            }
        },
    };
    Some(format!(
        "{}: `flash undo` of `git {}` would fail: {why}",
        worktree_label(&entry.vault_root),
        record.command
    ))
}

/// The worktree's path from its vault's marker, else the vault's own path.
fn worktree_label(vault_root: &Path) -> String {
    std::fs::read(vault_root.join("WORKSPACE"))
        .ok()
        .and_then(|bytes| path_from_bytes(&bytes).ok())
        .unwrap_or_else(|| vault_root.to_path_buf())
        .display()
        .to_string()
}
