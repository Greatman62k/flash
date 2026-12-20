//! Classify a Git invocation as safe or guarded.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

pub use super::aliases::{
    AliasMap, CommandSet, command_line_aliases, command_line_aliases_with_env,
};
use super::aliases::{BAD_ALIAS_TOKEN, is_alias_overridable, lookup_alias};
use super::branch::classify_branch;
pub use super::config::GitConfig;
use super::config::os_string_from_bytes;
use super::options::{
    is_global_attached_option, is_global_flag_option, is_global_value_option, parse_args,
};
use super::reach::Reach;
use super::rules::{
    SAFE_COMMANDS, classify_archive, classify_bundle, classify_clean, classify_clone,
    classify_commit, classify_config, classify_fetch, classify_format_patch, classify_grep,
    classify_init, classify_ls_remote, classify_mv, classify_notes, classify_output_option,
    classify_push, classify_reflog, classify_remote, classify_sparse_checkout, classify_stash,
    classify_submodule, classify_symbolic_ref, classify_tag, classify_worktree,
};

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

/// Result of expanding Git aliases before classification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    Resolved(Vec<OsString>),
    ShellAlias,
    AliasLimit,
    BadAlias,
    EmptyAlias,
}

const MAX_ALIAS_DEPTH: usize = 8;

/// Classify Git arguments, resolving aliases up to a fixed depth.
pub fn classify(args: &[OsString], aliases: &AliasMap) -> Classification {
    let config = match GitConfig::from_args_and_env(args) {
        Ok(config) => config,
        Err(_) => return Classification::guard("invalid Git configuration"),
    };
    classify_with(args, aliases, &config, &CommandSet::static_set())
}

/// Classify with an already-loaded effective configuration and command set.
pub fn classify_with(
    args: &[OsString],
    aliases: &AliasMap,
    config: &GitConfig,
    commands: &CommandSet,
) -> Classification {
    match resolve_invocation(args, aliases, commands) {
        Resolution::Resolved(resolved) => classify_resolved(&resolved, config, commands),
        Resolution::ShellAlias => Classification::guard("shell alias"),
        Resolution::AliasLimit => Classification::guard("alias resolution limit"),
        Resolution::BadAlias => Classification::guard("unparseable alias"),
        Resolution::EmptyAlias => Classification::allow("empty alias"),
    }
}

/// Classify arguments that have already had aliases expanded.
pub fn classify_resolved(
    args: &[OsString],
    config: &GitConfig,
    commands: &CommandSet,
) -> Classification {
    let Some((prefix, subcommand, rest)) = split_command(args) else {
        // `git --help` and `git --version` name no command, so assume the
        // worst about what they can start.
        return match config.command_execution_risk(&Reach::all("")) {
            Some(reason) => Classification::guard(reason),
            None => Classification::allow("no Git subcommand"),
        };
    };
    let reach = Reach::of(subcommand, prefix, rest, config);
    if let Some(reason) = config.command_execution_risk(&reach) {
        return Classification::guard(reason);
    }
    if prefix
        .iter()
        .any(|arg| arg.as_encoded_bytes().starts_with(b"--exec-path="))
    {
        return Classification::guard("custom Git executable search path");
    }
    classify_subcommand(subcommand, rest, prefix, config, commands)
}

/// Whether a resolved invocation is a plain `git init` without redirection
/// options. run.rs uses this only to preserve project creation outside an
/// existing repository; inside a repository it remains checkpointed.
pub fn is_ordinary_init_resolved(args: &[OsString]) -> bool {
    let Some((prefix, subcommand, rest)) = split_command(args) else {
        return false;
    };
    subcommand == OsStr::new("init")
        && classify_init(rest, prefix).reason == "git init may create nested repository metadata"
}

/// Expand aliases, returning the effective arguments and globals.
pub fn resolve_invocation(
    args: &[OsString],
    aliases: &AliasMap,
    commands: &CommandSet,
) -> Resolution {
    resolve_inner(args, aliases, commands, 0)
}

fn resolve_inner(
    args: &[OsString],
    aliases: &AliasMap,
    commands: &CommandSet,
    depth: usize,
) -> Resolution {
    if depth > MAX_ALIAS_DEPTH {
        return Resolution::AliasLimit;
    }
    let Some((prefix, subcommand, rest)) = split_command(args) else {
        return Resolution::Resolved(args.to_vec());
    };
    let alias_allowed = match subcommand.to_str() {
        Some(name) => is_alias_overridable(name) || !commands.contains(name),
        None => false,
    };
    if alias_allowed && let Some(expansion) = lookup_alias(aliases, subcommand) {
        if expansion
            .first()
            .and_then(|arg| arg.to_str())
            .is_some_and(|arg| arg == BAD_ALIAS_TOKEN)
        {
            return Resolution::BadAlias;
        }
        if expansion
            .first()
            .and_then(|arg| arg.to_str())
            .is_some_and(|arg| arg.starts_with('!'))
        {
            return Resolution::ShellAlias;
        }
        if expansion.is_empty() {
            return Resolution::EmptyAlias;
        }
        let mut expanded = Vec::with_capacity(prefix.len() + expansion.len() + rest.len());
        expanded.extend_from_slice(prefix);
        expanded.extend_from_slice(expansion);
        expanded.extend_from_slice(rest);
        return resolve_inner(&expanded, aliases, commands, depth + 1);
    }
    Resolution::Resolved(args.to_vec())
}

/// Return the target path of a `worktree remove` invocation, after alias resolution.
pub fn worktree_remove_target(args: &[OsString], aliases: &AliasMap) -> Option<OsString> {
    match resolve_invocation(args, aliases, &CommandSet::static_set()) {
        Resolution::Resolved(resolved) => worktree_remove_target_resolved(&resolved),
        _ => None,
    }
}

