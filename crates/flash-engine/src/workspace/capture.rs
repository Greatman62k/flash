use std::fs;
use std::path::Path;

use crate::error::{Error, Result};
use crate::types::ObjectId;
use crate::vault::{ObjectKind, StatCache, Vault};

/// Capture a regular file through the stat cache and stable blob store.
pub fn capture_file(vault: &Vault, source: &Path, cache: &mut StatCache) -> Result<ObjectId> {
    capture_file_with(vault, source, cache, |vault, source| {
        vault.put_blob_from_file_verified(source)
    })
}

fn capture_file_with(
    vault: &Vault,
    source: &Path,
    cache: &mut StatCache,
    capture: impl FnOnce(&Vault, &Path) -> Result<crate::vault::objects::CapturedBlob>,
) -> Result<ObjectId> {
    let metadata = fs::metadata(source).map_err(|error| capture_error("stat", source, error))?;
    if let Some(id) = cache.lookup(source, &metadata)
        && vault.object_path(ObjectKind::Blob, id).is_file()
    {
        return Ok(id);
    }

    let captured = capture(vault, source)?;
    cache.insert_verified(source.to_path_buf(), captured.fingerprint, captured.id);
    Ok(captured.id)
}

/// Capture a symlink target as a blob without following the link.
pub fn capture_symlink(vault: &Vault, source: &Path) -> Result<ObjectId> {
    let target =
        fs::read_link(source).map_err(|error| capture_error("read symlink", source, error))?;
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

fn capture_error(action: &'static str, path: &Path, source: std::io::Error) -> Error {
    if source.kind() == std::io::ErrorKind::NotFound {
        Error::WorkspaceChanged {
            path: path.to_path_buf(),
        }
    } else {
        Error::Io {
            action,
            path: path.to_path_buf(),
            source,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::fs::FileTimes;

    use super::*;
    use crate::types::ObjectId;

    #[test]
    fn capture_uses_the_fingerprint_from_the_stable_capture_not_a_post_capture_stat() {
        let temp = tempfile::tempdir().expect("temp dir");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let source = temp.path().join("source");
        fs::write(&source, b"old").expect("write old");
        let mut cache = StatCache::new();

        let id = capture_file_with(&vault, &source, &mut cache, |vault, source| {
            let captured = vault.put_blob_from_file_verified(source)?;
            let old_modified = fs::metadata(source)
                .expect("stat old")
                .modified()
                .expect("modified time");
            fs::write(source, b"new content").expect("write new");
            let file = fs::OpenOptions::new()
                .write(true)
                .open(source)
                .expect("open new");
            file.set_times(FileTimes::new().set_modified(old_modified))
                .expect("restore mtime");
            Ok(captured)
        })
        .expect("capture");
        assert_eq!(id, ObjectId::from_content(b"old"));
        let new_metadata = fs::metadata(&source).expect("stat after");
        assert_eq!(cache.lookup(&source, &new_metadata), None);
    }
}
