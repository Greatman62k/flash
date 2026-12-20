//! Which kinds of helper program a Git command can start.
//!
//! A configured editor, pager, credential helper or transport command only
//! matters for a command that can reach it. `git status` never opens an editor,
//! asks for a password or pages its output, so a `core.editor` or a
//! `credential.helper` in `~/.gitconfig` says nothing about it. Guarding every
//! command because of such settings made each `git status` take a checkpoint on
//! an ordinary machine.
//!
//! The lists below name commands that cannot reach a kind of helper. Anything
//! not listed, including every unknown command, is assumed to reach all of
//! them, so a mistake here can only guard too much. Each entry was checked
//! against Git 2.43 on a terminal and on a pipe.

use std::ffi::{OsStr, OsString};

use super::config::GitConfig;

/// Commands that never open an editor and never reach a remote, and that do not page their output unless asked to (`-p`,
/// `--paginate` or a `pager.<command>` setting).
const NEVER_PAGE: &[&str] = &[
    "status",
    "rev-parse",
    "cat-file",
    "ls-files",
    "ls-tree",
    "rev-list",
    "for-each-ref",
    "show-ref",
    "show-branch",
    "merge-base",
    "merge-tree",
    "count-objects",
    "check-attr",
    "check-ignore",
    "check-mailmap",
    "check-ref-format",
    "var",
    "version",
    "symbolic-ref",
    "diff-files",
    "diff-index",
    "diff-tree",
    "name-rev",
    "describe",
    "cherry",
    "fsck",
    "fsck-objects",
    "verify-pack",
    "show-index",
    "get-tar-commit-id",
    "patch-id",
    "stripspace",
    "column",
];

/// Read-only commands that may page their output on a terminal, and that never
/// open an editor or reach a remote.
const PAGE_ONLY: &[&str] = &[
    "log",
    "diff",
    "show",
    "blame",
    "annotate",
    "shortlog",
    "range-diff",
    "whatchanged",
    "grep",
    "reflog",
];

/// Commands that may open an editor or page their output, but that only read
/// and write the local repository and never reach a remote.
const LOCAL_ONLY: &[&str] = &["branch", "tag", "add", "config"];

/// What a command can start. A field is `true` when the command may start that
/// kind of program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Reach<'a> {
    /// The resolved Git command, or empty when there is none.
    pub command: &'a str,
    /// A credential, askpass, SSH or proxy program, because it may reach a
    /// remote.
    pub transport: bool,
    /// An editor, because it may ask for a message or a todo list.
    pub editor: bool,
    /// A pager, because it may show its output on a terminal.
    pub pager: bool,
    /// A manual-page viewer, because it may show help.
    pub man: bool,
}

impl<'a> Reach<'a> {
    /// A command that is assumed to reach everything.
    pub(super) fn all(command: &'a str) -> Self {
        Self {
            command,
            transport: true,
            editor: true,
            pager: true,
            man: true,
        }
    }

    /// What `command` can start, given its arguments and the configuration it
    /// will run under.
    pub(super) fn of(
        command: &'a OsStr,
        prefix: &[OsString],
        rest: &[OsString],
        config: &GitConfig,
    ) -> Self {
        let Some(name) = command.to_str() else {
            return Self::all("");
        };
        let never_page = NEVER_PAGE.contains(&name);
        let page_only = PAGE_ONLY.contains(&name);
        let inert = never_page || page_only;
        Self {
            command: name,
            // A partial clone fetches missing objects on demand, from almost
            // any command.
            transport: !(inert || LOCAL_ONLY.contains(&name)) || config.is_partial_clone(),
            editor: may_open_editor(name, rest, inert),
            pager: config.stdout_is_terminal()
                && (!never_page || forces_pager(name, prefix, config)),
            man: name == "help" || asks_for_help(prefix, rest),
        }
    }
}

/// `git branch` opens an editor only for `--edit-description`, which Git also
/// accepts in any unambiguous abbreviation, so any `--e...` option counts. The
/// other commands that are not read-only are assumed to open one.
fn may_open_editor(name: &str, rest: &[OsString], inert: bool) -> bool {
    match name {
        "branch" => rest
            .iter()
            .any(|arg| arg.as_encoded_bytes().starts_with(b"--e")),
        _ => !inert,
    }
}

