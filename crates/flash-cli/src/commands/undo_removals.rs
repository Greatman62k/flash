//! The branches `flash undo` would remove and the worktrees it would unlink.
//! A person has to agree to those at a terminal, `--yes` or not.
//!
//! This covers the workspace's own Git directory, those of repositories and
//! submodules inside it, and the branches a paired undo deletes.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use flash_engine::vault::{ObjectKind, Tree};
use flash_engine::{ObjectId, RestoreAction, RestorePreview, Vault};

use super::undo_pair::PairedUndo;

/// One line for each thing the undo would take away. Empty when there is none.
pub(super) fn find(
    vault: &Vault,
    guard: ObjectId,
    workspace: &Path,
    preview: &RestorePreview,
    paired: Option<&PairedUndo>,
) -> Result<Vec<String>> {
    let root = vault.read_snapshot(guard)?.root;
    let mut branches = BTreeSet::new();
    let mut other = BTreeSet::new();
    // Git directories in which a branch could disappear.
    let mut repositories: BTreeMap<PathBuf, Refs> = BTreeMap::new();

    for change in &preview.changes {
        let Some((git_dir, part)) = git_part(&change.path) else {
            continue;
        };
        match part {
            Part::Branch(name) => {
                let refs = repositories.entry(git_dir).or_default();
                if change.action == RestoreAction::Remove {
                    refs.removed.insert(name);
                } else {
                    refs.written.insert(name);
                }
            }
            Part::PackedRefs => {
                repositories.entry(git_dir).or_default().packed = Some(change.action);
            }
            Part::WorktreeLink(record) => {
                if let Some(line) = unlinked(vault, root, workspace, change, &record)? {
                    other.insert(line);
                }
            }
            // Its tables cannot be read here, so which branches go is unknown.
            Part::Reftable => {
                other.insert(format!(
                    "change the refs in {}, which may remove branches (Flash cannot list them for reftable)",
                    git_dir.display()
                ));
            }
        }
    }

    for (git_dir, refs) in repositories {
        if refs.removed.is_empty() && refs.packed.is_none() {
            continue;
        }
        let here = workspace.join(&git_dir);
        let loose = loose_branches(&here.join("refs/heads"))?;
        let packed = packed_branches(&read_or_empty(&here.join("packed-refs"))?);
        let packed_after = match refs.packed {
            None => packed.clone(),
            Some(RestoreAction::Remove) => BTreeSet::new(),
            Some(_) => packed_branches(&saved(vault, root, &git_dir.join("packed-refs"))?),
        };
        // A branch stays when either its own file or a packed entry is left.
        for name in loose.union(&packed) {
            let file_stays = refs.written.contains(name)
                || (loose.contains(name) && !refs.removed.contains(name));
            if !file_stays && !packed_after.contains(name) {
                branches.insert(if git_dir == Path::new(".git") {
                    name.clone()
                } else {
                    format!("{name} (in {})", git_dir.display())
                });
            }
        }
    }
    if let Some(paired) = paired {
        branches.extend(paired.deleted_branches().map(str::to_string));
    }

    Ok(branches
        .into_iter()
        .map(|name| format!("remove branch {name}"))
        .chain(other)
        .map(|line| printable(&line))
        .collect())
}

/// Ask at the terminal. An agent session, or no terminal, is an error.
pub(super) fn ask(removals: &[String]) -> Result<bool> {
    let list: String = removals.iter().map(|line| format!("  {line}\n")).collect();
    let prompt = format!("flash: this undo would:\n{list}Go ahead? [y/N] ");
    // One message: the error printer shows only the outermost one.
    crate::confirm::ask_person(&prompt).map_err(|error| {
        anyhow::anyhow!(
            "`flash undo` would {}, and that {error:#}. Nothing was changed",
            removals.join(", ")
        )
    })
}

#[derive(Default)]
struct Refs {
    removed: BTreeSet<String>,
    written: BTreeSet<String>,
    packed: Option<RestoreAction>,
}

enum Part {
    Branch(String),
    PackedRefs,
    /// `worktrees/<name>/gitdir`: where a linked worktree is.
    WorktreeLink(String),
    Reftable,
}

/// The Git directory `path` is in, and which of its parts it is.
fn git_part(path: &Path) -> Option<(PathBuf, Part)> {
    let parts: Vec<_> = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect();
    (1..parts.len()).find_map(|at| {
        // `<repo>/.git`, or a submodule's `.git/modules/<name>`.
        let (dir, rest) = parts.split_at(at);
        let submodule = dir.windows(2).any(|pair| pair == [".git", "modules"])
            && !dir.iter().any(|part| part == "refs" || part == "logs");
        if dir.last()? != ".git" && !submodule {
            return None;
        }
        let rest: Vec<&str> = rest.iter().map(AsRef::as_ref).collect();
        let part = match rest.as_slice() {
            ["refs", "heads", name @ ..] if !name.is_empty() => Part::Branch(name.join("/")),
            ["packed-refs"] => Part::PackedRefs,
            ["worktrees", name, "gitdir"] => Part::WorktreeLink((*name).to_string()),
            ["reftable", ..] => Part::Reftable,
            _ => return None,
        };
        Some((dir.iter().map(AsRef::as_ref).collect(), part))
    })
}

