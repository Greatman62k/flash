//! Further notes of each enrolled project: one set beside the data folder and
//! one inside it.
//!
//! The enrolment records live inside the data folder, so whatever deletes it
//! takes them and the vaults with it: the notes in `<data folder>-enrolled`
//! outlast that. Whatever deletes the vaults, the records and that folder, and
//! leaves the data folder, leaves the notes in `<Flash home>/noted`. Nothing is
//! written inside a project. The same user can delete both sets; this is a
//! tripwire, not a lock.
//!
//! One file per Flash home and project in each set: the home, the project id and the
//! workspace path, separated by NUL bytes.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use flash_engine::ObjectId;

use crate::project::{self, path_bytes};
use crate::trust;

/// The notes' folder inside the Flash home.
pub(crate) const INSIDE: &str = "noted";

/// The folders that hold notes for `home`.
fn dirs(home: &Path) -> Vec<PathBuf> {
    dir().into_iter().chain([home.join(INSIDE)]).collect()
}

/// Where the notes beside the data folder are, if there is one.
pub(crate) fn dir() -> Option<PathBuf> {
    let data = trust::trust_dir().ok().flatten()?;
    let mut name = data.file_name()?.to_os_string();
    name.push("-enrolled");
    Some(data.with_file_name(name))
}

/// `home` as the notes spell it, whether or not it is still there.
fn spelled(home: &Path) -> Vec<u8> {
    let parent = home.parent().and_then(|dir| fs::canonicalize(dir).ok());
    match (fs::canonicalize(home), parent, home.file_name()) {
        (Ok(real), ..) => path_bytes(&real),
        (Err(_), Some(parent), Some(name)) => path_bytes(&parent.join(name)),
        _ => path_bytes(home),
    }
}

/// Keep the notes for this project. A failure is passed over: the record in the
/// Flash home is what protection rests on.
pub(crate) fn note(home: &Path, id: ObjectId, canonical: &Path) {
    let mut contents = spelled(home);
    contents.push(0);
    let key = ObjectId::from_content(&[contents.as_slice(), id.to_hex().as_bytes()].concat());
    contents.extend_from_slice(id.to_hex().as_bytes());
    contents.push(0);
    contents.extend_from_slice(&path_bytes(canonical));
    for dir in dirs(home) {
        let file = dir.join(key.to_hex());
        if !fs::read(&file).is_ok_and(|old| old == contents) {
            let _ = project::write_private_atomic(&file, &contents);
        }
    }
}

/// The notes made for `home`: the file, the project id and the workspace.
fn notes(home: &Path) -> Result<Vec<(PathBuf, String, PathBuf)>> {
    let mut found = Vec::new();
    for dir in dirs(home) {
        read_notes(&dir, &spelled(home), &mut found)?;
    }
    Ok(found)
}

/// Add the notes in `dir` that are for the Flash home spelled `home`.
fn read_notes(dir: &Path, home: &[u8], found: &mut Vec<(PathBuf, String, PathBuf)>) -> Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(|| format!("read {}", dir.display())),
    };
    for entry in entries {
        let file = entry
            .with_context(|| format!("read {} entry", dir.display()))?
            .path();
        let Ok(bytes) = fs::read(&file) else {
            continue;
        };
        let mut parts = bytes.splitn(3, |byte| *byte == 0);
        let (Some(of), Some(id), Some(workspace)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Some(id) = std::str::from_utf8(id)
            .ok()
            .filter(|id| ObjectId::from_hex(id).is_ok())
        else {
            continue;
        };
        if of == home {
            found.push((file, id.to_string(), project::path_from_bytes(workspace)?));
        }
    }
    Ok(())
}

/// Each project noted for `home`, as its id and workspace.
pub(crate) fn noted(home: &Path) -> Result<Vec<(String, PathBuf)>> {
    let found = notes(home)?;
    Ok(found.into_iter().map(|(_, id, path)| (id, path)).collect())
}

/// Drop the notes for `home`, when its history is deleted on purpose.
pub(crate) fn forget(home: &Path) -> Result<()> {
    for (file, ..) in notes(home)? {
        fs::remove_file(&file).with_context(|| format!("remove {}", file.display()))?;
    }
    for dir in dirs(home) {
        // Another Flash home may still have notes in the one beside.
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}
