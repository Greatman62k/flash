//! An unreadable or sparse file stops every save, and holds data no snapshot
//! has. A file may be renamed out of every project, which deletes and overwrites
//! nothing. A locked folder is left for a person to unlock.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use crate::{project, trust};

/// Whether `args` to `mv` are `-n SOURCE NEW_NAME`, where the source cannot be
/// saved and the new name is free, outside every project and on the same disk.
/// `-n` and the free name keep `mv` from overwriting, and the same disk keeps
/// it a rename, with no copy and delete.
pub(super) fn moves_aside(args: &[&str], cwd: &Path) -> bool {
    let (["-n", source, target] | ["-n", "--", source, target]) = args else {
        return false;
    };
    if !written_out(source) || !written_out(target) || target.ends_with('/') {
        return false;
    }
    let (source, target) = (cwd.join(source), cwd.join(target));
    let Ok(found) = fs::symlink_metadata(&source) else {
        return false;
    };
    found.is_file() && cannot_be_saved(&source) && is_free_outside(&target, found.dev())
}

/// A name the shell hands over unchanged, and not an option.
fn written_out(name: &str) -> bool {
    !name.starts_with('-') && !name.contains(['$', '`', '*', '?', '[', '{', '~'])
}

fn denied<T>(result: std::io::Result<T>) -> bool {
    result.is_err_and(|error| error.kind() == ErrorKind::PermissionDenied)
}

fn cannot_be_saved(file: &Path) -> bool {
    denied(fs::File::open(file)) || flash_engine::has_refused_holes(file).unwrap_or(false)
}

fn is_free_outside(target: &Path, device: u64) -> bool {
    let free = fs::symlink_metadata(target).is_err_and(|error| error.kind() == ErrorKind::NotFound);
    let Some(parent) = target.parent().and_then(|dir| fs::canonicalize(dir).ok()) else {
        return false;
    };
    free && fs::metadata(&parent).is_ok_and(|found| found.dev() == device) && in_no_project(&parent)
}

/// False when the projects cannot all be read.
fn in_no_project(folder: &Path) -> bool {
    let Ok(trusted) = trust::trusted_home() else {
        return false;
    };
    let Ok(enrolled) = project::enrolled_projects_report(&trusted.path) else {
        return false;
    };
    enrolled.errors.is_empty()
        && !enrolled.projects.iter().any(|found| {
            fs::canonicalize(&found.workspace).is_ok_and(|workspace| folder.starts_with(workspace))
        })
}
