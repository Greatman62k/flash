use std::ffi::{OsStr, OsString};

use super::classify::Classification;
use super::config::GitConfig;
use super::options::parse_args;

/// Read-only commands and commands that do not mutate workspace files.
pub(super) const SAFE_COMMANDS: &[&str] = &[
    "add",
    "annotate",
    "blame",
    "cat-file",
    "check-attr",
    "check-ignore",
    "check-mailmap",
    "check-ref-format",
    "cherry",
    "clone",
    "column",
    "config",
    "count-objects",
    "describe",
    "diff-files",
    "diff-index",
    "diff-tree",
    "for-each-ref",
    "fsck",
    "fsck-objects",
    "get-tar-commit-id",
    "grep",
    "help",
    "init",
    "init-db",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "merge-base",
    "merge-tree",
    "name-rev",
    "patch-id",
    "push",
    "range-diff",
    "rev-list",
    "rev-parse",
    "shortlog",
    "show-branch",
    "show-index",
    "show-ref",
    "status",
    "stripspace",
    "var",
    "verify-commit",
    "verify-pack",
    "verify-tag",
    "version",
    "whatchanged",
];

pub(super) fn classify_sparse_checkout(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &[], &[]);
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("list") => Classification::allow("sparse-checkout list"),
        _ => Classification::guard("sparse-checkout"),
    }
}

pub(super) fn classify_symbolic_ref(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &[], &['m']);
    if parsed.has_short('d') || parsed.has_long("delete") || parsed.positional_count() >= 2 {
        Classification::guard("symbolic-ref write")
    } else {
        Classification::allow("symbolic-ref read")
    }
}

pub(super) fn classify_remote(args: &[OsString], config: &GitConfig) -> Classification {
    let parsed = parse_args(args, &[], &[]);
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("remove" | "rm" | "prune") => Classification::guard("remote remove or prune"),
        Some("update")
            if parsed.has_short('p')
                || parsed.has_long("prune")
                || config.fetch_risk().is_some() =>
        {
            Classification::guard("remote update prune")
        }
        _ => Classification::allow("remote"),
    }
}

pub(super) fn classify_fetch(args: &[OsString], config: &GitConfig) -> Classification {
    let parsed = parse_args(
        args,
        &[
            "upload-pack",
            "jobs",
            "depth",
            "shallow-since",
            "shallow-exclude",
            "deepen",
            "refmap",
            "server-option",
            "negotiation-tip",
            "filter",
        ],
        &['j', 'o'],
    );
    let forced_refspec = (0..parsed.positional_count())
        .filter_map(|index| parsed.positional(index))
        .any(|arg| arg.as_encoded_bytes().starts_with(b"+"));
    let forced_refmap = parsed
        .long_values("refmap")
        .any(|value| value.is_some_and(|value| value.as_encoded_bytes().starts_with(b"+")));
    let force_flag = parsed.has_short('f')
        || parsed.has_short('p')
        || parsed.has_short('P')
        || parsed.has_short('u')
        || parsed.has_long("force")
        || parsed.has_long("prune")
        || parsed.has_long("prune-tags")
        || parsed.has_long("update-head-ok")
        || parsed.has_long("stdin")
        || parsed.has_long("auto-gc")
        || parsed.has_long("auto-maintenance");
    if force_flag || forced_refspec || forced_refmap || config.fetch_risk().is_some() {
        Classification::guard("fetch prune or force")
    } else {
        Classification::allow("fetch")
    }
}

pub(super) fn classify_notes(args: &[OsString]) -> Classification {
    let parsed = parse_args(
        args,
        &["ref", "message", "file", "reuse-message", "reedit-message"],
        &['m', 'F', 'c', 'C'],
    );
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("remove" | "prune") => Classification::guard("notes remove or prune"),
        _ => Classification::allow("notes"),
    }
}

pub(super) fn classify_clean(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["exclude", "exclude-from"], &['e']);
    if parsed.has_long("dry-run") || parsed.has_short('n') {
        Classification::allow("clean dry run")
    } else {
        Classification::guard("clean")
    }
}

pub(super) fn classify_mv(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &[], &[]);
    let dry_run = parsed.has_long("dry-run") || parsed.has_short('n');
    let force = parsed.has_long("force") || parsed.has_short('f');
    if force && !dry_run {
        Classification::guard("mv force")
    } else {
        Classification::allow("mv")
    }
}

pub(super) fn classify_stash(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["message"], &['m']);
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("list" | "show") => Classification::allow("stash inspection"),
        _ => Classification::guard("stash"),
    }
}

