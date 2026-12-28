//! Small platform-specific filesystem operations.

#[cfg(not(unix))]
use std::fs::OpenOptions;
use std::fs::{self, File};
use std::io;
use std::path::Path;

/// Free-space floor for protected writes.
pub const FREE_SPACE_FLOOR: u64 = 2 * 1024 * 1024 * 1024;
/// Free-space floor for the safety copy taken before a restore or undo.
pub const RESTORE_FREE_SPACE_FLOOR: u64 = 256 * 1024 * 1024;

/// Create a directory tree with private directory permissions.
pub fn create_private_dir_all(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;

        let mut builder = fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        builder.create(path)?;
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(path)?;
    }
    set_private_dir(path)
}

/// Enforce private directory permissions.
#[cfg(unix)]
pub fn set_private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let metadata = fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to change permissions through a symlink",
        ));
    }
    if metadata.permissions().mode() & 0o7777 == 0o700 {
        return Ok(());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

/// Enforce private directory permissions.
#[cfg(not(unix))]
pub fn set_private_dir(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// Enforce private file permissions.
#[cfg(unix)]
pub fn set_private_file(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    set_private_file_from_metadata(path, &metadata)
}

/// Enforce private file permissions using metadata the caller already read.
#[cfg(unix)]
pub fn set_private_file_from_metadata(path: &Path, metadata: &fs::Metadata) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    if metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to change permissions through a symlink",
        ));
    }
    if metadata.permissions().mode() & 0o7777 == 0o600 {
        return Ok(());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(unix)]
fn set_private_file_fd(file: &File) -> io::Result<()> {
    rustix::fs::fchmod(file, rustix::fs::Mode::from(0o600)).map_err(io::Error::from)
}

/// Enforce private file permissions.
#[cfg(not(unix))]
pub fn set_private_file(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// Enforce private file permissions using metadata the caller already read.
#[cfg(not(unix))]
pub fn set_private_file_from_metadata(_path: &Path, _metadata: &fs::Metadata) -> io::Result<()> {
    Ok(())
}

/// Open a vault file, creating it privately when missing.
pub fn open_private_file(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        let fd = rustix::fs::openat(
            rustix::fs::CWD,
            path,
            rustix::fs::OFlags::RDWR
                | rustix::fs::OFlags::CREATE
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::from(0o600),
        )
        .map_err(io::Error::from)?;
        let file = File::from(fd);
        set_private_file_fd(&file)?;
        Ok(file)
    }
    #[cfg(not(unix))]
    {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        let file = options.open(path)?;
        set_private_file(path)?;
        Ok(file)
    }
}

/// Create a new private temporary file.
pub fn create_temp_file(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        let fd = rustix::fs::openat(
            rustix::fs::CWD,
            path,
            rustix::fs::OFlags::RDWR
                | rustix::fs::OFlags::CREATE
                | rustix::fs::OFlags::EXCL
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::from(0o600),
        )
        .map_err(io::Error::from)?;
        let file = File::from(fd);
        set_private_file_fd(&file)?;
        Ok(file)
    }
    #[cfg(not(unix))]
    {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        let file = options.open(path)?;
        set_private_file(path)?;
        Ok(file)
    }
}

/// Flush a file to durable storage.
#[cfg(target_os = "macos")]
pub fn sync_file(file: &File) -> io::Result<()> {
    let _perf_fn = crate::perf::span("fsync.file");
    rustix::fs::fcntl_fullfsync(file).map_err(io::Error::from)
}

/// Flush a file to durable storage.
#[cfg(not(target_os = "macos"))]
pub fn sync_file(file: &File) -> io::Result<()> {
    let _perf_fn = crate::perf::span("fsync.file");
    file.sync_all()
}

