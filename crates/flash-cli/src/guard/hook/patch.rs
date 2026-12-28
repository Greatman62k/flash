//! File edits from an agent's own edit tools.
//!
//! An edit is data, so nothing in its text is a command. Only the files it
//! names matter: they are saved first, and they may not be Flash's saved state.

use std::path::{Component, Path, PathBuf};

use super::switch_off::Protected;
use super::{PERSON_ONLY, parse, settings};

/// The files a patch names. Codex and Hermes write almost the same headers;
/// Hermes moves a file with `*** Move File: a -> b`.
pub(crate) fn patch_targets(patch: &str) -> Vec<PathBuf> {
    patch
        .lines()
        .flat_map(header_files)
        .map(PathBuf::from)
        .collect()
}

fn header_files(line: &str) -> Vec<&str> {
    let Some(header) = line.trim().strip_prefix("***") else {
        return Vec::new();
    };
    let Some((verb, rest)) = header.trim_start().split_once(char::is_whitespace) else {
        return Vec::new();
    };
    let rest = rest.trim_start();
    let file = match verb {
        "Add" | "Update" | "Delete" | "Move" => rest.strip_prefix("File:"),
        _ => None,
    };
    if verb == "Move" {
        // Codex's `*** Move to: b`, or Hermes's `*** Move File: a -> b`.
        if let Some(to) = rest.strip_prefix("to:") {
            return vec![to.trim()];
        }
        return file.map_or_else(Vec::new, |pair| pair.split("->").map(str::trim).collect());
    }
    file.map(str::trim).into_iter().collect()
}

/// `files` as the edit will reach them on disk.
pub(crate) fn resolve_targets(files: &[PathBuf], cwd: &Path) -> Vec<PathBuf> {
    files
        .iter()
        .map(|file| {
            // Patch headers may name a file from the home folder.
            let full = file.to_str().and_then(|file| parse::expand(cwd, file));
            real_path(&full.unwrap_or_else(|| cwd.join(file)))
        })
        .collect()
}

/// Why an agent may not write one of `targets`. `written` is the edit as the
/// agent sent it.
pub(crate) fn edit_refusal(
    targets: &[PathBuf],
    written: &str,
    home: &Path,
) -> Option<&'static str> {
    let protected = Protected::load(home);
    let user_home = crate::project::home_dir().unwrap_or_default();
    // A settings file may be edited if its hook settings come out the same.
    let kept = settings::keeps_hook(targets, written, &user_home);
    let home = real_path(home);
    let state = [
        real_path(&home.join("projects")),
        real_path(&home.join("enrolled")),
    ];
    targets
        .iter()
        .any(|target| {
            (!kept && (protected.inside(target) || protected.turns_off(target, written)))
                || state.iter().any(|dir| target.starts_with(dir))
                || (target.starts_with(&home)
                    && target.file_name().is_some_and(|name| name == "DISABLED"))
        })
        .then_some(PERSON_ONLY)
}

/// `path` with `..` and symlinks resolved, also where its end does not exist yet.
pub(super) fn real_path(path: &Path) -> PathBuf {
    let mut real = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                real.pop();
            }
            other => {
                real.push(other);
                if let Ok(resolved) = real.canonicalize() {
                    real = resolved;
                }
            }
        }
    }
    real
}