/// A record that goes away, or that will point somewhere else, leaves the
/// folder it names now without Git.
fn unlinked(
    vault: &Vault,
    root: ObjectId,
    workspace: &Path,
    change: &flash_engine::restore::RestoreChange,
    record: &str,
) -> Result<Option<String>> {
    if change.action == RestoreAction::Add {
        return Ok(None);
    }
    let current = read_or_empty(&workspace.join(&change.path))?;
    if change.action == RestoreAction::Modify && saved(vault, root, &change.path)? == current {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&current);
    let place = Path::new(text.trim_end())
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .map_or_else(|| record.to_string(), |folder| folder.display().to_string());
    Ok(Some(format!("unlink the worktree at {place}")))
}

/// The contents the snapshot holds for the file at `path`.
fn saved(vault: &Vault, root: ObjectId, path: &Path) -> Result<Vec<u8>> {
    let mut id = root;
    for part in path.components() {
        let tree = Tree::decode(&vault.read_object(ObjectKind::Tree, id)?)?;
        let name = part.as_os_str().as_encoded_bytes();
        let Some(entry) = tree.entries().iter().find(|entry| entry.name() == name) else {
            bail!("the snapshot has no {}", path.display());
        };
        id = entry.id();
    }
    Ok(vault.read_object(ObjectKind::Blob, id)?)
}

fn read_or_empty(path: &Path) -> Result<Vec<u8>> {
    match fs::read(path) {
        Ok(bytes) => Ok(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

/// The branches with a file of their own under `heads`.
fn loose_branches(heads: &Path) -> Result<BTreeSet<String>> {
    let mut found = BTreeSet::new();
    let mut folders = vec![(heads.to_path_buf(), String::new())];
    while let Some((folder, prefix)) = folders.pop() {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            // Gone, or the placeholder file a reftable repository has here.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(error) => {
                return Err(error).with_context(|| format!("read {}", folder.display()));
            }
        };
        for entry in entries {
            let entry = entry.with_context(|| format!("read {}", folder.display()))?;
            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if entry.file_type()?.is_dir() {
                folders.push((entry.path(), format!("{name}/")));
            } else if !name.ends_with(".lock") {
                found.insert(name);
            }
        }
    }
    Ok(found)
}

fn packed_branches(text: &[u8]) -> BTreeSet<String> {
    String::from_utf8_lossy(text)
        .lines()
        .filter_map(|line| line.split_once(" refs/heads/"))
        .map(|(_, name)| name.to_string())
        .collect()
}

/// Names and paths come from files anyone in the project can write; they must
/// not be able to redraw the question.
fn printable(line: &str) -> String {
    line.chars()
        .flat_map(|c| {
            let escaped = c.is_control().then(|| c.escape_default());
            let plain = escaped.is_none().then_some(c);
            escaped.into_iter().flatten().chain(plain)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(path: &str) -> Option<String> {
        git_part(Path::new(path)).map(|(dir, part)| {
            let part = match part {
                Part::Branch(name) => format!("branch {name}"),
                Part::PackedRefs => "packed".to_string(),
                Part::WorktreeLink(name) => format!("worktree {name}"),
                Part::Reftable => "reftable".to_string(),
            };
            format!("{}: {part}", dir.display())
        })
    }

    #[test]
    fn finds_refs_and_worktree_links_in_each_git_directory() {
        for (path, expected) in [
            (".git/refs/heads/team/a", ".git: branch team/a"),
            ("vendor/.git/packed-refs", "vendor/.git: packed"),
            (
                ".git/modules/lib/refs/heads/a",
                ".git/modules/lib: branch a",
            ),
            (".git/worktrees/w/gitdir", ".git: worktree w"),
            (".git/reftable/tables.list", ".git: reftable"),
        ] {
            assert_eq!(part(path).as_deref(), Some(expected), "{path}");
        }
        for path in [
            "refs/heads/a",
            "docs/packed-refs",
            ".git/logs/refs/heads/a",
            ".git/refs/tags/a",
            ".git/refs/remotes/origin/a",
            ".git/worktrees/w/HEAD",
        ] {
            assert_eq!(part(path), None, "{path}");
        }
    }

    #[test]
    fn control_characters_are_shown_not_sent() {
        assert_eq!(printable("a\u{1b}[2Kb"), "a\\u{1b}[2Kb");
    }
}
