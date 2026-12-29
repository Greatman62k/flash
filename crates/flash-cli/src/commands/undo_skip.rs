//! Which guard snapshots `flash undo` may step over.

use flash_engine::{HistoryEntry, ObjectId};

use crate::guard::hook::AGENT_PREFIX;

/// Git subcommands that cannot change workspace files or refs. A guarded
/// command with one of these labels and an empty restore preview is a no-op
/// entry (for example `git status` guarded because `GIT_PAGER` is set); `undo`
/// skips it and reverses the previous guarded command instead of stopping.
const READ_ONLY_GUARD_SUBCOMMANDS: &[&str] = &[
    "annotate",
    "blame",
    "cat-file",
    "check-attr",
    "check-ignore",
    "check-mailmap",
    "check-ref-format",
    "cherry",
    "count-objects",
    "describe",
    "diff",
    "diff-files",
    "diff-index",
    "diff-tree",
    "for-each-ref",
    "fsck",
    "fsck-objects",
    "get-tar-commit-id",
    "grep",
    "help",
    "log",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "merge-base",
    "merge-tree",
    "name-rev",
    "patch-id",
    "range-diff",
    "rev-list",
    "rev-parse",
    "shortlog",
    "show",
    "show-branch",
    "show-index",
    "show-ref",
    "status",
    "stripspace",
    "var",
    "verify-pack",
    "version",
    "whatchanged",
];

pub(super) fn guard_is_read_only(label: Option<&str>) -> bool {
    // The hook saves before any line that may change files, and many change
    // none. With an empty preview there is nothing of theirs to reverse.
    if label.is_some_and(|label| label.starts_with(AGENT_PREFIX)) {
        return true;
    }
    let Some(command) = label.and_then(|label| label.strip_prefix("guard: ")) else {
        return false;
    };
    let command = without_ref_helper(command);
    let Some(subcommand) = crate::bypass::guard_subcommand(&command) else {
        return false;
    };
    READ_ONLY_GUARD_SUBCOMMANDS.contains(&subcommand)
        || is_report_only_apply(subcommand, &command)
        || is_config_read(subcommand, &command)
}

/// Claude Code runs Git with `core.alternateRefsCommand` set to a shell
/// function. The value has spaces, so it has to come out before the label can
/// be split into words. This only affects which empty entry `undo` steps over.
fn without_ref_helper(command: &str) -> String {
    const START: &str = "-c core.alternateRefsCommand=f() {";
    const END: &str = "}; f ";
    if let Some(start) = command.find(START)
        && let Some(end) = command[start..].find(END)
    {
        return format!(
            "{}{}",
            &command[..start],
            &command[start + end + END.len()..]
        );
    }
    command.to_string()
}

/// `git config` asked only to print values.
fn is_config_read(subcommand: &str, command: &str) -> bool {
    subcommand == "config"
        && command.split_whitespace().any(|word| {
            matches!(
                word,
                "--list" | "-l" | "--get" | "--get-all" | "--get-regexp" | "--get-urlmatch"
            )
        })
}

/// `git apply` that only reports on a patch. It is still checkpointed, so it
/// must not hide the command before it from `flash undo`.
fn is_report_only_apply(subcommand: &str, command: &str) -> bool {
    let has = |option: &str| command.split_whitespace().any(|word| word == option);
    subcommand == "apply"
        && !has("--apply")
        && ["--stat", "--numstat", "--summary", "--check"]
            .iter()
            .any(|option| has(option))
}

/// Leave out hook snapshots whose command changed nothing: the next one holds
/// the same files. `earlier` is newest first, after the tree `newer`.
pub(super) fn drop_unchanged(mut newer: ObjectId, earlier: &mut Vec<HistoryEntry>) {
    earlier.retain(|entry| {
        let changed = std::mem::replace(&mut newer, entry.snapshot.root) != entry.snapshot.root;
        let label = entry.snapshot.label.as_deref();
        changed || !label.is_some_and(|label| label.starts_with(AGENT_PREFIX))
    });
}
