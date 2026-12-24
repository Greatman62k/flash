//! Which vault belongs to a folder, so that renaming a project keeps it.
//!
//! A new project's id is a hash of its path. The vault also stores, in
//! `IDENTITY`, the folder's device, inode and creation time. A rename keeps all
//! three and a copy does not, so a folder found at a new path takes its vault
//! with it. Nothing is written inside the project. Where the filesystem gives
//! no creation time, the id stays tied to the path.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, ErrorKind};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use anyhow::{Context, Result, bail};
use flash_engine::ObjectId;

use crate::enrolled;
use crate::project::{self, path_bytes};

const FILE: &str = "IDENTITY";
const WORKSPACE: &str = "WORKSPACE";
/// Ids tried for one path before giving up.
const SLOTS: u32 = 64;

/// The identity of a folder, or `None` if the filesystem cannot give one.
fn of(folder: &Path) -> io::Result<Option<String>> {
    let metadata = fs::metadata(folder)?;
    let created = metadata
        .created()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    Ok(created.filter(|_| metadata.is_dir()).map(|time| {
        format!(
            "{} {} {}\n",
            metadata.dev(),
            metadata.ino(),
            time.as_nanos()
        )
    }))
}

/// Whether the folder at `path` is, or might still be, the one identified.
fn holds(path: &Path, identity: &str) -> bool {
    match of(path) {
        Ok(found) => found.as_deref() == Some(identity),
        // Only a path that is gone proves the folder left it.
        Err(error) => !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory),
    }
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

/// A vault's stored identity and the path it last saw that folder at.
fn owner(vault: &Path) -> Result<Option<(String, PathBuf)>> {
    let (Some(identity), Some(workspace)) = (
        read_optional(&vault.join(FILE))?,
        read_optional(&vault.join(WORKSPACE))?,
    ) else {
        return Ok(None);
    };
    let workspace = project::path_from_bytes(&workspace)?;
    let workspace = fs::canonicalize(&workspace).unwrap_or(workspace);
    Ok(Some((
        String::from_utf8_lossy(&identity).into_owned(),
        workspace,
    )))
}

/// Whether the vault's folder is alive at some path other than `workspace`,
/// either where the vault last saw it or renamed beside that.
fn owned_elsewhere(vault: &Path, workspace: &Path) -> Result<bool> {
    Ok(owner(vault)?.is_some_and(|(identity, path)| {
        if holds(&path, &identity) {
            path != workspace
        } else {
            beside(&path, &identity).is_some_and(|found| found != workspace)
        }
    }))
}

/// The identity and last path of a vault whose folder is no longer there.
pub(crate) fn lost(vault: &Path) -> Result<Option<(String, PathBuf)>> {
    Ok(owner(vault)?.filter(|(identity, path)| !holds(path, identity)))
}

/// What a search beside the old paths found.
#[derive(Default)]
pub(crate) struct Followed {
    /// Some vault now names a new path.
    pub moved: bool,
    /// Identities of the folders still not found.
    pub lost: HashSet<String>,
    pub errors: Vec<anyhow::Error>,
}

/// Follow folders renamed beside their old names. Each parent folder is read
/// once, however many vaults lost a folder in it.
pub(crate) fn follow_beside<'a>(
    home: &Path,
    vaults: impl IntoIterator<Item = &'a Path>,
) -> Followed {
    let mut parents: HashMap<PathBuf, HashMap<String, &Path>> = HashMap::new();
    let mut followed = Followed::default();
    for vault in vaults {
        match lost(vault) {
            Ok(Some((identity, path))) => {
                followed.lost.insert(identity.clone());
                if let Some(parent) = path.parent() {
                    parents
                        .entry(parent.to_path_buf())
                        .or_default()
                        .insert(identity, vault);
                }
            }
            Ok(None) => {}
            Err(error) => followed.errors.push(error),
        }
    }
    for (parent, wanted) in parents {
        for (identity, folder) in folders(&parent) {
            let Some(vault) = wanted.get(&identity) else {
                continue;
            };
            match project::vault_path(home, &folder) {
                Ok(found) if found == *vault => {
                    followed.moved = true;
                    followed.lost.remove(&identity);
                }
                Ok(_) => {}
                Err(error) => followed.errors.push(error),
            }
        }
    }
    followed
}

/// Where the folder a vault protects is now, following a rename beside its old
/// name. `None` if it cannot be found or the vault has no identity.
pub(crate) fn current_path(home: &Path, vault: &Path) -> Result<Option<PathBuf>> {
    if let Some(error) = follow_beside(home, [vault]).errors.into_iter().next() {
        return Err(error);
    }
    Ok(owner(vault)?
        .filter(|(identity, path)| of(path).is_ok_and(|found| found.as_ref() == Some(identity)))
        .map(|(_, path)| path))
}

/// Run a restore without letting it undo `git worktree repair`. A linked
/// worktree's `.git` file names its main repository, and an older snapshot can
/// name where that repository used to be.
pub(crate) fn keep_git_link<T>(workspace: &Path, restore: impl FnOnce() -> T) -> Result<T> {
    let pointer = workspace.join(".git");
    let works = |bytes: &[u8]| {
        bytes
            .strip_prefix(b"gitdir: ")
            .and_then(|rest| project::path_from_bytes(rest.trim_ascii_end()).ok())
            .is_some_and(|target| workspace.join(target).is_dir())
    };
    let before = match fs::symlink_metadata(&pointer) {
        Ok(metadata) if metadata.is_file() => read_optional(&pointer)?,
        _ => None,
    };
    let outcome = restore();
    if let Some(before) = before.filter(|bytes| works(bytes))
        && read_optional(&pointer)?.is_some_and(|after| !works(&after))
    {
        fs::write(&pointer, before).with_context(|| {
            format!(
                "files were restored, but {} now names a missing repository; run `git worktree repair`",
                pointer.display()
            )
        })?;
    }
    Ok(outcome)
}

