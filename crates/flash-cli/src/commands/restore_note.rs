//! What `flash restore` says about a snapshot that is half of a pair.
//!
//! A guard snapshot taken in a linked worktree has a partner in the main
//! repository's vault and a record of the branch heads the command moved.
//! `flash restore` brings back only the worktree's files; `flash undo`
//! restores both sides, but only for the latest guarded command. The person
//! reading the output has to be told which of those they are getting.

use flash_engine::{ObjectId, Vault, latest_guard_snapshot};

use crate::pair;

/// The note for snapshot `id`, or `None` when it is not half of a pair (or
/// cannot be read: the restore reports that itself).
pub(super) fn paired_note(vault: &Vault, id: ObjectId) -> Option<String> {
    let snapshot = vault.read_snapshot(id).ok()?;
    let label = snapshot.label?;
    let command = label.strip_suffix(pair::PAIRED_SUFFIX)?;
    let command = command.strip_prefix("guard: ").unwrap_or(command);
    // If the history cannot be read, say the cautious thing.
    let is_latest = matches!(latest_guard_snapshot(vault), Ok(Some(latest)) if latest == id);
    Some(note_text(command, is_latest))
}

fn note_text(command: &str, is_latest: bool) -> String {
    let next = if is_latest {
        "To undo that command completely, run `flash undo`."
    } else {
        "This is not the latest guarded command, and `flash undo` covers only the latest, so this one cannot be undone completely."
    };
    format!(
        "this snapshot was taken before `{command}` in a linked worktree. `flash restore` puts back only this worktree's files; it does not move branches or restore the worktree's HEAD and index, which Git keeps in the main repository. {next}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_names_the_command_and_the_limit() {
        let latest = note_text("git reset --hard HEAD~1", true);
        assert!(latest.contains("`git reset --hard HEAD~1`"));
        assert!(latest.contains("only this worktree's files"));
        assert!(latest.contains("run `flash undo`"));
        assert!(!latest.contains("not the latest"));
    }

    #[test]
    fn an_older_pair_is_not_offered_a_complete_undo() {
        let older = note_text("git clean -fdx", false);
        assert!(older.contains("not the latest guarded command"));
        assert!(!older.contains("run `flash undo`"));
    }
}
