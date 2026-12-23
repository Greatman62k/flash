//! Writing files that belong to the user, such as shell startup files and
//! service definitions. Flash's own data uses `project::write_private_atomic`,
//! which makes the file and its folder private. That must not happen here.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result};
use flash_engine::platform;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// Replace `file` atomically. An existing file keeps its permissions and a new
/// one gets the usual default. Existing folders are not changed. A symlinked
/// file is written through its link, so the link stays.
pub(crate) fn write(file: &Path, contents: &[u8]) -> Result<()> {
    let existing = match fs::symlink_metadata(file) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error).with_context(|| format!("stat {}", file.display())),
    };
    if existing.as_ref().is_some_and(fs::Metadata::is_symlink) {
        return fs::write(file, contents).with_context(|| format!("write {}", file.display()));
    }
    let parent = file.parent().context("file has no parent directory")?;
    fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    let name = file
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(".{name}.flash.{}.{sequence}", std::process::id()));
    // An existing file may be private: stay private until its mode is applied.
    let mode = if existing.is_some() { 0o600 } else { 0o666 };
    let written = (|| -> Result<()> {
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temp)
            .with_context(|| format!("create {}", temp.display()))?;
        out.write_all(contents)
            .with_context(|| format!("write {}", temp.display()))?;
        if let Some(metadata) = &existing {
            out.set_permissions(metadata.permissions())
                .with_context(|| format!("set permissions on {}", temp.display()))?;
        }
        platform::sync_file(&out).with_context(|| format!("sync {}", temp.display()))?;
        fs::rename(&temp, file).with_context(|| format!("replace {}", file.display()))?;
        platform::sync_dir(parent).with_context(|| format!("sync {}", parent.display()))
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).expect("metadata").permissions().mode() & 0o7777
    }

    #[test]
    fn replacing_a_file_keeps_its_mode_and_the_folder_mode() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dir = temp.path().join("unit");
        fs::create_dir(&dir).expect("dir");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).expect("chmod");
        let file = dir.join("flash.service");
        for bits in [0o600, 0o664] {
            fs::write(&file, "old").expect("write");
            fs::set_permissions(&file, fs::Permissions::from_mode(bits)).expect("chmod");
            write(&file, b"new").expect("replace");
            assert_eq!(fs::read(&file).expect("read"), b"new");
            assert_eq!((mode(&file), mode(&dir)), (bits, 0o755));
        }
        assert_eq!(
            fs::read_dir(&dir).expect("list").count(),
            1,
            "no temp file left"
        );
    }

    #[test]
    fn a_symlink_stays_a_symlink() {
        let temp = tempfile::tempdir().expect("tempdir");
        let target = temp.path().join("dotfile");
        let link = temp.path().join(".zshrc");
        fs::write(&target, "old").expect("write");
        symlink(&target, &link).expect("symlink");
        write(&link, b"new").expect("write through link");
        assert!(fs::symlink_metadata(&link).expect("stat").is_symlink());
        assert_eq!(fs::read(&target).expect("read"), b"new");
    }
}