pub(super) fn classify_commit(args: &[OsString]) -> Classification {
    let parsed = parse_args(
        args,
        &[
            "message",
            "file",
            "reuse-message",
            "reedit-message",
            "fixup",
            "squash",
            "author",
            "date",
            "template",
            "cleanup",
            "trailer",
            "pathspec-from-file",
        ],
        &['m', 'F', 'C', 'c', 't'],
    );
    if parsed.has_long("amend") {
        Classification::guard("commit amend")
    } else {
        Classification::allow("commit")
    }
}

pub(super) fn classify_branch(args: &[OsString]) -> Classification {
    // `--abbrev`, `--color` and `--column` take optional values only when
    // attached with `=`, so they must not consume the next argv token.
    let parsed = parse_args(
        args,
        &[
            "set-upstream-to",
            "contains",
            "no-contains",
            "merged",
            "no-merged",
            "points-at",
            "format",
            "sort",
        ],
        &['u'],
    );
    if parsed.has_short('d')
        || parsed.has_short('D')
        || parsed.has_short('f')
        || parsed.has_short('M')
        || parsed.has_short('C')
        || parsed.has_long("delete")
        || parsed.has_long("force")
    {
        Classification::guard("branch delete or force")
    } else {
        Classification::allow("branch")
    }
}

pub(super) fn classify_tag(args: &[OsString]) -> Classification {
    let parsed = parse_args(
        args,
        &[
            "message",
            "file",
            "sort",
            "format",
            "points-at",
            "contains",
            "no-contains",
            "merged",
            "no-merged",
        ],
        &['m', 'F', 'u'],
    );
    if parsed.has_short('d')
        || parsed.has_short('f')
        || parsed.has_long("delete")
        || parsed.has_long("force")
    {
        Classification::guard("tag delete or force")
    } else {
        Classification::allow("tag")
    }
}

pub(super) fn classify_reflog(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["date", "format"], &[]);
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("expire" | "delete" | "drop" | "write") => Classification::guard("reflog rewrite"),
        _ => Classification::allow("reflog inspection"),
    }
}

pub(super) fn classify_worktree(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["reason", "expire"], &['b', 'B']);
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("remove") => Classification::guard("worktree remove"),
        Some("move" | "prune" | "repair" | "lock" | "unlock") => {
            Classification::guard("worktree mutation")
        }
        _ => Classification::allow("worktree"),
    }
}

pub(super) fn classify_submodule(args: &[OsString]) -> Classification {
    let parsed = parse_args(
        args,
        &["branch", "reference", "depth", "jobs", "filter"],
        &['b'],
    );
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("update" | "deinit" | "foreach" | "absorbgitdirs") => {
            Classification::guard("submodule update, deinit or foreach")
        }
        _ => Classification::allow("submodule"),
    }
}

pub(super) fn classify_config(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["file", "blob", "type", "default"], &['f']);
    if parsed.has_long("get")
        || parsed.has_long("get-all")
        || parsed.has_long("get-regexp")
        || parsed.has_long("get-urlmatch")
        || parsed.has_long("list")
        || parsed.has_short('l')
    {
        return Classification::allow("config read");
    }
    if parsed.has_long("global") || parsed.has_long("system") {
        return Classification::allow("global Git config");
    }
    if parsed.has_long("unset")
        || parsed.has_long("unset-all")
        || parsed.has_long("add")
        || parsed.has_long("replace-all")
        || parsed.has_long("rename-section")
        || parsed.has_long("remove-section")
        || parsed.has_long("edit")
        || parsed.has_short('e')
        || parsed.positional_count() >= 2
    {
        Classification::guard("config write")
    } else {
        Classification::allow("config read")
    }
}

pub(super) fn classify_output_option(args: &[OsString], reason: &'static str) -> Classification {
    let parsed = parse_args(args, &[], &[]);
    if parsed.has_long("output") {
        Classification::guard(reason)
    } else {
        Classification::allow("read-only Git command")
    }
}

pub(super) fn classify_archive(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &[], &['o']);
    if parsed.has_short('o') || parsed.has_long("output") {
        Classification::guard("archive output file")
    } else {
        Classification::allow("archive")
    }
}

pub(super) fn classify_bundle(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &[], &[]);
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("verify" | "list-heads") => Classification::allow("bundle inspection"),
        Some("create" | "unbundle") => Classification::guard("bundle write"),
        _ => Classification::guard("bundle"),
    }
}

pub(super) fn classify_format_patch(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["output-directory"], &['o']);
    if parsed.has_long("stdout") {
        Classification::allow("format-patch stdout")
    } else {
        Classification::guard("format-patch writes files")
    }
}
