//! Shell command parsing for agent hooks.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::GitInvocation;

#[path = "named.rs"]
mod named;
#[path = "read_only.rs"]
mod read_only;
#[path = "tokenize.rs"]
mod tokenize;
#[path = "wrappers.rs"]
mod wrappers;

use named::Mentions;
pub(super) use named::{Reach, matches, paths_in, reached, wildcard};
pub(super) use read_only::is_read_only;
use read_only::program_only_reads;
use tokenize::tokenize;
pub(super) use wrappers::expand;
use wrappers::{Unwrapped, basename, is_assignment, resolve_dir, unwrap_wrappers};

const MAX_SHELL_DEPTH: usize = 8;

/// `for f in LIST` and `export NAME=VALUE` only hold on to words.
const HOLDERS: &[&str] = &[
    "for", "select", "case", "export", "local", "declare", "readonly",
];

/// What one shell command line does that the hook cares about.
#[derive(Default)]
pub(super) struct Found {
    pub(super) git: Vec<GitInvocation>,
    /// It runs a `flash` command that weakens protection.
    pub(super) switches_off: bool,
    /// Every directory a command of the line runs in.
    pub(super) dirs: Vec<PathBuf>,
    /// The directory the shell is left in.
    pub(super) end: PathBuf,
    /// A `cd` or `pushd` goes somewhere the line does not spell out.
    pub(super) lost: bool,
    /// The paths the line names, which may be in another project.
    pub(super) mentions: Mentions,
    /// Each program the line runs, with what it is given.
    pub(super) runs: Vec<Run>,
    /// Shell scripts the line runs.
    pub(super) scripts: Vec<ScriptRef>,
}

/// A script file as a line names it.
pub(super) struct ScriptRef {
    pub(super) word: String,
    pub(super) cwd: PathBuf,
    /// Run in the shell itself, with `.` or `source`.
    pub(super) sourced: bool,
    /// Run by its own path, so its first line says what reads it.
    pub(super) by_name: bool,
}

/// One program of a line. `=` stands for values set on the line, which a later
/// command may use.
pub(super) struct Run {
    pub(super) program: String,
    pub(super) args: Vec<String>,
    /// Files its output goes to.
    pub(super) outputs: Vec<String>,
    pub(super) cwd: PathBuf,
    /// It only reads.
    pub(super) reads: bool,
}

impl Found {
    fn ran(&mut self, program: &str, args: &[String], cwd: &Path, reads: bool) {
        // Its words are held for later, and recorded as values.
        if HOLDERS.contains(&program) {
            return;
        }
        self.runs.push(Run {
            program: basename(program).to_string(),
            args: args.to_vec(),
            outputs: Vec::new(),
            cwd: cwd.to_path_buf(),
            reads,
        });
    }

    /// The redirects of `command`, and the values it sets.
    fn ran_around(&mut self, command: &SimpleCommand, start: usize, cwd: &Path) {
        let words = &command.words[start..];
        let holds = words
            .first()
            .is_some_and(|word| HOLDERS.contains(&word.as_str()));
        let held = if holds { words.len() } else { 0 };
        let values: Vec<String> = command.words[..start + held]
            .iter()
            .map(|word| word.split_once('=').map_or(word.as_str(), |pair| pair.1))
            .map(ToOwned::to_owned)
            .collect();
        self.ran("=", &values, cwd, false);
        if let Some(run) = self.runs.last_mut() {
            run.outputs.clone_from(&command.outputs);
        }
    }

    /// Note the script that `words` runs, if they run one.
    fn script(&mut self, words: &[String], cwd: &Path) {
        let Some(first) = words.first() else { return };
        let shell =
            |word: &String| matches!(basename(word), "bash" | "sh" | "zsh" | "dash" | "ksh");
        let operand = |from: usize| words[from..].iter().find(|word| !word.starts_with('-'));
        let (word, sourced, by_name) = if first == "." || first == "source" {
            (operand(1), true, false)
        } else if let Some(at) = words.iter().position(shell) {
            (operand(at + 1), false, false)
        } else {
            (first.contains('/').then_some(first), false, true)
        };
        if let Some(word) = word {
            self.scripts.push(ScriptRef {
                word: word.clone(),
                cwd: cwd.to_path_buf(),
                sourced,
                by_name,
            });
        }
    }

    fn runs_in(&mut self, dir: &Path) {
        if !self.dirs.iter().any(|seen| seen == dir) {
            self.dirs.push(dir.to_path_buf());
        }
    }
}

pub(super) fn scan(command: &str, cwd: &Path) -> Found {
    let mut out = Found::default();
    let mut state = ShellState {
        cwd: normalize_cwd(cwd),
        dir_stack: Vec::new(),
    };
    out.runs_in(&state.cwd);
    parse_into(command, &mut state, &mut out, 0);
    out.end = state.cwd;
    out
}