/// Flush a directory entry to durable storage.
#[cfg(target_os = "macos")]
pub fn sync_dir(path: &Path) -> io::Result<()> {
    let _perf_fn = crate::perf::span("fsync.dir");
    let file = File::open(path)?;
    match rustix::fs::fcntl_fullfsync(&file) {
        Ok(()) => Ok(()),
        Err(error) => {
            let error = io::Error::from(error);
            // Some macOS filesystems reject F_FULLFSYNC on directories.
            // Fall back to fsync only for unsupported operations.
            if matches!(
                error.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
            ) {
                file.sync_all()
            } else {
                Err(error)
            }
        }
    }
}

/// Flush a directory entry to durable storage.
#[cfg(not(target_os = "macos"))]
pub fn sync_dir(path: &Path) -> io::Result<()> {
    let _perf_fn = crate::perf::span("fsync.dir");
    File::open(path)?.sync_all()
}

/// Filesystems on which `syncfs` was seen to make the next store through a
/// memory mapping move the timestamps again: ext4, XFS and Btrfs. Not tmpfs,
/// ramfs or overlay, where it does not always.
#[cfg(target_os = "linux")]
const FLUSHABLE_MAGIC: [u64; 3] = [0xEF53, 0x5846_5342, 0x9123_683E];

/// What a flush before a scan lets the stat cache trust afterwards.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Flush {
    /// The time and device of the flush; `None` if nothing was flushed.
    covered: Option<(u64, u64)>,
}

impl Flush {
    /// The time to record for a file on `device`. 0, never trust the entry,
    /// unless the flush covered that device.
    pub(crate) fn time_for(self, device: u64) -> u64 {
        match self.covered {
            Some((at_ms, flushed)) if flushed == device => at_ms,
            _ => 0,
        }
    }
}

/// Write back dirty pages before a scan. A store through a memory mapping to a
/// page that is already dirty leaves the file's timestamps alone; after the
/// write-back, the next store updates them again. Only the workspace's own
/// filesystem is flushed, so files on anything mounted inside it are not covered.
#[cfg(target_os = "linux")]
pub(crate) fn flush_mapped_writes(workspace: &Path) -> io::Result<Flush> {
    let directory = File::open(workspace)?;
    let kind = rustix::fs::fstatfs(&directory)?.f_type as u64;
    if !FLUSHABLE_MAGIC.contains(&kind) {
        return Ok(Flush { covered: None });
    }
    let device = rustix::fs::fstat(&directory)?.st_dev;
    let started = crate::vault::cache::now_ms();
    rustix::fs::syncfs(&directory)?;
    Ok(Flush {
        covered: Some((started, device)),
    })
}

/// Nothing has been verified on other systems, so nothing is trusted there.
#[cfg(not(target_os = "linux"))]
pub(crate) fn flush_mapped_writes(_workspace: &Path) -> io::Result<Flush> {
    Ok(Flush { covered: None })
}

#[cfg(all(test, target_os = "linux"))]
mod flush_tests {
    use std::os::unix::fs::MetadataExt;

    use super::*;

    #[test]
    fn only_the_flushed_device_is_trusted() {
        let temp = tempfile::tempdir_in(".").expect("temp dir");
        let device = std::fs::metadata(temp.path()).expect("stat").dev();
        let flush = flush_mapped_writes(temp.path()).expect("flush");
        assert!(flush.time_for(device) > 0, "the build disk was not flushed");
        assert_eq!(flush.time_for(device.wrapping_add(1)), 0);
    }

    #[test]
    fn tmpfs_is_never_trusted() {
        let Ok(temp) = tempfile::tempdir_in("/dev/shm") else {
            return;
        };
        let device = std::fs::metadata(temp.path()).expect("stat").dev();
        let flush = flush_mapped_writes(temp.path()).expect("flush");
        assert_eq!(flush.time_for(device), 0);
    }
}

/// Available bytes on the filesystem containing `path`.
pub fn available_bytes(path: &Path) -> io::Result<u64> {
    let stat = rustix::fs::statvfs(path).map_err(io::Error::from)?;
    Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
}
