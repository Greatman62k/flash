use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::Command;

use super::config::{GitConfig, os_string_from_bytes, sanitize_git_probe};

/// Git aliases mapped to their expansion tokens.
pub type AliasMap = HashMap<OsString, Vec<OsString>>;

/// Sentinel expansion inserted when an alias value cannot be parsed safely.
pub(super) const BAD_ALIAS_TOKEN: &str = "\u{1}flash-bad-alias";

/// Git commands and scripts that aliases must never override.
///
/// This is the fallback set when the running Git cannot list its own commands.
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

/// Deprecated commands that Git still lets aliases override.
const ALIAS_OVERRIDABLE: &[&str] = &["whatchanged"];

/// The set of command names Git resolves before aliases.
#[derive(Debug, Clone)]
pub struct CommandSet {
    names: HashSet<String>,
}

impl CommandSet {
    pub fn from_names(names: impl IntoIterator<Item = String>) -> Self {
        Self {
            names: names.into_iter().collect(),
        }
    }

    /// Fallback set used by pure classification tests and old Git versions.
    pub fn static_set() -> Self {
        Self::from_names(RESERVED_COMMANDS.iter().map(|name| (*name).to_string()))
    }

    /// Ask the running Git which commands it knows, including external helpers.
    pub fn load(real_git: &Path) -> Self {
        flash_engine::perf::add("subprocess.git", 1);
        let mut command = Command::new(real_git);
        sanitize_git_probe(&mut command);
        let output = command.args(["--list-cmds=builtins,main,others"]).output();
        let Ok(output) = output else {
            return Self::static_set();
        };
        if !output.status.success() {
            return Self::static_set();
        }
        let names = String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>();
        if names.is_empty() {
            return Self::static_set();
        }
        Self::from_names(names)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.names.contains(name)
    }
}

pub(super) fn is_alias_overridable(name: &str) -> bool {
    ALIAS_OVERRIDABLE.contains(&name)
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

/// Split an alias expansion the way Git's `split_cmdline` does.
pub(super) fn split_alias_value(value: &OsStr) -> Result<Vec<OsString>, ()> {
    let tokens = AliasSplitter::new(value_bytes(value)).run()?;
    Ok(tokens
        .into_iter()
        .map(|bytes| os_string_from_bytes(&bytes))
        .collect())
}

struct AliasSplitter<'a> {
    bytes: &'a [u8],
    tokens: Vec<Vec<u8>>,
    current: Vec<u8>,
    in_token: bool,
    quote: Quote,
    index: usize,
}

impl<'a> AliasSplitter<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            tokens: Vec::new(),
            current: Vec::new(),
            in_token: false,
            quote: Quote::None,
            index: 0,
        }
    }

    fn run(mut self) -> Result<Vec<Vec<u8>>, ()> {
        while self.index < self.bytes.len() {
            let byte = self.bytes[self.index];
            match self.quote {
                Quote::Single => self.single_quoted(byte),
                Quote::Double => self.double_quoted(byte)?,
                Quote::None => self.unquoted(byte)?,
            }
            self.index += 1;
        }
        if self.quote != Quote::None {
            return Err(());
        }
        if self.in_token {
            self.tokens.push(self.current);
        }
        Ok(self.tokens)
    }

    fn single_quoted(&mut self, byte: u8) {
        if byte == b'\'' {
            self.quote = Quote::None;
        } else {
            self.current.push(byte);
        }
        self.in_token = true;
    }

    fn double_quoted(&mut self, byte: u8) -> Result<(), ()> {
        if byte == b'"' {
            self.quote = Quote::None;
        } else if byte == b'\\' {
            self.index += 1;
            let escaped = *self.bytes.get(self.index).ok_or(())?;
            self.current.push(escaped);
        } else {
            self.current.push(byte);
        }
        self.in_token = true;
        Ok(())
    }

    fn unquoted(&mut self, byte: u8) -> Result<(), ()> {
        if byte.is_ascii_whitespace() {
            if self.in_token {
                self.tokens.push(std::mem::take(&mut self.current));
                self.in_token = false;
            }
        } else if byte == b'\'' {
            self.quote = Quote::Single;
            self.in_token = true;
        } else if byte == b'"' {
            self.quote = Quote::Double;
            self.in_token = true;
        } else if byte == b'\\' {
            self.index += 1;
            let escaped = *self.bytes.get(self.index).ok_or(())?;
            self.current.push(escaped);
            self.in_token = true;
        } else {
            self.current.push(byte);
            self.in_token = true;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Quote {
    None,
    Single,
    Double,
}

#[cfg(unix)]
fn value_bytes(value: &OsStr) -> &[u8] {
    use std::os::unix::ffi::OsStrExt;

    value.as_bytes()
}

#[cfg(not(unix))]
fn value_bytes(value: &OsStr) -> &[u8] {
    value.to_str().map(str::as_bytes).unwrap_or(&[])
}

/// Extract aliases defined by command-line and environment configuration.
pub fn command_line_aliases(args: &[OsString]) -> AliasMap {
    command_line_aliases_with_env(args, |name| std::env::var_os(name))
}

pub fn command_line_aliases_with_env<F>(args: &[OsString], env: F) -> AliasMap
where
    F: Fn(&str) -> Option<OsString>,
{
    GitConfig::from_args_and_env_with(args, env)
        .map(|config| config.aliases())
        .unwrap_or_default()
}
