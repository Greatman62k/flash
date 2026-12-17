//! Small platform-specific filesystem operations.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::Path;

/// Free-space floor for protected writes.
pub const FREE_SPACE_FLOOR: u64 = 2 * 1024 * 1024 * 1024;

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
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

/// Enforce private file permissions.
#[cfg(not(unix))]
pub fn set_private_file(_path: &Path) -> io::Result<()> {
    Ok(())
}

/// Open a vault file, creating it privately when missing.
pub fn open_private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    set_private_file(path)?;
    Ok(file)
}

/// Create a new private temporary file.
pub fn create_temp_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    set_private_file(path)?;
    Ok(file)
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
pub fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

/// Available bytes on the filesystem containing `path`.
pub fn available_bytes(path: &Path) -> io::Result<u64> {
    let stat = rustix::fs::statvfs(path).map_err(io::Error::from)?;
    Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
}
