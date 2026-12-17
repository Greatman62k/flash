use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{Error, Result};
use crate::platform;
use crate::vault::fs::write_atomic_path;
use crate::vault::{EntryKind, ObjectKind, Vault};

use super::SnapshotFile;

static NEXT_SYMLINK_TEMP: AtomicU64 = AtomicU64::new(0);

pub(super) fn prepare_new_target(target: &Path) -> Result<PathBuf> {
    if target.as_os_str().is_empty() {
        return Err(Error::InvalidTarget {
            path: target.to_path_buf(),
            reason: "target path is empty",
        });
    }
    let absolute = lexical_absolute(target)?;
    let mut current = PathBuf::new();
    let mut missing = false;
    for component in absolute.components() {
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                // macOS exposes /var and /tmp as top-level symlinks. Allow a
                // symlink directly under the filesystem root, but reject any
                // deeper symlink in the target path.
                let root_level = current
                    .parent()
                    .is_some_and(|parent| parent.parent().is_none());
                if !root_level {
                    return Err(Error::InvalidTarget {
                        path: target.to_path_buf(),
                        reason: "target path contains a symlink",
                    });
                }
            }
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(_) => {
                return Err(Error::InvalidTarget {
                    path: target.to_path_buf(),
                    reason: "target path contains a non-directory",
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing = true;
                break;
            }
            Err(error) => return Err(io_error("stat", &current, error)),
        }
    }
    if missing {
        fs::create_dir_all(&absolute).map_err(|error| io_error("create", target, error))?;
        return Ok(absolute);
    }

    let metadata =
        fs::symlink_metadata(&absolute).map_err(|error| io_error("stat", target, error))?;
    if metadata.file_type().is_symlink() {
        return Err(Error::InvalidTarget {
            path: target.to_path_buf(),
            reason: "target path is a symlink",
        });
    }
    if !metadata.is_dir() {
        return Err(Error::InvalidTarget {
            path: target.to_path_buf(),
            reason: "target is not a directory",
        });
    }
    let mut entries = fs::read_dir(&absolute).map_err(|error| io_error("read", target, error))?;
    if entries.next().is_some() {
        return Err(Error::TargetNotEmpty {
            path: target.to_path_buf(),
        });
    }
    Ok(absolute)
}

fn lexical_absolute(target: &Path) -> Result<PathBuf> {
    let joined = if target.is_absolute() {
        target.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| io_error("read current directory", target, error))?
            .join(target)
    };
    let mut out = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(name) => out.push(name),
        }
    }
    Ok(out)
}

pub(super) fn write_snapshot_file(vault: &Vault, root: &Path, file: &SnapshotFile) -> Result<()> {
    let target = root.join(&file.path);
    if let Some(parent) = file.path.parent() {
        create_parent_dirs(root, parent)?;
    }
    match file.kind {
        EntryKind::Directory => create_directory(&target, &file.path),
        EntryKind::File | EntryKind::ExecutableFile => {
            let bytes = vault.read_object(ObjectKind::Blob, file.id)?;
            write_atomic_path(&target, &bytes)?;
            set_mode(&target, file.mode)?;
            Ok(())
        }
        EntryKind::Symlink => {
            let bytes = vault.read_object(ObjectKind::Blob, file.id)?;
            let link_target = path_from_bytes(&bytes)?;
            write_symlink_atomic(&target, &link_target)
        }
    }
}

pub(super) fn apply_directory_modes(root: &Path, entries: &[&SnapshotFile]) -> Result<()> {
    let mut directories: Vec<&SnapshotFile> = entries
        .iter()
        .copied()
        .filter(|entry| entry.kind == EntryKind::Directory)
        .collect();
    directories.sort_by(|left, right| {
        right
            .path
            .components()
            .count()
            .cmp(&left.path.components().count())
    });
    for directory in directories {
        let target = root.join(&directory.path);
        set_mode(&target, directory.mode)?;
    }
    Ok(())
}

fn create_directory(target: &Path, relative: &Path) -> Result<()> {
    match fs::symlink_metadata(target) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(Error::InvalidWorkspace {
            path: relative.to_path_buf(),
            reason: "refusing to replace a symlink with a directory",
        }),
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(Error::InvalidWorkspace {
            path: relative.to_path_buf(),
            reason: "a file is in the way of a directory",
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(target).map_err(|error| io_error("create", target, error))
        }
        Err(error) => Err(io_error("stat", target, error)),
    }
}

