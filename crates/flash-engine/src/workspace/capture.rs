use std::fs;
use std::path::Path;

use crate::error::{Error, Result};
use crate::types::ObjectId;
use crate::vault::{ObjectKind, StatCache, Vault};

/// Capture a regular file through the stat cache and stable blob store.
pub fn capture_file(vault: &Vault, source: &Path, cache: &mut StatCache) -> Result<ObjectId> {
    let metadata = fs::metadata(source).map_err(|error| io_error("stat", source, error))?;
    if let Some(id) = cache.lookup(source, &metadata)
        && vault.object_path(ObjectKind::Blob, id).is_file()
    {
        return Ok(id);
    }

    let id = vault.put_blob_from_file(source)?;
    let metadata = fs::metadata(source).map_err(|error| io_error("stat", source, error))?;
    cache.insert(source.to_path_buf(), &metadata, id);
    Ok(id)
}

/// Capture a symlink target as a blob without following the link.
pub fn capture_symlink(vault: &Vault, source: &Path) -> Result<ObjectId> {
    let target = fs::read_link(source).map_err(|error| io_error("read symlink", source, error))?;
    vault.put_bytes(ObjectKind::Blob, &path_to_bytes(&target))
}

#[cfg(unix)]
fn path_to_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;

    path.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn path_to_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().as_bytes().to_vec()
}

fn io_error(action: &'static str, path: &Path, source: std::io::Error) -> Error {
    Error::Io {
        action,
        path: path.to_path_buf(),
        source,
    }
}