/// `git -p status` and `pager.status = true` page a command that would not.
fn forces_pager(name: &str, prefix: &[OsString], config: &GitConfig) -> bool {
    prefix
        .iter()
        .any(|arg| matches!(arg.to_str(), Some("-p" | "--paginate")))
        || config.has_key(&format!("pager.{name}"))
}

/// `git <command> --help` starts the manual-page viewer.
fn asks_for_help(prefix: &[OsString], rest: &[OsString]) -> bool {
    prefix
        .iter()
        .chain(rest)
        .any(|arg| arg.to_str().is_some_and(|arg| arg.starts_with("--help")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    fn reach(
        command: &'static str,
        prefix: &[&str],
        rest: &[&str],
        terminal: bool,
    ) -> Reach<'static> {
        let config = GitConfig::new().with_terminal_output(terminal);
        Reach::of(OsStr::new(command), &os(prefix), &os(rest), &config)
    }

    #[test]
    fn a_plumbing_command_reaches_nothing() {
        for command in NEVER_PAGE {
            let found = reach(command, &[], &[], true);
            assert!(!found.transport && !found.editor && !found.pager && !found.man);
        }
    }

    #[test]
    fn a_reader_reaches_only_the_pager_and_only_on_a_terminal() {
        for command in PAGE_ONLY {
            let on_terminal = reach(command, &[], &[], true);
            assert!(on_terminal.pager, "{command}");
            assert!(!on_terminal.transport && !on_terminal.editor && !on_terminal.man);
            assert!(!reach(command, &[], &[], false).pager, "{command}");
        }
    }

    #[test]
    fn an_unlisted_or_unknown_command_reaches_everything() {
        for command in ["push", "fetch", "commit", "clone", "rebase", "frobnicate"] {
            let found = reach(command, &[], &[], false);
            assert!(found.transport && found.editor, "{command}");
        }
    }

    #[test]
    fn a_local_only_command_cannot_reach_a_remote() {
        for command in LOCAL_ONLY {
            assert!(!reach(command, &[], &[], false).transport, "{command}");
        }
        for command in ["tag", "add", "config"] {
            assert!(reach(command, &[], &[], false).editor, "{command}");
        }
    }

    #[test]
    fn branch_opens_an_editor_only_for_its_edit_option() {
        assert!(!reach("branch", &[], &[], false).editor);
        assert!(!reach("branch", &[], &["--list", "-a", "-vv"], false).editor);
        assert!(!reach("branch", &[], &["topic"], false).editor);
        for option in ["--edit-description", "--edit-desc", "--e"] {
            assert!(reach("branch", &[], &[option], false).editor, "{option}");
        }
    }

    #[test]
    fn a_forced_pager_reaches_a_plumbing_command() {
        assert!(reach("status", &["-p"], &[], true).pager);
        assert!(reach("status", &["--paginate"], &[], true).pager);
        assert!(!reach("status", &["-p"], &[], false).pager);
    }

    /// A configuration built the way a real `git -c key=value` would build it.
    fn configured(settings: &[&str], terminal: bool) -> GitConfig {
        let mut args = Vec::new();
        for setting in settings {
            args.push(OsString::from("-c"));
            args.push(OsString::from(setting));
        }
        GitConfig::from_args_and_env_with(&args, |_| None)
            .expect("config")
            .with_terminal_output(terminal)
    }

    #[test]
    fn a_pager_setting_for_the_command_reaches_it() {
        let config = configured(&["pager.status=true"], true);
        assert!(Reach::of(OsStr::new("status"), &[], &[], &config).pager);
        assert!(!Reach::of(OsStr::new("rev-parse"), &[], &[], &config).pager);
    }

    #[test]
    fn help_reaches_the_manual_viewer() {
        assert!(reach("help", &[], &["status"], false).man);
        assert!(reach("log", &[], &["--help"], false).man);
        assert!(reach("log", &["--help"], &[], false).man);
        assert!(!reach("log", &[], &["--oneline"], false).man);
    }

    #[test]
    fn a_partial_clone_can_reach_a_remote_from_any_command() {
        for setting in [
            "extensions.partialclone=origin",
            "remote.origin.promisor=true",
        ] {
            let config = configured(&[setting], false);
            let found = Reach::of(OsStr::new("status"), &[], &[], &config);
            assert!(found.transport, "{setting}");
            assert!(!found.editor, "{setting}");
        }
        let plain = configured(&["remote.origin.promisor=false"], false);
        assert!(!Reach::of(OsStr::new("status"), &[], &[], &plain).transport);
    }
}
