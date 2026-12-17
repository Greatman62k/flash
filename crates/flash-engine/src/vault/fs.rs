use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{Error, Result};
use crate::platform;
use crate::types::ObjectId;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

pub(crate) fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    write_atomic_path(&dir.join(name), bytes)
}

pub(crate) fn write_atomic_path(target: &Path, bytes: &[u8]) -> Result<()> {
    let parent = target.parent().ok_or(Error::InvalidVaultLayout {
        path: target.to_path_buf(),
        reason: "target has no parent directory",
    })?;
    let temp = TempPath::new(unique_temp_path(parent));
    let mut file = platform::create_temp_file(temp.path())
        .map_err(|error| io_error("create temporary file", temp.path(), error))?;
    file.write_all(bytes)
        .map_err(|error| io_error("write temporary file", temp.path(), error))?;
    platform::sync_file(&file)
        .map_err(|error| io_error("sync temporary file", temp.path(), error))?;
    drop(file);
    rename_temp(temp, target, parent)
}

pub(crate) fn rename_temp(mut temp: TempPath, target: &Path, parent: &Path) -> Result<()> {
    fs::rename(temp.path(), target).map_err(|error| io_error("rename", target, error))?;
    temp.disarm();
    platform::sync_dir(parent).map_err(|error| io_error("sync directory", parent, error))
}

pub(crate) fn hash_file(path: &Path) -> Result<ObjectId> {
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
    dir.join(format!(".tmp-{}-{sequence}", std::process::id()))
}

pub(crate) struct TempPath {
    path: PathBuf,
    remove_on_drop: bool,
}

impl TempPath {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self {
            path,
            remove_on_drop: true,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    fn disarm(&mut self) {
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