/// The words of each command of `line`, without the values set before them.
/// Commands inside `$(...)` are left out.
pub(super) fn simple_words(line: &str) -> Vec<Vec<String>> {
    let mut commands = simple_words_and_values(line);
    for words in &mut commands {
        let values = words.iter().take_while(|word| is_assignment(word)).count();
        words.drain(..values);
    }
    commands.retain(|words| !words.is_empty());
    commands
}

pub(super) fn simple_words_and_values(line: &str) -> Vec<Vec<String>> {
    tokenize(line)
        .commands
        .into_iter()
        .map(|command| command.words)
        .collect()
}

/// Whether `line` may change files. `is_read_only` leaves Git to the Git guard,
/// which only looks at the session's own folder: for any other folder a Git
/// command that is not plainly a reader counts as a change.
pub(super) fn may_change(line: &str) -> bool {
    !is_read_only(line)
        || scan(line, Path::new("/")).git.iter().any(|git| {
            let mut args = git.args.iter().filter_map(|arg| arg.to_str());
            let subcommand = loop {
                match args.next() {
                    // These take the next word.
                    Some("-C" | "-c") => {
                        args.next();
                    }
                    Some(arg) if arg.starts_with('-') => {}
                    other => break other,
                }
            };
            !subcommand.is_none_or(|name| GIT_READERS.contains(&name))
        })
}

const GIT_READERS: &[&str] = &[
    "blame",
    "cat-file",
    "describe",
    "diff",
    "grep",
    "help",
    "log",
    "ls-files",
    "rev-list",
    "rev-parse",
    "shortlog",
    "show",
    "status",
    "version",
];

struct ShellState {
    cwd: PathBuf,
    dir_stack: Vec<PathBuf>,
}

pub(super) struct SimpleCommand {
    pub(super) words: Vec<String>,
    pub(super) subs: Vec<String>,
    /// Its output goes to a file.
    pub(super) writes: bool,
    /// The files its output goes to.
    pub(super) outputs: Vec<String>,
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
    let tokens = tokenize(input);
    out.mentions.opaque |= tokens.opaque;
    for command in tokens.commands {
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
    out.runs_in(&state.cwd);
    let mut start = 0;
    while start < command.words.len() && is_assignment(&command.words[start]) {
        start += 1;
    }
    let words = &command.words[start..];
    let reads = program_only_reads(command, depth);
    out.mentions.note_around(command, start, reads, &state.cwd);
    out.ran_around(command, start, &state.cwd);
    // In a line that is not fully understood, any word may be a target.
    if out.mentions.opaque
        && let Some(program) = words.first()
    {
        out.ran("?", std::slice::from_ref(program), &state.cwd, reads);
    }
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
                    } else {
                        out.lost |= unspelt(command, target);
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
            {
                if let Some(path) = resolve_dir(&state.cwd, target) {
                    state.cwd = path;
                } else {
                    out.lost |= unspelt(command, target);
                }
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
    out.mentions.fed |= words
        .iter()
        .any(|word| matches!(basename(word), "xargs" | "parallel"));
    match unwrap_wrappers(words, &state.cwd) {
        Some(Unwrapped::Exec { name, args, cwd }) => {
            out.runs_in(&cwd);
            let mut line = vec![name.clone()];
            line.extend(args.iter().cloned());
            out.script(&line, &cwd);
            let base = basename(&name);
            // Git is the Git guard's: what it names counts only if something
            // else on the line takes it from there.
            let git = base == "git" || base.starts_with("git-");
            let computed = !command.subs.is_empty() || args.iter().any(|arg| arg.contains('$'));
            out.mentions.fed |= computed && !reads && !git;
            out.mentions.note(&args, reads || git, &cwd);
            if !HOLDERS.contains(&words[0].as_str()) {
                out.ran(&name, &args, &cwd, reads || git);
            }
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
            // `sh -c 'rm "$1"' _ /path` names its target outside the script.
            out.mentions.note(&words[1..], reads, &cwd);
            out.runs_in(&cwd);
            let mut child = ShellState {
                cwd,
                dir_stack: Vec::new(),
            };
            parse_into(&command, &mut child, out, depth + 1);
        }
        Some(Unwrapped::Eval { command }) => {
            parse_into(&command, state, out, depth + 1);
        }
        None => {
            // `bash x.sh` comes here: a shell with no `-c`.
            out.script(words, &state.cwd);
            out.mentions.note(&words[1..], reads, &state.cwd);
            out.ran(first, &words[1..], &state.cwd, reads);
        }
    }
}

/// Whether the shell fills in `target`, so its folder cannot be told from here.
/// A folder that is merely not there yet is not one of these.
fn unspelt(command: &SimpleCommand, target: &str) -> bool {
    target.is_empty() || !command.subs.is_empty() || target.contains(['$', '`', '*', '?'])
}

fn cd_target(words: &[String]) -> Option<&str> {
    let mut index = 1;
    if words.get(index).is_some_and(|word| word == "--") {
        index += 1;
    }
    words.get(index).map(String::as_str)
}
