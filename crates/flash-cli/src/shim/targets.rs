//! Resolve `rm` and `mv` operands to enrolled workspace paths.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

use super::mv_args::{self, MvArgs};
use super::option_order::OptionOrder;

#[derive(Clone, Copy)]
pub(super) enum TargetKind {
    RemovedOrMoved,
    Destination,
    Unknown,
}

pub(super) struct TargetPath {
    pub(super) path: PathBuf,
    kind: TargetKind,
}

/// A target that makes every enrolled workspace count as affected. Used when
/// the operands cannot be understood well enough to say where a command writes.
fn unknown_target() -> Vec<TargetPath> {
    vec![TargetPath {
        path: PathBuf::new(),
        kind: TargetKind::Unknown,
    }]
}

pub(super) fn target_paths(
    tool: &str,
    current: &Path,
    args: &[OsString],
    order: OptionOrder,
) -> Vec<TargetPath> {
    if has_ambiguous_non_utf8_option(args) {
        // An option-like argument with non-UTF-8 bytes may be an attached
        // target-directory or another value-taking option. Do not guess where
        // the operation will write; checkpoint every enrolled workspace.
        return unknown_target();
    }

    match tool {
        "rm" => rm_targets(current, args, order),
        "mv" => mv_targets(current, args, order),
        _ => Vec::new(),
    }
}

fn has_ambiguous_non_utf8_option(args: &[OsString]) -> bool {
    let mut options = true;
    for arg in args {
        if options && arg == "--" {
            options = false;
            continue;
        }
        if options && arg.to_str().is_none() && arg.as_encoded_bytes().starts_with(b"-") {
            return true;
        }
    }
    false
}

fn rm_targets(current: &Path, args: &[OsString], order: OptionOrder) -> Vec<TargetPath> {
    let mut targets = Vec::new();
    let mut options_done = false;
    for arg in args {
        if !options_done && arg == "--" {
            options_done = true;
            continue;
        }
        if !options_done
            && arg
                .to_str()
                .is_some_and(|value| value.starts_with('-') && value != "-")
        {
            continue;
        }
        // Under `POSIXLY_CORRECT` this operand ends the options, so a later
        // `-rf` or `--` is the name of a file.
        options_done |= order.ends_at_first_operand();
        targets.extend(
            operand_paths(current, arg)
                .into_iter()
                .map(|path| TargetPath {
                    path,
                    kind: TargetKind::RemovedOrMoved,
                }),
        );
    }
    targets
}

fn mv_targets(current: &Path, args: &[OsString], order: OptionOrder) -> Vec<TargetPath> {
    let parsed = mv_args::parse(args, order);
    if parsed.unrecognized_option {
        return unknown_target();
    }
    let Some((sources, destination, destination_is_directory)) = mv_destination(current, parsed)
    else {
        return Vec::new();
    };
    build_mv_targets(current, &sources, &destination, destination_is_directory)
}

fn mv_destination(current: &Path, mut parsed: MvArgs) -> Option<(Vec<OsString>, OsString, bool)> {
    if let Some(directory) = parsed.target_directory {
        return Some((parsed.sources, directory, true));
    }
    if parsed.sources.len() < 2 {
        return None;
    }
    let destination = parsed.sources.pop()?;
    let is_directory = !parsed.no_target_directory
        && fs::metadata(resolve_argument_path(current, &destination))
            .is_ok_and(|metadata| metadata.is_dir());
    Some((parsed.sources, destination, is_directory))
}

