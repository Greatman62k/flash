//! Write kept files back. Nothing is removed, and whatever is overwritten is
//! saved first.

use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use super::{KeptFile, keep_locked, kept_files};
use crate::checkpoint::disk;
use crate::error::{Error, Result};
use crate::platform;
use crate::types::{ObjectId, SnapshotKind};
use crate::vault::{EntryKind, ObjectKind, Vault};

/// What putting files back did.
#[derive(Debug, Default)]
pub struct PutBack {
    pub written: Vec<PathBuf>,
    /// Already as they were saved.
    pub same: Vec<PathBuf>,
    /// Left alone, with the reason.
    pub refused: Vec<(PathBuf, String)>,
    /// Holds what was there before anything was overwritten.
    pub safety: Option<ObjectId>,
}

/// Put `files` back under `base`.
pub fn put_back(vault: &Vault, base: &Path, files: &[KeptFile]) -> Result<PutBack> {
    let _lock = vault.lock()?;
    disk::ensure_free_space(vault.root(), SnapshotKind::PreRestore)?;
    let mut done = PutBack::default();
    let mut missing = Vec::new();
    let mut changed = Vec::new();
    for file in files {
        match state(vault, base, file)? {
            State::Missing => missing.push(file),
            State::Same => done.same.push(file.path.clone()),
            State::Differs => changed.push(file),
            State::Refused(why) => done.refused.push((file.path.clone(), why.to_string())),
        }
    }
    let present: Vec<PathBuf> = changed.iter().map(|file| file.path.clone()).collect();
    let safety = keep_locked(vault, base, &present, "before putting files back")?;
    done.safety = safety.snapshot;
    done.refused.extend(safety.unreadable);
    changed.retain(|file| safety.kept.contains(&file.path));
    let held = match safety.snapshot {
        Some(id) => kept_files(vault, id)?,
        None => Vec::new(),
    };
    let missing = missing.into_iter().map(|file| (file, None));
    let changed = changed.into_iter().map(|file| {
        let before = held.iter().find(|held| held.path == file.path);
        (file, before.map(|held| held.id))
    });
    for (file, before) in missing.chain(changed) {
        // Edited since its safety copy was taken: leave it.
        if content_id(&base.join(&file.path)) != before {
            let why = "it changed while being put back".to_string();
            done.refused.push((file.path.clone(), why));
            continue;
        }
        match write(vault, base, file) {
            Ok(()) => done.written.push(file.path.clone()),
            Err(error) => done.refused.push((file.path.clone(), error.to_string())),
        }
    }
    Ok(done)
}

/// The blob id of what is at `path` now, if anything is.
fn content_id(path: &Path) -> Option<ObjectId> {
    let meta = fs::symlink_metadata(path).ok()?;
    let bytes = if meta.file_type().is_symlink() {
        fs::read_link(path).ok()?.into_os_string().into_vec()
    } else {
        fs::read(path).ok()?
    };
    Some(ObjectId::from_content(&bytes))
}

/// Create the missing folders above `file`, each with its saved mode.
fn make_folders(base: &Path, file: &KeptFile) -> std::io::Result<()> {
    let mut above: Vec<&Path> = file
        .path
        .ancestors()
        .skip(1)
        .filter(|dir| !dir.as_os_str().is_empty())
        .collect();
    above.reverse();
    for (folder, mode) in above.into_iter().zip(&file.folder_modes) {
        let folder = base.join(folder);
        match fs::create_dir(&folder) {
            Ok(()) => fs::set_permissions(&folder, fs::Permissions::from_mode(*mode))?,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

enum State {
    Missing,
    Same,
    Differs,
    Refused(&'static str),
}

fn state(vault: &Vault, base: &Path, file: &KeptFile) -> Result<State> {
    let relative = &file.path;
    if !relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Ok(State::Refused("its saved path is not a plain path"));
    }
    // A folder that became a link could lead the write anywhere.
    let moved = relative.ancestors().skip(1).any(|dir| {
        !dir.as_os_str().is_empty()
            && fs::symlink_metadata(base.join(dir)).is_ok_and(|meta| !meta.is_dir())
    });
    if moved {
        return Ok(State::Refused("a folder above it is now a link or a file"));
    }
    let target = base.join(relative);
    let meta = match fs::symlink_metadata(&target) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(State::Missing),
        Err(source) => {
            return Err(Error::Io {
                action: "read",
                path: target,
                source,
            });
        }
    };
    if meta.is_dir() {
        return Ok(State::Refused(
            "a folder is there now, and nothing is removed",
        ));
    }
    let saved = vault.read_object(ObjectKind::Blob, file.id)?;
    let same = if file.kind == EntryKind::Symlink {
        meta.file_type().is_symlink()
            && fs::read_link(&target).is_ok_and(|to| to.into_os_string().into_vec() == saved)
    } else {
        meta.is_file()
            && meta.permissions().mode() & 0o777 == file.mode
            && meta.len() == saved.len() as u64
            && fs::read(&target).is_ok_and(|now| now == saved)
    };
    Ok(if same { State::Same } else { State::Differs })
}

/// Write one file beside its place, then rename it there.
fn write(vault: &Vault, base: &Path, file: &KeptFile) -> Result<()> {
    let target = base.join(&file.path);
    let io = |action: &'static str, source| Error::Io {
        action,
        path: target.clone(),
        source,
    };
    let Some(folder) = target.parent() else {
        return Err(Error::InvalidTarget {
            path: target.clone(),
            reason: "it has no folder",
        });
    };
    make_folders(base, file).map_err(|error| io("create the folder of", error))?;
    let bytes = vault.read_object(ObjectKind::Blob, file.id)?;
    let temp = folder.join(format!(".flash-put-back-{}", std::process::id()));
    let made = if file.kind == EntryKind::Symlink {
        std::os::unix::fs::symlink(OsString::from_vec(bytes), &temp)
    } else {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .and_then(|mut out| {
                out.write_all(&bytes)?;
                out.set_permissions(fs::Permissions::from_mode(file.mode))?;
                platform::sync_file(&out)
            })
    };
    if let Err(error) = made.and_then(|()| fs::rename(&temp, &target)) {
        // Only ever the temp file made just above.
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            let _ = fs::remove_file(&temp);
        }
        return Err(io("write", error));
    }
    platform::sync_dir(folder).map_err(|error| io("sync the folder of", error))
}
