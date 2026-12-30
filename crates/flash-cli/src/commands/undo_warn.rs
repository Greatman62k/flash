//! What `flash undo` warns about before it changes anything: how much changes,
//! which branches, tags and worktrees are affected, and where to look for a
//! different point to go back to. Read before the restore, while the records it
//! names still exist.

use std::fs;
use std::path::{Component, Path};

use flash_engine::{RestoreAction, RestorePreview};

/// Printed when there is nothing to undo.
pub(super) const NOTHING: &str =
    "nothing will change. To go back to an earlier point, pick a snapshot with `flash log`";
/// The last warning of every undo that changes something.
const OTHER_WAY: &str =
    "the current state is saved first. For a different approach, pick a snapshot with `flash log`";

/// `git_elsewhere` counts the paths of the main repository a paired undo puts
/// back; they are not in `preview`.
pub(super) fn warnings(
    workspace: &Path,
    preview: &RestorePreview,
    git_elsewhere: usize,
) -> Vec<String> {
    let (mut adds, mut modifies, mut removes, mut git) = (0, 0, 0, git_elsewhere);
    let mut named = Vec::new();
    for change in &preview.changes {
        if change.path.starts_with(".git") {
            git += 1;
            named.extend(git_warning(workspace, &change.path, change.action));
            continue;
        }
        match change.action {
            RestoreAction::Add => adds += 1,
            RestoreAction::Modify => modifies += 1,
            RestoreAction::Remove => removes += 1,
        }
    }
    let mut lines = vec![format!(
        "undo will add back {adds}, overwrite {modifies} and remove {removes} path(s), and change {git} path(s) of Git data"
    )];
    lines.append(&mut named);
    lines.push(OTHER_WAY.to_string());
    lines
}

/// The plain meaning of one change under `.git`, when it has one.
fn git_warning(workspace: &Path, path: &Path, action: RestoreAction) -> Option<String> {
    let parts: Vec<&str> = path
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    let removed = action == RestoreAction::Remove;
    match parts.as_slice() {
        [_, "packed-refs"] => Some(
            "undo will put packed branches and tags back where they were, which can remove newer ones"
                .to_string(),
        ),
        [_, "refs", "stash"] => Some(
            "undo will change the stash: entries saved since may be dropped".to_string(),
        ),
        [_, "refs", kind @ ("heads" | "tags"), name @ ..] if !name.is_empty() => {
            // A folder of `team/name` branches is not a branch itself.
            if workspace.join(path).is_dir() {
                return None;
            }
            let noun = if *kind == "heads" { "branch" } else { "tag" };
            let name = name.join("/");
            Some(match action {
                RestoreAction::Add => format!("undo will bring back {noun} {name}"),
                RestoreAction::Remove if *kind == "heads" => format!(
                    "undo will remove branch {name}, including any commits made on it since"
                ),
                RestoreAction::Remove => format!("undo will remove tag {name}"),
                RestoreAction::Modify if *kind == "heads" => format!(
                    "undo will move branch {name} back; commits made on it since drop out of it"
                ),
                RestoreAction::Modify => format!("undo will move tag {name} back"),
            })
        }
        [_, "worktrees", name] if removed => {
            let record = fs::read_to_string(workspace.join(path).join("gitdir")).ok();
            let place = record
                .as_deref()
                .and_then(|text| Path::new(text.trim_end()).parent())
                .map_or_else(|| (*name).to_string(), |folder| folder.display().to_string());
            Some(format!(
                "undo will unlink the worktree at {place}: its files stay, but Git stops working there"
            ))
        }
        _ => None,
    }
}
