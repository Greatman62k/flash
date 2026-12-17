//! Classify a Git invocation as safe or guarded.

use std::ffi::{OsStr, OsString};

use super::aliases::{is_known_builtin, is_reserved_command, lookup_alias};
use super::options::{is_global_attached_option, is_global_value_option, parse_args};
use super::rules::{
    classify_fetch, classify_notes, classify_remote, classify_sparse_checkout,
    classify_symbolic_ref,
};

pub use super::aliases::{AliasMap, command_line_aliases};

/// Whether a Git invocation can run or must be guarded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Guard,
}

/// Classifier result with a short reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classification {
    pub decision: Decision,
    pub reason: &'static str,
}

impl Classification {
    pub(super) fn allow(reason: &'static str) -> Self {
        Self {
            decision: Decision::Allow,
            reason,
        }
    }

    pub(super) fn guard(reason: &'static str) -> Self {
        Self {
            decision: Decision::Guard,
            reason,
        }
    }
}

const MAX_ALIAS_DEPTH: usize = 8;

/// Classify Git arguments, resolving aliases up to a fixed depth.
pub fn classify(args: &[OsString], aliases: &AliasMap) -> Classification {
    classify_with_depth(args, aliases, 0)
}

fn classify_with_depth(args: &[OsString], aliases: &AliasMap, depth: usize) -> Classification {
    if depth > MAX_ALIAS_DEPTH {
        return Classification::guard("alias resolution limit");
    }
    let Some((subcommand, rest)) = split_command(args) else {
        return Classification::allow("no Git subcommand");
    };

    if subcommand.to_str().is_some_and(is_reserved_command) {
        return classify_subcommand(subcommand, rest);
    }

    if let Some(expansion) = lookup_alias(aliases, subcommand) {
        if expansion
            .first()
            .and_then(|arg| arg.to_str())
            .is_some_and(|arg| arg.starts_with('!'))
        {
            return Classification::guard("shell alias");
        }
        if expansion.is_empty() {
            return Classification::allow("empty alias");
        }
        let mut expanded = expansion.clone();
        expanded.extend_from_slice(rest);
        return classify_with_depth(&expanded, aliases, depth + 1);
    }

    classify_subcommand(subcommand, rest)
}

/// Return the target path of a `worktree remove` invocation, after alias resolution.
pub fn worktree_remove_target(args: &[OsString], aliases: &AliasMap) -> Option<OsString> {
    let resolved = resolve_command(args, aliases, 0)?;
    let (subcommand, rest) = split_command(&resolved)?;
    if subcommand.to_str() != Some("worktree") {
        return None;
    }
    let parsed = parse_args(rest, &["reason", "expire"], &['b', 'B']);
    if parsed.first_positional().and_then(OsStr::to_str) != Some("remove") {
        return None;
    }
    parsed.positional(1).map(OsStr::to_os_string)
}

fn resolve_command(args: &[OsString], aliases: &AliasMap, depth: usize) -> Option<Vec<OsString>> {
    if depth > MAX_ALIAS_DEPTH {
        return None;
    }
    let (subcommand, rest) = split_command(args)?;
    if subcommand.to_str().is_some_and(is_reserved_command) {
        return Some(args.to_vec());
    }
    if let Some(expansion) = lookup_alias(aliases, subcommand) {
        if expansion
            .first()
            .and_then(|arg| arg.to_str())
            .is_some_and(|arg| arg.starts_with('!'))
        {
            return None;
        }
        if expansion.is_empty() {
            return None;
        }
        let mut expanded = expansion.clone();
        expanded.extend_from_slice(rest);
        return resolve_command(&expanded, aliases, depth + 1);
    }
    Some(args.to_vec())
}

/// Return the global Git options that precede the subcommand.
pub fn global_options(args: &[OsString]) -> Vec<OsString> {
    let mut options = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let bytes = arg.as_encoded_bytes();
        if bytes == b"--" {
            break;
        }
        if is_global_value_option(arg) {
            options.push(arg.clone());
            if let Some(value) = args.get(index + 1) {
                options.push(value.clone());
            }
            index += 2;
            continue;
        }
        if is_global_attached_option(arg) {
            options.push(arg.clone());
            index += 1;
            continue;
        }
        if bytes.starts_with(b"-") && bytes.len() > 1 {
            options.push(arg.clone());
            index += 1;
            continue;
        }
        break;
    }
    options
}