/// Return the target path of a resolved `worktree remove` invocation.
pub fn worktree_remove_target_resolved(args: &[OsString]) -> Option<OsString> {
    let (_prefix, subcommand, rest) = split_command(args)?;
    if subcommand.to_str() != Some("worktree") {
        return None;
    }
    let parsed = parse_args(rest, &["reason", "expire"], &['b', 'B']);
    if parsed.first_positional().and_then(OsStr::to_str) != Some("remove") {
        return None;
    }
    parsed.positional(1).map(OsStr::to_os_string)
}

/// Return the external Git directory requested by a resolved `git init`.
pub fn init_separate_git_dir_target_resolved(args: &[OsString]) -> Option<OsString> {
    let (_prefix, subcommand, rest) = split_command(args)?;
    if subcommand != OsStr::new("init") {
        return None;
    }
    let parsed = parse_args(rest, &["separate-git-dir"], &[]);
    parsed
        .long_values("separate-git-dir")
        .flatten()
        .next()
        .map(OsStr::to_os_string)
}

/// Return the destination path of a resolved `worktree add` invocation.
pub fn worktree_add_target_resolved(args: &[OsString]) -> Option<OsString> {
    let (_prefix, subcommand, rest) = split_command(args)?;
    if subcommand.to_str() != Some("worktree") {
        return None;
    }
    let parsed = parse_args(rest, &["reason", "expire", "orphan"], &['b', 'B']);
    if parsed
        .first_positional_before_separator()
        .and_then(OsStr::to_str)
        != Some("add")
    {
        return None;
    }
    parsed.positional(1).map(OsStr::to_os_string)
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
        if matches!(arg.to_str(), Some("--version" | "-v" | "--help" | "-h")) {
            break;
        }
        if is_global_flag_option(arg) {
            options.push(arg.clone());
            index += 1;
            continue;
        }
        break;
    }
    options
}

/// Apply `-C` global options in order to compute Git's effective working directory.
pub fn effective_working_dir(globals: &[OsString]) -> Result<PathBuf, String> {
    let mut cwd =
        std::env::current_dir().map_err(|error| format!("read current directory: {error}"))?;
    let mut index = 0;
    while index < globals.len() {
        let arg = &globals[index];
        let bytes = arg.as_encoded_bytes();
        if bytes == b"-C" {
            let path = globals
                .get(index + 1)
                .ok_or_else(|| "missing path after -C".to_string())?;
            cwd = change_dir(&cwd, path)?;
            index += 2;
            continue;
        }
        if let Some(rest) = bytes.strip_prefix(b"-C")
            && !rest.is_empty()
        {
            let path = os_string_from_bytes(rest);
            cwd = change_dir(&cwd, &path)?;
            index += 1;
            continue;
        }
        if is_global_value_option(arg) {
            index += 2;
            continue;
        }
        index += 1;
    }
    Ok(cwd)
}

fn change_dir(cwd: &Path, path: &OsStr) -> Result<PathBuf, String> {
    let path = Path::new(path);
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    std::fs::canonicalize(&candidate)
        .map_err(|error| format!("resolve -C {}: {error}", candidate.display()))
}

fn split_command(args: &[OsString]) -> Option<(&[OsString], &OsStr, &[OsString])> {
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
        return Some((&args[..index], arg.as_os_str(), &args[index + 1..]));
    }
    None
}

const GUARDED_COMMANDS: &[&str] = &[
    "reset",
    "checkout",
    "switch",
    "restore",
    "rm",
    "rebase",
    "merge",
    "pull",
    "cherry-pick",
    "revert",
    "am",
    "apply",
    "gc",
    "prune",
    "filter-branch",
    "filter-repo",
    "update-ref",
    "read-tree",
    "checkout-index",
    "merge-file",
    "bisect",
    "update-index",
    "repack",
    "maintenance",
    "replace",
    "fast-import",
    "for-each-repo",
    "hook",
    "merge-index",
    "merge-recursive",
    "merge-recursive-ours",
    "merge-recursive-theirs",
    "merge-ours",
    "merge-subtree",
    "submodule--helper",
    "checkout--worker",
    "difftool",
    "refs",
    "replay",
    "verify-commit",
    "verify-tag",
];

fn classify_subcommand(
    subcommand: &OsStr,
    args: &[OsString],
    prefix: &[OsString],
    config: &GitConfig,
    commands: &CommandSet,
) -> Classification {
    let Some(name) = subcommand.to_str() else {
        return Classification::guard("unknown non-UTF-8 Git command");
    };
    match name {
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
        "push" => classify_push(args, config, prefix),
        "remote" => classify_remote(args, config),
        "fetch" => classify_fetch(args, config),
        "clone" => classify_clone(args, config),
        "notes" => classify_notes(args),
        "config" => classify_config(args),
        "archive" => classify_archive(args),
        "bundle" => classify_bundle(args),
        "format-patch" => classify_format_patch(args),
        "init" => classify_init(args, prefix),
        "init-db" => Classification::guard("git init-db metadata write"),
        "grep" => classify_grep(args),
        "ls-remote" => classify_ls_remote(args, config),
        "diff" | "log" | "show" => classify_output_option(args, "output file option"),
        "diff-files" | "diff-index" | "diff-tree" | "whatchanged" | "range-diff" | "shortlog"
        | "blame" | "annotate" | "rev-list" => classify_output_option(args, "output file option"),
        _ if GUARDED_COMMANDS.contains(&name) => Classification::guard("guarded Git command"),
        _ if SAFE_COMMANDS.contains(&name) => Classification::allow("read-only Git command"),
        _ if commands.contains(name) => Classification::guard("unclassified Git command"),
        _ => Classification::guard("unknown or external Git command"),
    }
}
