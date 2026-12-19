//! Classify `git branch`: read-only inspection versus writes to refs and config.
//!
//! `git branch` creates, renames, copies and deletes branches, and edits the
//! `branch.<name>.*` configuration (upstream, description). Only commands that
//! provably just list branches are allowed. Everything else, including options
//! this module does not know, is guarded, so a new Git option cannot silently
//! bypass the checkpoint.

use std::ffi::OsString;

use super::classify::Classification;
use super::options::{ParsedArgs, parse_args};

/// Long options that only read or format output.
const READ_ONLY_LONG: &[&str] = &[
    "abbrev",
    "all",
    "color",
    "column",
    "contains",
    "format",
    "ignore-case",
    "list",
    "merged",
    "no-abbrev",
    "no-color",
    "no-column",
    "no-contains",
    "no-merged",
    "omit-empty",
    "points-at",
    "quiet",
    "remotes",
    "show-current",
    "sort",
    "verbose",
];

/// Long options that write refs or configuration.
const MUTATING_LONG: &[&str] = &[
    "copy",
    "create-reflog",
    "delete",
    "edit-description",
    "force",
    "move",
    "no-track",
    "recurse-submodules",
    "set-upstream",
    "set-upstream-to",
    "track",
    "unset-upstream",
];

/// Read-only long options that turn positional arguments into patterns.
const LIST_MODE_LONG: &[&str] = &[
    "contains",
    "list",
    "merged",
    "no-contains",
    "no-merged",
    "points-at",
];

/// Short options that only read: all, ignore-case, list, quiet, remotes, verbose.
const READ_ONLY_SHORT: &[char] = &['a', 'i', 'l', 'q', 'r', 'v'];

const VALUE_LONG: &[&str] = &[
    "set-upstream-to",
    "contains",
    "no-contains",
    "merged",
    "no-merged",
    "points-at",
    "format",
    "sort",
];

pub(super) fn classify_branch(args: &[OsString]) -> Classification {
    // `--abbrev`, `--color` and `--column` take optional values only when
    // attached with `=`, so they must not consume the next argv token.
    let parsed = parse_args(args, VALUE_LONG, &['u']);
    if let Some(reason) = short_option_reason(&parsed).or_else(|| long_option_reason(&parsed)) {
        return Classification::guard(reason);
    }
    if parsed.positional_count() > 0 && !is_list_mode(&parsed) {
        // `git branch NAME [START]` writes a new ref and may write tracking config.
        return Classification::guard("branch creation");
    }
    Classification::allow("branch inspection")
}

fn short_option_reason(parsed: &ParsedArgs) -> Option<&'static str> {
    parsed.short_flags().find_map(|flag| match flag {
        'd' | 'D' | 'f' => Some("branch delete or force"),
        'm' | 'M' | 'c' | 'C' => Some("branch rename or copy"),
        'u' => Some("branch upstream change"),
        't' => Some("branch tracking change"),
        known if READ_ONLY_SHORT.contains(&known) => None,
        _ => Some("unrecognized branch option"),
    })
}

fn long_option_reason(parsed: &ParsedArgs) -> Option<&'static str> {
    parsed
        .long_names()
        .find_map(|name| match resolve_long(name) {
            Some(full) if READ_ONLY_LONG.contains(&full) => None,
            Some("delete" | "force") => Some("branch delete or force"),
            Some("move" | "copy") => Some("branch rename or copy"),
            Some("set-upstream" | "set-upstream-to" | "unset-upstream") => {
                Some("branch upstream change")
            }
            Some("edit-description") => Some("branch description change"),
            Some(_) => Some("branch tracking or ref write"),
            None => Some("unrecognized or ambiguous branch option"),
        })
}

fn is_list_mode(parsed: &ParsedArgs) -> bool {
    parsed.short_flags().any(|flag| flag == 'l')
        || parsed
            .long_names()
            .any(|name| resolve_long(name).is_some_and(|full| LIST_MODE_LONG.contains(&full)))
}

/// Resolve a long option the way Git's option parser does: an exact name wins,
/// otherwise a prefix that matches exactly one option. A prefix shared by
/// several options, even read-only ones, resolves to nothing.
fn resolve_long(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return None;
    }
    let all = || READ_ONLY_LONG.iter().chain(MUTATING_LONG).copied();
    if let Some(exact) = all().find(|full| *full == name) {
        return Some(exact);
    }
    let mut candidates = all().filter(|full| full.starts_with(name));
    match (candidates.next(), candidates.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    }
}
