//! Best-effort detection of Git commands that ran outside the Flash wrapper.
//!
//! `flash status` reads the repository's HEAD reflog and looks for file-changing
//! operations (`reset`, `checkout`, `rebase`, `merge`, `pull`, `cherry-pick`,
//! `revert`, `am`) that have no Guard snapshot in the vault just before them.
//! That suggests Git ran outside the wrapper, so Flash has no checkpoint to undo
//! the command. It never runs Git and never writes anything.
//!
//! It is a heuristic, not a log of every command: operations that leave no
//! reflog entry (`git checkout -- <file>`, `git restore`, `git clean`) cannot be
//! seen, and a reflog entry is matched to a Guard snapshot by time and by the
//! command label. Entries before the oldest snapshot in the vault (when Flash
//! started protecting the project) are ignored.

mod reflog;

use std::fs;
use std::path::{Path, PathBuf};

use flash_engine::{SnapshotKind, Vault, history};

use crate::time::format_utc_ms;
use reflog::{Entry, Op, continues, parse_destructive};

/// A reflog timestamp has whole-second precision, so a Guard snapshot written
/// just before the command can appear slightly after the reflog timestamp.
const CLOCK_SKEW_MS: u64 = 2_000;
/// How far before a reflog entry a Guard snapshot may be and still belong to
/// the command that wrote it.
const GUARD_WINDOW_MS: u64 = 120_000;

/// Return a warning for the newest file-changing Git operation in the
/// repository's HEAD reflog that has no Guard snapshot before it.
pub(crate) fn warning(vault: &Vault, workspace: &Path) -> Option<String> {
    let reflog = head_reflog(workspace)?;
    let entries = parse_destructive(&reflog);
    if entries.is_empty() {
        return None;
    }
    let mut snapshots = snapshots(vault);
    let entries: Vec<Entry> = entries
        .into_iter()
        .filter(|entry| {
            snapshots
                .oldest_ms
                .is_none_or(|oldest| entry.time_ms >= oldest)
        })
        .collect();
    if entries.is_empty() {
        return None;
    }
    let mut uncovered: Option<&Entry> = None;
    let mut session_covered = false;
    let mut previous: Option<&Entry> = None;
    for entry in &entries {
        if continues(previous, entry) {
            if !session_covered {
                uncovered = Some(entry);
            }
            previous = Some(entry);
            continue;
        }
        if let Some(index) = find_guard(&snapshots.guards, entry) {
            snapshots.guards[index].used = true;
            session_covered = true;
        } else {
            uncovered = Some(entry);
            session_covered = false;
        }
        previous = Some(entry);
    }
    uncovered.map(warning_text)
}

struct Guard {
    time_ms: u64,
    label: String,
    used: bool,
}

struct Snapshots {
    guards: Vec<Guard>,
    /// The oldest snapshot in the vault. Reflog entries before it happened
    /// before Flash started protecting the project (or before retention), so
    /// they are not evidence of a bypass.
    oldest_ms: Option<u64>,
}

fn snapshots(vault: &Vault) -> Snapshots {
    let Ok(entries) = history(vault) else {
        return Snapshots {
            guards: Vec::new(),
            oldest_ms: None,
        };
    };
    let oldest_ms = entries.last().map(|entry| entry.snapshot.time_ms);
    let mut guards: Vec<Guard> = entries
        .into_iter()
        .filter(|entry| entry.snapshot.kind == SnapshotKind::Guard)
        .map(|entry| Guard {
            time_ms: entry.snapshot.time_ms,
            label: entry.snapshot.label.unwrap_or_default(),
            used: false,
        })
        .collect();
    guards.sort_by_key(|guard| guard.time_ms);
    Snapshots { guards, oldest_ms }
}

fn find_guard(guards: &[Guard], entry: &Entry) -> Option<usize> {
    let latest = entry.time_ms.saturating_add(CLOCK_SKEW_MS);
    let earliest = entry.time_ms.saturating_sub(GUARD_WINDOW_MS);
    guards
        .iter()
        .enumerate()
        .rev()
        .take_while(|(_, guard)| guard.time_ms >= earliest)
        .filter(|(_, guard)| !guard.used && guard.time_ms <= latest)
        .find(|(_, guard)| label_can_cover(entry.op, &guard.label))
        .map(|(index, _)| index)
}

