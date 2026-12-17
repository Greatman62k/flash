//! Classify a Git invocation as safe or guarded.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};

/// Git aliases mapped to their expansion tokens.
pub type AliasMap = HashMap<OsString, Vec<OsString>>;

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
    fn allow(reason: &'static str) -> Self {
        Self {
            decision: Decision::Allow,
            reason,
        }
    }

    fn guard(reason: &'static str) -> Self {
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

    if let Some(expansion) = aliases.get(subcommand) {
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

fn is_global_value_option(arg: &OsStr) -> bool {
    matches!(
        arg.to_str(),
        Some(
            "-C" | "-c"
                | "--git-dir"
                | "--work-tree"
                | "--namespace"
                | "--config-env"
                | "--super-prefix"
                | "--attr-source"
        )
    )
}

fn is_global_attached_option(arg: &OsStr) -> bool {
    let bytes = arg.as_encoded_bytes();
    (bytes.starts_with(b"-C") || bytes.starts_with(b"-c")) && bytes.len() > 2
        || bytes.starts_with(b"--git-dir=")
        || bytes.starts_with(b"--work-tree=")
        || bytes.starts_with(b"--namespace=")
        || bytes.starts_with(b"--config-env=")
        || bytes.starts_with(b"--super-prefix=")
        || bytes.starts_with(b"--attr-source=")
        || bytes.starts_with(b"--exec-path=")
}

fn classify_subcommand(subcommand: &OsStr, args: &[OsString]) -> Classification {
    let Some(name) = subcommand.to_str() else {
        return Classification::allow("unknown non-UTF-8 subcommand");
    };
    match name {
        "reset" | "checkout" | "switch" | "restore" | "rm" | "rebase" | "merge" | "pull"
        | "cherry-pick" | "revert" | "am" | "apply" | "gc" | "prune" | "filter-branch"
        | "filter-repo" | "update-ref" | "read-tree" | "checkout-index" => {
            Classification::guard("guarded Git command")
        }
        "clean" => classify_clean(args),
        "mv" => classify_mv(args),
        "stash" => classify_stash(args),
        "commit" => classify_commit(args),
        "branch" => classify_branch(args),
        "tag" => classify_tag(args),
        "reflog" => classify_reflog(args),
        "worktree" => classify_worktree(args),
        "submodule" => classify_submodule(args),
        _ => Classification::allow("not a guarded Git command"),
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
        Some("update" | "deinit") => Classification::guard("submodule update or deinit"),
        _ => Classification::allow("submodule"),
    }
}

struct ParsedArgs {
    long: Vec<String>,
    short: Vec<char>,
    positionals: Vec<OsString>,
}

impl ParsedArgs {
    fn has_long(&self, name: &str) -> bool {
        self.long.iter().any(|option| option == name)
    }

    fn has_short(&self, flag: char) -> bool {
        self.short.contains(&flag)
    }

    fn first_positional(&self) -> Option<&OsStr> {
        self.positionals.first().map(OsString::as_os_str)
    }
}

fn parse_args(args: &[OsString], value_long: &[&str], value_short: &[char]) -> ParsedArgs {
    let mut parsed = ParsedArgs {
        long: Vec::new(),
        short: Vec::new(),
        positionals: Vec::new(),
    };
    let mut options_done = false;
    let mut index = 0;

    while index < args.len() {
        let arg = &args[index];
        if options_done {
            parsed.positionals.push(arg.clone());
            index += 1;
            continue;
        }
        let Some(text) = arg.to_str() else {
            parsed.positionals.push(arg.clone());
            index += 1;
            continue;
        };
        if text == "--" {
            options_done = true;
            index += 1;
            continue;
        }
        if let Some(long) = text.strip_prefix("--") {
            let (name, has_value) = match long.split_once('=') {
                Some((name, _)) => (name, true),
                None => (long, false),
            };
            parsed.long.push(name.to_string());
            index += if !has_value && value_long.contains(&name) {
                2
            } else {
                1
            };
            continue;
        }
        if text.starts_with('-') && text.len() > 1 {
            let chars: Vec<char> = text[1..].chars().collect();
            let mut consume_next = false;
            for (position, flag) in chars.iter().enumerate() {
                parsed.short.push(*flag);
                if value_short.contains(flag) {
                    consume_next = position + 1 == chars.len();
                    break;
                }
            }
            index += if consume_next { 2 } else { 1 };
            continue;
        }
        parsed.positionals.push(arg.clone());
        index += 1;
    }

    parsed
}
