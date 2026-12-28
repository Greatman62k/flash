use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{Error, Result};
use crate::platform;
use crate::types::ObjectId;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
const MAX_TEMP_NAME_ATTEMPTS: usize = 32;

pub(crate) fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    write_atomic_path(&dir.join(name), bytes)
}

pub(crate) fn write_atomic_path(target: &Path, bytes: &[u8]) -> Result<()> {
    let parent = target.parent().ok_or(Error::InvalidVaultLayout {
        path: target.to_path_buf(),
        reason: "target has no parent directory",
    })?;
    let (temp, mut file) = create_unique_temp_file(parent)?;
    file.write_all(bytes)
        .map_err(|error| io_error("write temporary file", temp.path(), error))?;
    platform::sync_file(&file)
        .map_err(|error| io_error("sync temporary file", temp.path(), error))?;
    drop(file);
    rename_temp(temp, target, parent)
}

/// Create a new temp file in `dir`, retrying unique names on collision.
/// Replace a rebuildable liveness marker without durability barriers.
/// Crash may leave either the old or new marker; readers treat both as stale.
pub(crate) fn write_atomic_path_unsynced(target: &Path, bytes: &[u8]) -> Result<()> {
    let parent = target.parent().ok_or(Error::InvalidVaultLayout {
        path: target.to_path_buf(),
        reason: "target has no parent directory",
    })?;
    let (mut temp, mut file) = create_unique_temp_file(parent)?;
    file.write_all(bytes)
        .map_err(|error| io_error("write temporary file", temp.path(), error))?;
    drop(file);
    fs::rename(temp.path(), target).map_err(|error| io_error("rename", target, error))?;
    temp.disarm();
    Ok(())
}

pub(crate) fn create_unique_temp_file(dir: &Path) -> Result<(TempPath, File)> {
    let mut last_path = dir.to_path_buf();
    for _ in 0..MAX_TEMP_NAME_ATTEMPTS {
        let path = unique_temp_path(dir);
        last_path = path.clone();
        match platform::create_temp_file(&path) {
            Ok(file) => return Ok((TempPath::created(path), file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_error("create temporary file", &path, error)),
        }
    }
    Err(io_error(
        "create temporary file",
        &last_path,
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "temporary file name collided repeatedly",
        ),
    ))
}

pub(crate) fn rename_temp_unsynced_dir(mut temp: TempPath, target: &Path) -> Result<()> {
    fs::rename(temp.path(), target).map_err(|error| io_error("rename", target, error))?;
    temp.disarm();
    Ok(())
}

pub(crate) fn rename_temp(temp: TempPath, target: &Path, parent: &Path) -> Result<()> {
    rename_temp_unsynced_dir(temp, target)?;
    platform::sync_dir(parent).map_err(|error| io_error("sync directory", parent, error))
}

#[cfg(test)]
thread_local! {
    static HASH_FAILURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn set_hash_file_failure(fail: bool) {
    HASH_FAILURE.with(|slot| slot.set(fail));
}

pub(crate) fn hash_file(path: &Path) -> Result<ObjectId> {
    #[cfg(test)]
    if HASH_FAILURE.with(std::cell::Cell::get) {
        return Err(Error::Io {
            action: "hash",
            path: path.to_path_buf(),
            source: io::Error::other("hash failure injected by test"),
        });
    }
    let mut file = File::open(path).map_err(|error| io_error("open", path, error))?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| io_error("read", path, error))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        crate::progress::step();
    }
    Ok(ObjectId::from_bytes(*hasher.finalize().as_bytes()))
}

/// Hash an already-open file from the start, leaving its position at the end.
pub(crate) fn hash_open_file(file: &mut File, path: &Path) -> Result<ObjectId> {
    file.seek(SeekFrom::Start(0))
        .map_err(|error| io_error("seek", path, error))?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| io_error("read", path, error))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        crate::progress::step();
    }
    Ok(ObjectId::from_bytes(*hasher.finalize().as_bytes()))
}

pub(crate) fn io_error(action: &'static str, path: &Path, source: io::Error) -> Error {
    Error::Io {
        action,
        path: path.to_path_buf(),
        source,
    }
}

pub(crate) fn unique_temp_path(dir: &Path) -> PathBuf {
    let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    dir.join(format!(".tmp-{}-{sequence}-{nanos}", std::process::id()))
}

pub(crate) struct TempPath {
    path: PathBuf,
    remove_on_drop: bool,
}

impl TempPath {
    /// A path that has not been created yet. Dropping it must never delete a
    /// pre-existing file that happened to use the same name.
    #[cfg(test)]
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            remove_on_drop: false,
        }
    }

    /// A path this process created exclusively and owns until renamed or dropped.
    pub(crate) fn created(path: PathBuf) -> Self {
        Self {
            path,
            remove_on_drop: true,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn disarm(&mut self) {
        self.remove_on_drop = false;
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        if self.remove_on_drop {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collision_with_an_existing_temp_path_does_not_delete_it() {
        let temp = tempfile::tempdir().expect("temp dir");
        let path = temp.path().join("collision");
        fs::write(&path, b"keep").expect("write existing file");

        let temp_path = TempPath::new(path.clone());
        assert!(
            platform::create_temp_file(temp_path.path()).is_err(),
            "create_new must fail on collision"
        );
        drop(temp_path);

        assert_eq!(fs::read(&path).expect("read existing file"), b"keep");
    }
}
