use std::fs;
use std::path::Path;

use crate::error::{Error, Result};
use crate::types::ObjectId;
use crate::vault::objects::BlobBatch;
use crate::vault::{ObjectKind, StatCache, Vault};

/// Capture a regular file through the stat cache and stable blob store.
pub fn capture_file(vault: &Vault, source: &Path, cache: &mut StatCache) -> Result<ObjectId> {
    capture_file_with(vault, source, cache, false, 0, |vault, source| {
        vault.put_blob_from_file_verified(source)
    })
}

/// Capture a file during checkpoint construction, mapping kind changes to a retry.
pub(crate) fn capture_file_for_checkpoint(
    vault: &Vault,
    source: &Path,
    cache: &mut StatCache,
    batch: &BlobBatch,
    flushed_ms: u64,
) -> Result<ObjectId> {
    capture_file_with(vault, source, cache, true, flushed_ms, |vault, source| {
        vault.put_blob_from_file_deferred_batch(source, Some(batch))
    })
}

fn capture_file_with(
    vault: &Vault,
    source: &Path,
    cache: &mut StatCache,
    map_kind_change: bool,
    flushed_ms: u64,
    capture: impl FnOnce(&Vault, &Path) -> Result<crate::vault::objects::CapturedBlob>,
) -> Result<ObjectId> {
    let metadata =
        fs::symlink_metadata(source).map_err(|error| capture_error("stat", source, error))?;
    if !metadata.file_type().is_file() {
        return Err(kind_error(source, map_kind_change));
    }
    if let Some(id) = cache.lookup(source, &metadata)
        && vault.verify_object_cached_optional(ObjectKind::Blob, id)?
    {
        // A cache hit must not hide a damaged object: verify before reuse.
        return Ok(id);
    }

    let captured = capture(vault, source)?;
    match fs::symlink_metadata(source) {
        Ok(after) if after.file_type().is_file() => {}
        Ok(_) => return Err(kind_error(source, true)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(Error::WorkspaceChanged {
                path: source.to_path_buf(),
            });
        }
        Err(error) => return Err(capture_error("stat", source, error)),
    }
    let path = source.to_path_buf();
    cache.insert_verified(path, captured.fingerprint, captured.id, flushed_ms);
    Ok(captured.id)
}

/// Capture a symlink target as a blob without following the link.
pub fn capture_symlink(vault: &Vault, source: &Path) -> Result<ObjectId> {
    capture_symlink_impl(vault, source, false)
}

/// Capture a symlink during checkpoint construction, mapping kind changes to a retry.
pub(crate) fn capture_symlink_for_checkpoint(vault: &Vault, source: &Path) -> Result<ObjectId> {
    capture_symlink_impl(vault, source, true)
}

fn capture_symlink_impl(vault: &Vault, source: &Path, map_kind_change: bool) -> Result<ObjectId> {
    let metadata =
        fs::symlink_metadata(source).map_err(|error| capture_error("stat", source, error))?;
    if !metadata.file_type().is_symlink() {
        if map_kind_change {
            return Err(Error::WorkspaceChanged {
                path: source.to_path_buf(),
            });
        }
        return Err(Error::InvalidWorkspace {
            path: source.to_path_buf(),
            reason: "path is not a symlink",
        });
    }
    let target =
        fs::read_link(source).map_err(|error| capture_error("read symlink", source, error))?;
    vault.put_bytes(ObjectKind::Blob, &path_to_bytes(&target))
}

/// Hash a regular file without following a symlink at the final component.
pub(crate) fn hash_file_nofollow(path: &Path) -> Result<ObjectId> {
    let metadata =
        fs::symlink_metadata(path).map_err(|error| capture_error("stat", path, error))?;
    if !metadata.file_type().is_file() {
        return Err(Error::NotRegularFile {
            path: path.to_path_buf(),
        });
    }
    #[cfg(unix)]
    {
        use std::io::Read;

        use rustix::fs::{Mode, OFlags, open};

        let fd = open(
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|error| capture_error("open", path, error.into()))?;
        let mut file = fs::File::from(fd);
        let metadata = file
            .metadata()
            .map_err(|error| capture_error("stat", path, error))?;
        if !metadata.is_file() {
            return Err(Error::NotRegularFile {
                path: path.to_path_buf(),
            });
        }
        let mut hasher = blake3::Hasher::new();
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = file
                .read(&mut buffer)
                .map_err(|error| capture_error("read", path, error))?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
            crate::progress::step();
        }
        Ok(ObjectId::from_bytes(*hasher.finalize().as_bytes()))
    }
    #[cfg(not(unix))]
    {
        let bytes = fs::read(path).map_err(|error| capture_error("read", path, error))?;
        Ok(ObjectId::from_content(&bytes))
    }
}

fn kind_error(source: &Path, map_kind_change: bool) -> Error {
    if map_kind_change {
        Error::WorkspaceChanged {
            path: source.to_path_buf(),
        }
    } else {
        Error::NotRegularFile {
            path: source.to_path_buf(),
        }
    }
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

        let now = crate::vault::cache::now_ms();
        let id = capture_file_with(&vault, &source, &mut cache, false, now, |vault, source| {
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

    #[test]
    fn checkpoint_capture_maps_kind_changes_to_workspace_changed() {
        let temp = tempfile::tempdir().expect("temp dir");
        let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
        let dir = temp.path().join("dir");
        fs::create_dir_all(&dir).expect("create dir");
        let mut cache = StatCache::new();
        assert!(matches!(
            capture_file_for_checkpoint(&vault, &dir, &mut cache, &BlobBatch::new(), 0),
            Err(Error::WorkspaceChanged { .. })
        ));
        #[cfg(unix)]
        {
            let target = temp.path().join("target");
            fs::write(&target, b"target").expect("write target");
            let link = temp.path().join("link");
            std::os::unix::fs::symlink(&target, &link).expect("create symlink");
            assert!(matches!(
                capture_file_for_checkpoint(&vault, &link, &mut cache, &BlobBatch::new(), 0),
                Err(Error::WorkspaceChanged { .. })
            ));
            assert!(matches!(
                capture_symlink_for_checkpoint(&vault, &target),
                Err(Error::WorkspaceChanged { .. })
            ));
        }
    }

    #[cfg(unix)]
    #[test]
    fn hash_file_nofollow_rejects_symlinks() {
        let temp = tempfile::tempdir().expect("temp dir");
        let target = temp.path().join("target");
        fs::write(&target, b"secret").expect("write target");
        let link = temp.path().join("link");
        std::os::unix::fs::symlink(&target, &link).expect("create symlink");
        assert!(matches!(
            hash_file_nofollow(&link),
            Err(Error::NotRegularFile { .. })
        ));
    }
}
