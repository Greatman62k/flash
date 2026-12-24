//! Shell command parsing for agent hooks.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::GitInvocation;

#[path = "tokenize.rs"]
mod tokenize;
#[path = "wrappers.rs"]
mod wrappers;

use tokenize::tokenize;
use wrappers::{Unwrapped, basename, is_assignment, resolve_dir, unwrap_wrappers};

const MAX_SHELL_DEPTH: usize = 8;

/// What one shell command line does that the hook cares about.
#[derive(Default)]
pub(super) struct Found {
    pub(super) git: Vec<GitInvocation>,
    /// It runs a `flash` command that weakens protection.
    pub(super) switches_off: bool,
}

pub(super) fn scan(command: &str, cwd: &Path) -> Found {
    let mut out = Found::default();
    let mut state = ShellState {
        cwd: normalize_cwd(cwd),
        dir_stack: Vec::new(),
    };
    parse_into(command, &mut state, &mut out, 0);
    out
}

struct ShellState {
    cwd: PathBuf,
    dir_stack: Vec<PathBuf>,
}

pub(super) struct SimpleCommand {
    pub(super) words: Vec<String>,
    pub(super) subs: Vec<String>,
}

fn normalize_cwd(cwd: &Path) -> PathBuf {
    if let Ok(canonical) = cwd.canonicalize() {
        return canonical;
    }
    if cwd.is_absolute() {
        return cwd.to_path_buf();
    }
    std::env::current_dir()
        .map(|base| base.join(cwd))
        .unwrap_or_else(|_| cwd.to_path_buf())
}

fn parse_into(input: &str, state: &mut ShellState, out: &mut Found, depth: usize) {
    if depth > MAX_SHELL_DEPTH {
        return;
    }
    for command in tokenize(input) {
        handle_command(&command, state, out, depth);
    }
}

fn handle_command(command: &SimpleCommand, state: &mut ShellState, out: &mut Found, depth: usize) {
    for inner in &command.subs {
        let mut child = ShellState {
            cwd: state.cwd.clone(),
            dir_stack: Vec::new(),
        };
        parse_into(inner, &mut child, out, depth + 1);
    }
    let mut start = 0;
    while start < command.words.len() && is_assignment(&command.words[start]) {
        start += 1;
    }
    let words = &command.words[start..];
    let Some(first) = words.first() else {
        return;
    };
    match basename(first) {
        "cd" => {
            match cd_target(words) {
                Some("-") => {}
                Some(target) => {
                    if let Some(path) = resolve_dir(&state.cwd, target) {
                        state.cwd = path;
                    }
                }
                None => {
                    if let Some(home) = std::env::var_os("HOME")
                        && let Ok(path) = PathBuf::from(home).canonicalize()
                    {
                        state.cwd = path;
                    }
                }
            }
            return;
        }
        "pushd" => {
            state.dir_stack.push(state.cwd.clone());
            if let Some(target) = cd_target(words)
                && target != "-"
                && let Some(path) = resolve_dir(&state.cwd, target)
            {
                state.cwd = path;
            }
            return;
        }
        "popd" => {
            if let Some(path) = state.dir_stack.pop() {
                state.cwd = path;
            }
            return;
        }
        _ => {}
    }
    match unwrap_wrappers(words, &state.cwd) {
        Some(Unwrapped::Exec { name, args, cwd }) => {
            let base = basename(&name);
            if base == "flash" {
                let subcommand = args.iter().find(|arg| !arg.starts_with('-'));
                out.switches_off |= subcommand.is_some_and(|word| {
                    matches!(word.as_str(), "off" | "allow-once" | "uninstall")
                });
            } else if base == "git" {
                out.git.push(GitInvocation {
                    args: args.into_iter().map(OsString::from).collect(),
                    cwd,
                });
            } else if let Some(suffix) = base.strip_prefix("git-") {
                let mut git_args = vec![OsString::from(suffix)];
                git_args.extend(args.into_iter().map(OsString::from));
                out.git.push(GitInvocation {
                    args: git_args,
                    cwd,
                });
            }
        }
        Some(Unwrapped::Shell { command, cwd }) => {
            let mut child = ShellState {
                cwd,
                dir_stack: Vec::new(),
            };
            parse_into(&command, &mut child, out, depth + 1);
        }
        Some(Unwrapped::Eval { command }) => {
            parse_into(&command, state, out, depth + 1);
        }
        None => {}
    }
}

fn cd_target(words: &[String]) -> Option<&str> {
    let mut index = 1;
    if words.get(index).is_some_and(|word| word == "--") {
        index += 1;
    }
    words.get(index).map(String::as_str)
}
