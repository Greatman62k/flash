//! `flash home`: the copies of files from outside every project.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use flash_engine::{KeptFile, ObjectId, Vault, history, kept_files, put_back};

use super::log::now_ms;
use super::snapshot_id;
use crate::home_files::{self, STORES, Store};
use crate::output::Printer;
use crate::time::format_ago_ms;
use crate::{confirm, project, trust};

#[derive(Debug, Subcommand)]
pub enum HomeAction {
    /// List the files of one copy.
    Show {
        /// Copy id (8 or more characters).
        id: String,
    },
    /// Put copied files back. Nothing is removed, and what is overwritten is copied first.
    Restore {
        /// Copy id (8 or more characters).
        id: String,
        /// Only these files or folders.
        paths: Vec<PathBuf>,
        /// Do not ask before writing.
        #[arg(long)]
        yes: bool,
    },
}

pub fn run(action: Option<HomeAction>) -> u8 {
    let result = match action {
        None => list(),
        Some(HomeAction::Show { id }) => show(&id),
        Some(HomeAction::Restore { id, paths, yes }) => restore(&id, &paths, yes),
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flash: {error:#}");
            1
        }
    }
}

fn list() -> Result<()> {
    let flash = trust::cli_home()?;
    let mut entries = Vec::new();
    for store in STORES {
        if let Some(vault) = home_files::open(&flash, store)? {
            entries.extend(history(&vault)?);
        }
    }
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.snapshot.time_ms));
    let mut printer = Printer::new();
    if entries.is_empty() {
        printer.line(format_args!(
            "No files from outside a project were copied yet."
        ))?;
    }
    let now = now_ms();
    for entry in entries {
        let label = entry.snapshot.label.as_deref().unwrap_or_default();
        let label: String = label.chars().filter(|ch| !ch.is_control()).collect();
        let age = format_ago_ms(now.saturating_sub(entry.snapshot.time_ms));
        if !printer.line(format_args!("{}  {age}  {label}", entry.id))? {
            break;
        }
    }
    Ok(())
}

/// One copy a person named, and the store that holds it.
struct Copied {
    store: Store,
    vault: Vault,
    id: ObjectId,
    files: Vec<KeptFile>,
}

fn copy_of(id: &str) -> Result<Copied> {
    let flash = trust::cli_home()?;
    let mut found = Vec::new();
    let mut missed = None;
    for store in STORES {
        let Some(vault) = home_files::open(&flash, store)? else {
            continue;
        };
        // A full id resolves in any vault, so reading it says which has it.
        let read =
            snapshot_id::resolve(&vault, id).and_then(|id| Ok((id, kept_files(&vault, id)?)));
        match read {
            Ok((id, files)) => found.push(Copied {
                store,
                vault,
                id,
                files,
            }),
            Err(error) => missed = Some(error),
        }
    }
    if found.len() > 1 {
        bail!("more than one copy starts with {id:?}; type more characters");
    }
    match (found.pop(), missed) {
        (Some(copy), _) => Ok(copy),
        (None, Some(error)) => Err(error.context("run `flash home` to see the copies")),
        (None, None) => bail!("no files from outside a project were copied yet"),
    }
}

/// A saved path as a person reads it.
fn shown(store: Store, path: &Path) -> String {
    match store {
        Store::Home => format!("~/{}", path.display()),
        Store::Outside => format!("/{}", path.display()),
    }
}

fn show(id: &str) -> Result<()> {
    let mut printer = Printer::new();
    let copy = copy_of(id)?;
    for file in copy.files {
        if !printer.line(format_args!("{}", shown(copy.store, &file.path)))? {
            break;
        }
    }
    Ok(())
}

fn restore(id: &str, paths: &[PathBuf], yes: bool) -> Result<()> {
    let Copied {
        store,
        vault,
        id,
        mut files,
    } = copy_of(id)?;
    let base = store.base()?;
    if !paths.is_empty() {
        let wanted = paths
            .iter()
            .map(|path| under(path, &base))
            .collect::<Result<Vec<_>>>()?;
        files.retain(|file| wanted.iter().any(|path| file.path.starts_with(path)));
    }
    if files.is_empty() {
        bail!("copy {id} has none of those files; `flash home show {id}` lists what it has");
    }
    let prompt = format!(
        "Put {} file(s) back under {}? What they overwrite is copied first. [y/N] ",
        files.len(),
        base.display()
    );
    if !yes && !confirm::ask(&prompt)? {
        bail!("nothing was changed");
    }
    let done = put_back(&vault, &base, &files)?;
    let mut printer = Printer::new();
    printer.line(format_args!(
        "Put back {} file(s); {} already matched.",
        done.written.len(),
        done.same.len()
    ))?;
    if let Some(safety) = done.safety {
        printer.line(format_args!(
            "What was there before: flash home restore {safety}"
        ))?;
    }
    for (path, why) in &done.refused {
        eprintln!("flash: not put back: {}: {why}", shown(store, path));
    }
    if !done.refused.is_empty() {
        bail!("{} file(s) were not put back", done.refused.len());
    }
    Ok(())
}

/// `path` as typed (`~/x`, a full path or a relative one), from `base`.
fn under(path: &Path, base: &Path) -> Result<PathBuf> {
    let full = match path.strip_prefix("~") {
        Ok(rest) => project::home_dir()?.canonicalize()?.join(rest),
        Err(_) => std::path::absolute(path)?,
    };
    full.strip_prefix(base)
        .map(Path::to_path_buf)
        .with_context(|| format!("{} is not under {}", path.display(), base.display()))
}
