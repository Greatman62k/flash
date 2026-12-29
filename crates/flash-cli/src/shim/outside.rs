//! Copy what `rm` takes from outside every project, as the agent hooks do.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::guard::hook::{at_risk_by_targets, gather, home_label};
use crate::home_files::{self, Store};
use crate::trust;

/// Fails only if a copy could not be written. What is over the limits of one
/// call is named, and the removal goes on.
pub(super) fn keep(flash_home: &Path, targets: &[&Path], args: &[OsString]) -> Result<()> {
    if !trust::setup_complete(flash_home) {
        return Ok(());
    }
    let Some(risk) = at_risk_by_targets(targets, flash_home) else {
        return Ok(());
    };
    let skip: Vec<PathBuf> = [
        Some(flash_home.to_path_buf()),
        trust::trust_dir().ok().flatten(),
    ]
    .into_iter()
    .flatten()
    .map(|dir| dir.canonicalize().unwrap_or(dir))
    .collect();
    let gathered = gather(&risk, &skip);
    let label = home_label(&format!("rm {}", super::arguments_text(args)));
    let mut left_out: Vec<String> = gathered
        .left_out
        .iter()
        .map(|(path, why)| format!("{} ({why})", risk.shown(path)))
        .collect();
    for store in home_files::STORES {
        let files: Vec<PathBuf> = gathered
            .files
            .iter()
            .filter(|path| path.starts_with(&risk.user) == (store == Store::Home))
            .cloned()
            .collect();
        if files.is_empty() {
            continue;
        }
        let base = match store {
            Store::Home => risk.user.clone(),
            Store::Outside => store.base()?,
        };
        let set = home_files::save(flash_home, store, &base, &files, &label)?;
        left_out.extend(
            set.unreadable
                .iter()
                .map(|(path, _)| format!("{} (could not be read)", risk.shown(&base.join(path)))),
        );
    }
    if !left_out.is_empty() {
        eprintln!(
            "flash: warning: not copied, so there is no way back: {}",
            left_out.join(", ")
        );
    }
    Ok(())
}