fn create_parent_dirs(root: &Path, relative: &Path) -> Result<()> {
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(Error::InvalidWorkspace {
                path: root.join(relative),
                reason: "parent path contains a non-normal component",
            });
        };
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_dir() => {}
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(Error::InvalidWorkspace {
                    path: current,
                    reason: "refusing to follow a symlink",
                });
            }
            Ok(_) => {
                return Err(Error::InvalidWorkspace {
                    path: current,
                    reason: "parent is not a directory",
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&current).map_err(|error| io_error("create", &current, error))?;
            }
            Err(error) => return Err(io_error("stat", &current, error)),
        }
    }
    Ok(())
}

pub(super) fn remove_workspace_entry(root: &Path, relative: &Path) -> Result<()> {
    if let Some(parent) = relative.parent() {
        create_parent_dirs(root, parent)?;
    }
    let path = root.join(relative);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            fs::remove_dir(&path).map_err(|error| io_error("remove", &path, error))
        }
        Ok(_) => fs::remove_file(&path).map_err(|error| io_error("remove", &path, error)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error("stat", &path, error)),
    }
}

pub(super) fn should_remove_extra(path: &Path, exact: bool) -> bool {
    if is_git_objects(path) {
        return false;
    }
    exact || is_git_metadata(path)
}

fn is_git_objects(path: &Path) -> bool {
    let mut components = path.components();
    matches!(components.next(), Some(Component::Normal(name)) if name == std::ffi::OsStr::new(".git"))
        && matches!(components.next(), Some(Component::Normal(name)) if name == std::ffi::OsStr::new("objects"))
}

fn is_git_metadata(path: &Path) -> bool {
    let mut components = path.components();
    matches!(components.next(), Some(Component::Normal(name)) if name == std::ffi::OsStr::new(".git"))
        && !is_git_objects(path)
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|error| io_error("set permissions on", path, error))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn write_symlink_atomic(target: &Path, link_target: &Path) -> Result<()> {
    let parent = target.parent().ok_or(Error::InvalidTarget {
        path: target.to_path_buf(),
        reason: "target has no parent",
    })?;
    let sequence = NEXT_SYMLINK_TEMP.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(".flash-link-{}-{sequence}", std::process::id()));
    std::os::unix::fs::symlink(link_target, &temp)
        .map_err(|error| io_error("create symlink", &temp, error))?;
    if let Err(error) = fs::rename(&temp, target) {
        let _ = fs::remove_file(&temp);
        return Err(io_error("rename symlink", target, error));
    }
    platform::sync_dir(parent).map_err(|error| io_error("sync directory", parent, error))
}

#[cfg(not(unix))]
fn write_symlink_atomic(target: &Path, _link_target: &Path) -> Result<()> {
    Err(Error::InvalidTarget {
        path: target.to_path_buf(),
        reason: "symlink restore is not supported on this platform",
    })
}

#[cfg(unix)]
pub(super) fn name_to_path(name: &[u8]) -> Result<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    Ok(PathBuf::from(OsString::from_vec(name.to_vec())))
}

#[cfg(not(unix))]
pub(super) fn name_to_path(name: &[u8]) -> Result<PathBuf> {
    String::from_utf8(name.to_vec())
        .map(PathBuf::from)
        .map_err(|_| Error::InvalidWorkspace {
            path: PathBuf::from("."),
            reason: "tree name is not valid UTF-8",
        })
}

#[cfg(unix)]
pub(super) fn path_to_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;

    path.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
pub(super) fn path_to_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().as_bytes().to_vec()
}

#[cfg(unix)]
pub(super) fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    Ok(PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

#[cfg(not(unix))]
pub(super) fn path_from_bytes(bytes: &[u8]) -> Result<PathBuf> {
    String::from_utf8(bytes.to_vec())
        .map(PathBuf::from)
        .map_err(|_| Error::InvalidWorkspace {
            path: PathBuf::from("."),
            reason: "symlink target is not valid UTF-8",
        })
}

pub(super) fn io_error(action: &'static str, path: &Path, source: std::io::Error) -> Error {
    Error::Io {
        action,
        path: path.to_path_buf(),
        source,
    }
}