fn split_command(args: &[OsString]) -> Option<(&OsStr, &[OsString])> {
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let bytes = arg.as_encoded_bytes();

        if bytes == b"--" {
            index += 1;
            continue;
        }
        if is_global_value_option(arg) {
            index += 2;
            continue;
        }
        if is_global_attached_option(arg) {
            index += 1;
            continue;
        }
        if bytes.starts_with(b"-") && bytes.len() > 1 {
            index += 1;
            continue;
        }
        return Some((arg.as_os_str(), &args[index + 1..]));
    }
    None
}

fn classify_subcommand(subcommand: &OsStr, args: &[OsString]) -> Classification {
    let Some(name) = subcommand.to_str() else {
        return Classification::guard("unknown non-UTF-8 Git command");
    };
    match name {
        "reset"
        | "checkout"
        | "switch"
        | "restore"
        | "rm"
        | "rebase"
        | "merge"
        | "pull"
        | "cherry-pick"
        | "revert"
        | "am"
        | "apply"
        | "gc"
        | "prune"
        | "filter-branch"
        | "filter-repo"
        | "update-ref"
        | "read-tree"
        | "checkout-index"
        | "merge-file"
        | "bisect"
        | "update-index"
        | "repack"
        | "maintenance"
        | "replace"
        | "fast-import"
        | "for-each-repo"
        | "hook"
        | "merge-index"
        | "merge-recursive"
        | "merge-recursive-ours"
        | "merge-recursive-theirs"
        | "merge-ours"
        | "merge-subtree"
        | "submodule--helper"
        | "checkout--worker"
        | "difftool" => Classification::guard("guarded Git command"),
        "clean" => classify_clean(args),
        "mv" => classify_mv(args),
        "stash" => classify_stash(args),
        "commit" => classify_commit(args),
        "branch" => classify_branch(args),
        "tag" => classify_tag(args),
        "reflog" => classify_reflog(args),
        "worktree" => classify_worktree(args),
        "submodule" => classify_submodule(args),
        "sparse-checkout" => classify_sparse_checkout(args),
        "symbolic-ref" => classify_symbolic_ref(args),
        "remote" => classify_remote(args),
        "fetch" => classify_fetch(args),
        "notes" => classify_notes(args),
        _ if is_known_builtin(name) => Classification::allow("known Git built-in"),
        _ => Classification::guard("unknown or external Git command"),
    }
}

fn classify_clean(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["exclude", "exclude-from"], &['e']);
    if parsed.has_long("dry-run") || parsed.has_short('n') {
        Classification::allow("clean dry run")
    } else {
        Classification::guard("clean")
    }
}

fn classify_mv(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &[], &[]);
    let dry_run = parsed.has_long("dry-run") || parsed.has_short('n');
    let force = parsed.has_long("force") || parsed.has_short('f');
    if force && !dry_run {
        Classification::guard("mv force")
    } else {
        Classification::allow("mv")
    }
}

fn classify_stash(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["message"], &['m']);
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("list" | "show") => Classification::allow("stash inspection"),
        _ => Classification::guard("stash"),
    }
}

fn classify_commit(args: &[OsString]) -> Classification {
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

fn classify_branch(args: &[OsString]) -> Classification {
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
            "color",
            "column",
            "abbrev",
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

fn classify_tag(args: &[OsString]) -> Classification {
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

fn classify_reflog(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["date", "format"], &[]);
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("expire" | "delete") => Classification::guard("reflog rewrite"),
        _ => Classification::allow("reflog inspection"),
    }
}

fn classify_worktree(args: &[OsString]) -> Classification {
    let parsed = parse_args(args, &["reason", "expire"], &['b', 'B']);
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("remove") => Classification::guard("worktree remove"),
        _ => Classification::allow("worktree"),
    }
}

fn classify_submodule(args: &[OsString]) -> Classification {
    let parsed = parse_args(
        args,
        &["branch", "reference", "depth", "jobs", "filter"],
        &['b'],
    );
    match parsed.first_positional().and_then(OsStr::to_str) {
        Some("update" | "deinit" | "foreach") => {
            Classification::guard("submodule update, deinit or foreach")
        }
        _ => Classification::allow("submodule"),
    }
}
