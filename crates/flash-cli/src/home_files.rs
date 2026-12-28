//! The copies of files from outside every project, kept under the Flash home.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use flash_engine::{KeptSet, Vault, keep_files};

/// One vault of copies. Its snapshots hold single files, so it is no project
/// vault and `flash restore` never reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Store {
    /// Files of the home folder, saved by their path under it.
    Home,
    /// Files anywhere else, saved by their path under `/`.
    Outside,
}

pub(crate) const STORES: [Store; 2] = [Store::Home, Store::Outside];

impl Store {
    pub(crate) fn dir(self) -> &'static str {
        match self {
            Store::Home => "home-files",
            Store::Outside => "outside-files",
        }
    }

    /// The folder its saved paths start from.
    pub(crate) fn base(self) -> Result<PathBuf> {
        match self {
            Store::Home => crate::project::home_dir()?
                .canonicalize()
                .context("read the home folder"),
            Store::Outside => Ok(PathBuf::from("/")),
        }
    }
}

/// Copy `files`, all under `base`, into one snapshot.
pub(crate) fn save(
    flash_home: &Path,
    store: Store,
    base: &Path,
    files: &[PathBuf],
    label: &str,
) -> Result<KeptSet> {
    let relative: Vec<PathBuf> = files
        .iter()
        .filter_map(|file| file.strip_prefix(base).ok())
        .map(Path::to_path_buf)
        .collect();
    let root = flash_home.join(store.dir());
    // `create` checks every stored object, which would slow each call more as
    // copies add up.
    let vault = if root.join("FORMAT").exists() {
        Vault::open(&root)
    } else {
        Vault::create(&root)
    }
    .context("open the copies of files")?;
    keep_files(&vault, base, &relative, label)
        .context("copying the files failed; the command was not run")
}

/// The vault, if anything was ever copied into it.
pub(crate) fn open(flash_home: &Path, store: Store) -> Result<Option<Vault>> {
    let root = flash_home.join(store.dir());
    if !root.exists() {
        return Ok(None);
    }
    Ok(Some(Vault::open(&root)?))
}