/// The Git subcommands that can appear in a Guard snapshot label. An unknown
/// word is treated as a Git alias, which may have resolved to the operation;
/// a known command that does not write this reflog entry cannot cover it.
const KNOWN_GIT_COMMANDS: &[&str] = &[
    "add",
    "am",
    "annotate",
    "bisect",
    "blame",
    "branch",
    "cat-file",
    "check-attr",
    "check-ignore",
    "checkout",
    "cherry",
    "cherry-pick",
    "clean",
    "clone",
    "commit",
    "config",
    "describe",
    "diff",
    "fetch",
    "for-each-ref",
    "gc",
    "grep",
    "help",
    "init",
    "log",
    "ls-files",
    "ls-tree",
    "maintenance",
    "merge",
    "merge-base",
    "merge-file",
    "mv",
    "name-rev",
    "notes",
    "prune",
    "pull",
    "push",
    "rebase",
    "reflog",
    "remote",
    "repack",
    "replace",
    "reset",
    "restore",
    "rev-list",
    "rev-parse",
    "revert",
    "rm",
    "shortlog",
    "show",
    "show-ref",
    "sparse-checkout",
    "stash",
    "status",
    "submodule",
    "switch",
    "symbolic-ref",
    "tag",
    "update-ref",
    "version",
    "worktree",
];

fn label_can_cover(op: Op, label: &str) -> bool {
    let Some(command) = label.strip_prefix("guard: ") else {
        return false;
    };
    let Some(subcommand) = guard_subcommand(command) else {
        return false;
    };
    op.accepts(subcommand) || !KNOWN_GIT_COMMANDS.contains(&subcommand)
}

pub(crate) fn guard_subcommand(command: &str) -> Option<&str> {
    let mut words = command.split_whitespace();
    let mut word = words.next()?;
    // Guard labels come from `command_text`, which prefixes the invocation
    // with "git" (for example `guard: git reset --hard`).
    if word == "git" {
        word = words.next()?;
    }
    loop {
        if matches!(
            word,
            "-c" | "-C" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env"
        ) {
            let _ = words.next()?;
            word = words.next()?;
            continue;
        }
        if word.starts_with('-') {
            word = words.next()?;
            continue;
        }
        return Some(word);
    }
}

fn warning_text(entry: &Entry) -> String {
    format!(
        "Git history shows `{}` at {} with no Flash guard checkpoint before it; Git probably ran outside the wrapper, so Flash cannot undo it",
        entry.op.name(),
        format_utc_ms(entry.time_ms)
    )
}

fn head_reflog(workspace: &Path) -> Option<Vec<u8>> {
    let git_dir = git_dir(workspace)?;
    fs::read(git_dir.join("logs").join("HEAD")).ok()
}

fn git_dir(workspace: &Path) -> Option<PathBuf> {
    let dot_git = workspace.join(".git");
    let metadata = fs::metadata(&dot_git).ok()?;
    if metadata.is_dir() {
        return Some(dot_git);
    }
    let contents = fs::read(&dot_git).ok()?;
    gitdir_from_file(workspace, &contents)
}

#[cfg(unix)]
fn gitdir_from_file(workspace: &Path, contents: &[u8]) -> Option<PathBuf> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let line = contents.split(|&byte| byte == b'\n').next()?;
    let value = line.strip_prefix(b"gitdir:")?.trim_ascii();
    if value.is_empty() {
        return None;
    }
    let path = Path::new(OsStr::from_bytes(value));
    Some(if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace.join(path)
    })
}

#[cfg(not(unix))]
fn gitdir_from_file(workspace: &Path, contents: &[u8]) -> Option<PathBuf> {
    let contents = std::str::from_utf8(contents).ok()?;
    let value = contents.lines().next()?.strip_prefix("gitdir:")?.trim();
    if value.is_empty() {
        return None;
    }
    let path = Path::new(value);
    Some(if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace.join(path)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guard_label_covers_only_matching_commands_or_aliases() {
        assert!(label_can_cover(Op::Reset, "guard: git reset --hard"));
        assert!(label_can_cover(Op::Reset, "guard: git stash push"));
        assert!(label_can_cover(Op::Checkout, "guard: git switch other"));
        assert!(label_can_cover(Op::Checkout, "guard: git checkout other"));
        assert!(label_can_cover(
            Op::Rebase,
            "guard: git pull --rebase origin main"
        ));
        assert!(label_can_cover(Op::Merge, "guard: git pull origin main"));
        assert!(label_can_cover(
            Op::Reset,
            "guard: git -c core.autocrlf=false reset --hard"
        ));
        assert!(label_can_cover(Op::Reset, "guard: git nuke --hard"));
        assert!(!label_can_cover(
            Op::Reset,
            "guard: git config user.name Tester"
        ));
        assert!(!label_can_cover(Op::Reset, "guard: git clean -fdx"));
        assert!(!label_can_cover(Op::Checkout, "guard: git rm file"));
        assert!(!label_can_cover(Op::Reset, "not a guard label"));
    }

    #[test]
    fn a_non_guard_snapshot_label_covers_nothing() {
        assert!(!label_can_cover(Op::Reset, "manual checkpoint"));
        assert!(!label_can_cover(Op::Reset, "guard: "));
    }
}
