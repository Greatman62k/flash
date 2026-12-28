//! Whether a copy or move writes over something protected, or moves it away.

use std::fs;
use std::path::{Path, PathBuf};

use super::parse::{self, Run};
use super::switch_off::{Protected, named};

/// What a copy command line asks for.
struct Copy {
    sources: Vec<String>,
    into: String,
    /// `-T`: the destination is the copy itself, not a folder to put it in.
    onto: bool,
}

fn copy_of(run: &Run) -> Option<Copy> {
    let mut operands = Vec::new();
    let mut into = None;
    let mut onto = false;
    let mut args = run.args.iter();
    // To rsync, `-t` means "keep times".
    let takes_target = run.program != "rsync";
    while let Some(arg) = args.next() {
        let short = arg.starts_with('-') && !arg.starts_with("--");
        if takes_target && (arg == "--target-directory" || (short && arg.ends_with('t'))) {
            into = args.next().cloned();
        } else if let Some(dir) = arg.strip_prefix("--target-directory=") {
            into = Some(dir.to_string());
        } else if takes_target && (arg == "--no-target-directory" || (short && arg.contains('T'))) {
            onto = true;
        } else if !arg.starts_with('-') {
            operands.push(arg.clone());
        }
    }
    let into = into.or_else(|| operands.pop())?;
    Some(Copy {
        sources: operands,
        into,
        onto,
    })
}

pub(super) fn copies_over(protected: &Protected, run: &Run, text: &str) -> bool {
    let Some(copy) = copy_of(run) else {
        return false;
    };
    let moves = run.program == "mv" || run.args.iter().any(|arg| arg == "--remove-source-files");
    if moves
        && named(protected, run, &copy.sources)
            .iter()
            .any(|source| protected.covers(source))
    {
        return true;
    }
    let Some(destination) = protected.path(&run.cwd, &copy.into) else {
        return false;
    };
    let deletes = run.program == "rsync" && run.args.iter().any(|arg| arg.starts_with("--del"));
    if deletes && protected.covers(&destination) {
        return true;
    }
    let hit = |target: &Path| protected.inside(target) || protected.turns_off(target, text);
    // `cp` and `rsync` merge a folder into one that is there. `mv` does not.
    let merges = matches!(run.program.as_str(), "cp" | "rsync");
    let parents = run.args.iter().any(|arg| arg == "--parents");
    if copy.sources.is_empty() || !destination.is_dir() || copy.onto {
        return hit(&destination)
            || (merges
                && copy.onto
                && copy
                    .sources
                    .iter()
                    .any(|source| merges_over(protected, run, source, &destination)));
    }
    copy.sources.iter().any(|source| {
        // `dir/` and `dir/.` copy what is in the folder, not the folder.
        if source.ends_with('/') || source.ends_with("/.") {
            return protected.covers(&destination);
        }
        let name = if parents {
            Some(Path::new(source).as_os_str())
        } else {
            Path::new(source).file_name()
        };
        name.is_some_and(|name| {
            let target = destination.join(name);
            hit(&target) || (merges && merges_over(protected, run, source, &target))
        })
    })
}

/// Whether copying the folder `source` to `target`, a folder around something
/// protected, brings a file that lands on it.
fn merges_over(protected: &Protected, run: &Run, source: &str, target: &Path) -> bool {
    // A source built while the line runs cannot be looked into. Refuse it when
    // it still names the folder, as in `$DOTFILES/.claude`.
    let Some(source) = protected.path(&run.cwd, source) else {
        let named = Path::new(source)
            .file_name()
            .is_some_and(|name| !name.to_string_lossy().contains('$'));
        return named && protected.covers(target);
    };
    let found = matching(&source);
    // Not there yet, so it may hold anything by the time it is copied.
    if found.is_empty() {
        return protected.covers(target);
    }
    found.iter().any(|source| {
        // A pattern's target is the name each match really gets.
        let target = match (target.file_name(), source.file_name()) {
            (Some(last), Some(name)) if is_pattern(&last.to_string_lossy()) => {
                target.with_file_name(name)
            }
            _ => target.to_path_buf(),
        };
        protected.under(&target).any(|rest| {
            let brought = source.join(rest);
            brought.symlink_metadata().is_ok()
        })
    })
}

fn is_pattern(name: &str) -> bool {
    name.contains(['*', '?', '[', '{'])
}

/// The files `source` stands for: itself, or what its last part matches.
fn matching(source: &Path) -> Vec<PathBuf> {
    let Some(name) = source.file_name().map(|name| name.to_string_lossy()) else {
        return Vec::new();
    };
    if !is_pattern(&name) {
        let there = source.symlink_metadata().is_ok();
        return there.then(|| source.to_path_buf()).into_iter().collect();
    }
    let pattern = parse::wildcard(&name);
    let Some(Ok(entries)) = source.parent().map(fs::read_dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| {
            let file = entry.file_name();
            let file = file.to_string_lossy();
            // As in a shell, a pattern does not reach a hidden name unless it says so.
            (!file.starts_with('.') || name.starts_with('.')) && parse::matches(&pattern, &file)
        })
        .map(|entry| entry.path())
        .collect()
}