fn build_mv_targets(
    current: &Path,
    sources: &[OsString],
    destination: &OsStr,
    destination_is_directory: bool,
) -> Vec<TargetPath> {
    let mut targets = Vec::with_capacity(sources.len() + 1);
    let mut names = Vec::with_capacity(sources.len());
    for source in sources {
        let paths = operand_paths(current, source);
        names.extend(
            paths
                .first()
                .and_then(|entry| entry.file_name())
                .map(OsStr::to_os_string),
        );
        targets.extend(paths.into_iter().map(|path| TargetPath {
            path,
            kind: TargetKind::RemovedOrMoved,
        }));
    }
    if destination_is_directory {
        let directory = resolve_directory_path(current, destination);
        for name in names {
            targets.push(TargetPath {
                path: directory.join(name),
                kind: TargetKind::Destination,
            });
        }
    } else {
        targets.extend(
            operand_paths(current, destination)
                .into_iter()
                .map(|path| TargetPath {
                    path,
                    kind: TargetKind::Destination,
                }),
        );
    }
    targets
}

pub(super) fn targets_affect_workspace(targets: &[TargetPath], workspace: &Path) -> bool {
    targets.iter().any(|target| match target.kind {
        TargetKind::RemovedOrMoved => {
            target.path.starts_with(workspace) || workspace.starts_with(&target.path)
        }
        TargetKind::Destination => target.path.starts_with(workspace),
        TargetKind::Unknown => true,
    })
}

/// A trailing `/` or `/.` makes the kernel follow a final symlink. GNU
/// `rm -r link/` empties the directory `link` points to, even when `link`
/// itself lives outside it, so such an operand also affects what it resolves to.
fn follows_final_symlink(arg: &OsStr) -> bool {
    let bytes = arg.as_encoded_bytes();
    bytes.ends_with(b"/") || bytes.ends_with(b"/.")
}

/// Every path an operand can affect: the entry itself and, when the operand
/// forces symlink resolution, the directory it resolves to.
fn operand_paths(current: &Path, arg: &OsStr) -> Vec<PathBuf> {
    let entry = resolve_entry_path(current, arg);
    if !follows_final_symlink(arg) {
        return vec![entry];
    }
    let followed = resolve_directory_path(current, arg);
    if followed == entry {
        vec![entry]
    } else {
        vec![entry, followed]
    }
}

/// Resolve a path's parent but preserve its final component. `rm` and the
/// source side of `mv` operate on a symlink itself, not on its referent.
fn resolve_entry_path(current: &Path, arg: &OsStr) -> PathBuf {
    let absolute = absolute_path(current, arg);
    let Some(name) = absolute.file_name() else {
        return resolve_directory_absolute(&absolute);
    };
    let parent = absolute.parent().unwrap_or(Path::new("/"));
    normalize_absolute(&resolve_directory_absolute(parent).join(name))
}

/// Resolve a directory-like path, following existing symlinks and rebuilding
/// a not-yet-existing suffix from its nearest existing ancestor.
fn resolve_directory_path(current: &Path, arg: &OsStr) -> PathBuf {
    resolve_directory_absolute(&absolute_path(current, arg))
}

fn resolve_argument_path(current: &Path, arg: &OsStr) -> PathBuf {
    let absolute = absolute_path(current, arg);
    fs::canonicalize(&absolute).unwrap_or_else(|_| resolve_entry_path(current, arg))
}

fn absolute_path(current: &Path, arg: &OsStr) -> PathBuf {
    let path = Path::new(arg);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        current.join(path)
    }
}

fn resolve_directory_absolute(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }

    let mut ancestor = path.to_path_buf();
    let mut suffix = Vec::new();
    while fs::canonicalize(&ancestor).is_err() {
        let Some(name) = ancestor.file_name() else {
            break;
        };
        suffix.push(name.to_os_string());
        if !ancestor.pop() {
            break;
        }
    }
    let mut resolved =
        fs::canonicalize(&ancestor).unwrap_or_else(|_| normalize_absolute(&ancestor));
    for component in suffix.iter().rev() {
        resolved.push(component);
    }
    normalize_absolute(&resolved)
}

fn normalize_absolute(path: &Path) -> PathBuf {
    use std::path::Component;

    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if normalized.file_name().is_some() {
                    normalized.pop();
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

#[cfg(test)]
#[path = "targets_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "targets_posix_tests.rs"]
mod posix_tests;