/// Follow whichever of the lost folders `candidate` turns out to be.
pub(crate) fn follow_if_lost(home: &Path, lost: &HashSet<String>, candidate: &Path) -> Result<()> {
    if let Ok(Some(identity)) = of(candidate)
        && lost.contains(&identity)
    {
        project::vault_path(home, candidate)?;
    }
    Ok(())
}

/// Give a vault made before identities were stored the one its folder has now.
/// A stored identity is never replaced here.
pub(crate) fn backfill(vault: &Path, workspace: &Path) -> Result<()> {
    if vault.join(FILE).exists() || !workspace.is_dir() {
        return Ok(());
    }
    record(vault, workspace)
}

/// The folders directly inside `parent`, each with its identity.
fn folders(parent: &Path) -> impl Iterator<Item = (String, PathBuf)> {
    fs::read_dir(parent)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| Some((of(&entry.path()).ok()??, entry.path())))
}

/// The folder next to `path` with this identity: where a plain rename put it.
fn beside(path: &Path, identity: &str) -> Option<PathBuf> {
    folders(path.parent()?)
        .find(|(found, _)| found == identity)
        .map(|(_, folder)| folder)
}

/// The vault already following this folder, whose old path it has left.
fn following(home: &Path, workspace: &Path, identity: &str) -> Result<Option<ObjectId>> {
    let projects = home.join("projects");
    let entries = match fs::read_dir(&projects) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("read {}", projects.display())),
    };
    let mut found = Vec::new();
    for entry in entries {
        let vault = entry
            .with_context(|| format!("read {}", projects.display()))?
            .path();
        let Some((stored, path)) = owner(&vault)? else {
            continue;
        };
        if stored != identity || (path != workspace && holds(&path, identity)) {
            continue;
        }
        let name = vault.file_name().and_then(|name| name.to_str());
        if let Some(id) = name.and_then(|name| ObjectId::from_hex(name).ok()) {
            found.push((path != workspace, id.to_hex(), id));
        }
    }
    found.sort_by(|left, right| (left.0, &left.1).cmp(&(right.0, &right.1)));
    Ok(found.first().map(|(_, _, id)| *id))
}

fn slot_id(workspace: &Path, slot: u32) -> ObjectId {
    let mut bytes = path_bytes(workspace);
    if slot > 0 {
        bytes.extend_from_slice(format!("\0{slot}").as_bytes());
    }
    ObjectId::from_content(&bytes)
}

/// The project id for a canonical folder path. Reads only.
pub(crate) fn resolve(home: &Path, workspace: &Path) -> Result<ObjectId> {
    let projects = home.join("projects");
    let base = slot_id(workspace, 0);
    let base_vault = projects.join(base.to_hex());
    if base_vault.is_dir() && !owned_elsewhere(&base_vault, workspace)? {
        return Ok(base);
    }
    let identity = of(workspace).with_context(|| format!("stat {}", workspace.display()))?;
    if let Some(identity) = identity
        && let Some(id) = following(home, workspace, &identity)?
    {
        return Ok(id);
    }
    // A followed vault that was deleted must still count as enrolled.
    if !base_vault.is_dir()
        && !home.join(enrolled::DIR).join(base.to_hex()).exists()
        && let Some(id) = enrolled::id_recorded_for(home, workspace)?
        && !owned_elsewhere(&projects.join(id.to_hex()), workspace)?
    {
        return Ok(id);
    }
    for slot in 0..SLOTS {
        let id = slot_id(workspace, slot);
        if !owned_elsewhere(&projects.join(id.to_hex()), workspace)? {
            return Ok(id);
        }
    }
    bail!(
        "no free project id for {}; too many renamed projects started there",
        workspace.display()
    )
}

/// Bring a vault up to date with where its folder is now.
pub(crate) fn follow(home: &Path, id: ObjectId, workspace: &Path) -> Result<()> {
    let vault = home.join("projects").join(id.to_hex());
    if !vault.is_dir() {
        return Ok(());
    }
    let Some(bytes) = read_optional(&vault.join(WORKSPACE))? else {
        return Ok(());
    };
    let stored = project::path_from_bytes(&bytes)?;
    if fs::canonicalize(&stored).is_ok_and(|path| path == workspace) {
        return record(&vault, workspace);
    }
    let identity = of(workspace).with_context(|| format!("stat {}", workspace.display()))?;
    let known = read_optional(&vault.join(FILE))?;
    if identity.is_some_and(|identity| known.as_deref() == Some(identity.as_bytes())) {
        if home.join(enrolled::DIR).join(id.to_hex()).exists() {
            enrolled::write(home, id, workspace)?;
        }
        project::write_private_atomic(&vault.join(WORKSPACE), &path_bytes(workspace))?;
    }
    Ok(())
}

/// Store the identity of the folder a vault protects.
pub(crate) fn record(vault: &Path, workspace: &Path) -> Result<()> {
    let Ok(Some(identity)) = of(workspace) else {
        return Ok(());
    };
    if read_optional(&vault.join(FILE))?.as_deref() == Some(identity.as_bytes()) {
        return Ok(());
    }
    project::write_private_atomic(&vault.join(FILE), identity.as_bytes())
}
