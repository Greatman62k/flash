use std::collections::HashMap;
use std::ffi::{OsStr, OsString};

use super::options::{is_global_attached_option, is_global_value_option};

/// Git aliases mapped to their expansion tokens.
pub type AliasMap = HashMap<OsString, Vec<OsString>>;

/// Git commands and scripts that aliases must never override.
///
/// Git resolves built-ins and `git-*` commands before aliases, so an alias with
/// one of these names must not change how the guard classifies the command.
const RESERVED_COMMANDS: &[&str] = &[
    "add",
    "am",
    "annotate",
    "apply",
    "archive",
    "backfill",
    "bisect",
    "blame",
    "branch",
    "bugreport",
    "bundle",
    "cat-file",
    "check-attr",
    "check-ignore",
    "check-mailmap",
    "check-ref-format",
    "checkout",
    "checkout--worker",
    "checkout-index",
    "cherry",
    "cherry-pick",
    "clean",
    "clone",
    "column",
    "commit",
    "commit-graph",
    "commit-tree",
    "config",
    "count-objects",
    "credential",
    "credential-cache",
    "credential-cache--daemon",
    "credential-store",
    "describe",
    "diagnose",
    "diff",
    "diff-files",
    "diff-index",
    "diff-pairs",
    "diff-tree",
    "difftool",
    "fast-export",
    "fast-import",
    "fetch",
    "fetch-pack",
    "filter-branch",
    "filter-repo",
    "fmt-merge-msg",
    "for-each-ref",
    "for-each-repo",
    "format-patch",
    "fsck",
    "fsck-objects",
    "fsmonitor--daemon",
    "gc",
    "get-tar-commit-id",
    "grep",
    "hash-object",
    "help",
    "hook",
    "index-pack",
    "init",
    "init-db",
    "interpret-trailers",
    "last-modified",
    "log",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "mailinfo",
    "mailsplit",
    "maintenance",
    "merge",
    "merge-base",
    "merge-file",
    "merge-index",
    "merge-ours",
    "merge-recursive",
    "merge-recursive-ours",
    "merge-recursive-theirs",
    "merge-subtree",
    "merge-tree",
    "mktag",
    "mktree",
    "multi-pack-index",
    "mv",
    "name-rev",
    "notes",
    "pack-objects",
    "pack-redundant",
    "pack-refs",
    "patch-id",
    "pickaxe",
    "prune",
    "prune-packed",
    "pull",
    "push",
    "range-diff",
    "read-tree",
    "rebase",
    "receive-pack",
    "reflog",
    "refs",
    "remote",
    "remote-ext",
    "remote-fd",
    "repack",
    "replace",
    "replay",
    "repo",
    "rerere",
    "reset",
    "restore",
    "rev-list",
    "rev-parse",
    "revert",
    "rm",
    "send-pack",
    "shortlog",
    "show",
    "show-branch",
    "show-index",
    "show-ref",
    "sparse-checkout",
    "stage",
    "stash",
    "status",
    "stripspace",
    "submodule",
    "submodule--helper",
    "switch",
    "symbolic-ref",
    "tag",
    "unpack-file",
    "unpack-objects",
    "update-index",
    "update-ref",
    "update-server-info",
    "upload-archive",
    "upload-archive--writer",
    "upload-pack",
    "var",
    "verify-commit",
    "verify-pack",
    "verify-tag",
    "version",
    "whatchanged",
    "worktree",
    "write-tree",
];

/// Whether a command name must be treated as Git itself, not an alias.
pub(super) fn is_reserved_command(name: &str) -> bool {
    RESERVED_COMMANDS.contains(&name)
}

/// Whether Git knows this subcommand as a built-in or bundled helper.
pub(super) fn is_known_builtin(name: &str) -> bool {
    RESERVED_COMMANDS.contains(&name)
}

/// Look up an alias case-insensitively.
pub(super) fn lookup_alias<'a>(
    aliases: &'a AliasMap,
    subcommand: &OsStr,
) -> Option<&'a Vec<OsString>> {
    let name = subcommand.to_str()?;
    let lower = name.to_ascii_lowercase();
    if let Some(value) = aliases.get(OsStr::new(&lower)) {
        return Some(value);
    }
    aliases.iter().find_map(|(key, value)| {
        key.to_str()
            .is_some_and(|key| key.eq_ignore_ascii_case(name))
            .then_some(value)
    })
}

/// Extract aliases defined by `git -c alias.name=value` before the subcommand.
pub fn command_line_aliases(args: &[OsString]) -> AliasMap {
    let mut aliases = AliasMap::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let bytes = arg.as_encoded_bytes();
        if bytes == b"--" {
            break;
        }
        if bytes == b"-c" {
            if let Some(value) = args.get(index + 1)
                && let Some((name, expansion)) = parse_alias_config(value)
            {
                aliases.insert(OsString::from(name), expansion);
            }
            index += 2;
            continue;
        }
        if let Some(text) = arg.to_str()
            && let Some(config) = text.strip_prefix("-c")
            && !config.is_empty()
            && let Some((name, expansion)) = parse_alias_config_str(config)
        {
            aliases.insert(OsString::from(name), expansion);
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
        break;
    }
    aliases
}

fn parse_alias_config(value: &OsStr) -> Option<(String, Vec<OsString>)> {
    parse_alias_config_str(value.to_str()?)
}

fn parse_alias_config_str(value: &str) -> Option<(String, Vec<OsString>)> {
    let (key, value) = value.split_once('=')?;
    let key = key.to_ascii_lowercase();
    let name = key.strip_prefix("alias.")?;
    if name.is_empty() {
        return None;
    }
    let expansion = value.split_whitespace().map(OsString::from).collect();
    Some((name.to_string(), expansion))
}
