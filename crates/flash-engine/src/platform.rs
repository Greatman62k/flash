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
    rustix::fs::fcntl_fullfsync(file).map_err(io::Error::from)
}

/// Flush a file to durable storage.
#[cfg(not(target_os = "macos"))]
pub fn sync_file(file: &File) -> io::Result<()> {
    file.sync_all()
}

/// Flush a directory entry to durable storage.
#[cfg(target_os = "macos")]
pub fn sync_dir(path: &Path) -> io::Result<()> {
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
    File::open(path)?.sync_all()
}

/// Available bytes on the filesystem containing `path`.
pub fn available_bytes(path: &Path) -> io::Result<u64> {
    let stat = rustix::fs::statvfs(path).map_err(io::Error::from)?;
    Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
}
