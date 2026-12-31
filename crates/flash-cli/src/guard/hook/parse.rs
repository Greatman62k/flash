//! Shell command parsing for agent hooks.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::GitInvocation;

#[path = "decoded.rs"]
mod decoded;
#[path = "fed.rs"]
mod fed;
#[path = "flash_call.rs"]
mod flash_call;
#[path = "folders.rs"]
mod folders;
#[path = "named.rs"]
mod named;
#[path = "read_only.rs"]
mod read_only;
#[path = "tokenize.rs"]
mod tokenize;
#[path = "wrappers.rs"]
mod wrappers;
#[path = "written.rs"]
mod written;

use super::patch::real_path;
use flash_call::{runs_plain_git, starts_shell_by_flash_run};
use folders::Folders;
pub(super) use folders::removes;
use named::Mentions;
pub(super) use named::{Reach, matches, paths_in, reached, wildcard};
pub(super) use read_only::is_read_only;
pub(in crate::guard::hook) use read_only::may_change;
use read_only::program_only_reads;
pub(super) use tokenize::plain_command;
use tokenize::tokenize;
pub(super) use wrappers::expand;
use wrappers::{Unwrapped, basename, is_assignment, unwrap_wrappers};

const MAX_SHELL_DEPTH: usize = 8;

/// `for f in LIST` and `export NAME=VALUE` only hold on to words.
const HOLDERS: &[&str] = &[
    "for", "select", "case", "export", "local", "declare", "readonly",
];

/// What one shell command line does that the hook cares about.
#[derive(Default)]
pub(super) struct Found {
    pub(super) git: Vec<GitInvocation>,
    /// The commands being read are in a shell under `flash run`.
    under_flash_run: bool,
    /// It runs a `flash` command that weakens protection.
    pub(super) switches_off: bool,
    /// Such a call by a program the line does not spell out. It counts only on
    /// a line that mentions `flash`.
    unnamed_off: bool,
    /// What the line has set so far.
    values: flash_call::Values,
    /// Every directory a command of the line runs in.
    pub(super) dirs: Vec<PathBuf>,
    /// The directory the shell is left in.
    pub(super) end: PathBuf,
    /// A `cd` or `pushd` goes somewhere the line does not spell out.
    pub(super) lost: bool,
    /// Something is removed or overwritten after such a `cd`.
    pub(super) lost_removal: bool,
    /// The paths the line names, which may be in another project.
    pub(super) mentions: Mentions,
    /// Each program the line runs, with what it is given.
    pub(super) runs: Vec<Run>,
    /// Shell scripts the line runs.
    pub(super) scripts: Vec<ScriptRef>,
    /// A shell is handed commands the line does not spell out.
    pub(super) unread_input: bool,
    /// What it writes that it may run.
    handed: written::Handed,
    decoded: decoded::Decoded,
}

/// A script file as a line names it.
pub(super) struct ScriptRef {
    pub(super) word: String,
    pub(super) cwd: PathBuf,
    /// Run in the shell itself, with `.` or `source`.
    pub(super) sourced: bool,
    /// Run by its own path, so its first line says what reads it.
    pub(super) by_name: bool,
    /// How many of the line's runs come before it.
    pub(super) after: usize,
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
                after: self.runs.len(),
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
    let mut state = Folders::new(normalize_cwd(cwd));
    out.runs_in(&state.cwd);
    parse_into(command, &mut state, &mut out, 0);
    out.switches_off |= out.unnamed_off && command.contains("flash");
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

#[derive(Default)]
pub(super) struct SimpleCommand {
    pub(super) words: Vec<String>,
    pub(super) subs: Vec<String>,
    /// Its output goes to a file.
    pub(super) writes: bool,
    /// The files its output goes to.
    pub(super) outputs: Vec<String>,
    /// Where its input comes from, if the line says.
    input: Option<fed::Input>,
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

fn parse_into(input: &str, state: &mut Folders, out: &mut Found, depth: usize) {
    if depth > MAX_SHELL_DEPTH {
        return;
    }
    let tokens = tokenize(&flash_call::named_lookups(input));
    out.mentions.opaque |= tokens.opaque;
    for (at, command) in tokens.commands.iter().enumerate() {
        handle_command(command, state, out, depth);
        fed::read(command, &tokens.commands, state, out, depth);
        written::note(at, &tokens.commands, out);
        decoded::note(at, &tokens.commands, &state.cwd, out);
    }
}

/// Text `command` writes and may run, each with a folder it could run in.
pub(super) fn written_lines(command: &str, cwd: &Path) -> Vec<(String, PathBuf)> {
    written::lines(&scan(command, cwd))
}

/// Whether `command` gives a shell text that only exists once decoded.
pub(super) fn runs_decoded(command: &str, cwd: &Path) -> bool {
    decoded::runs(&scan(command, cwd))
}

fn handle_command(command: &SimpleCommand, state: &mut Folders, out: &mut Found, depth: usize) {
    for inner in &command.subs {
        let mut child = state.clone();
        parse_into(inner, &mut child, out, depth + 1);
    }
    out.runs_in(&state.cwd);
    let mut start = 0;
    while start < command.words.len() && is_assignment(&command.words[start]) {
        start += 1;
    }
    flash_call::remember(&mut out.values, &command.words);
    let words = &command.words[start..];
    let reads = program_only_reads(command, depth);
    out.mentions.note_around(command, start, reads, &state.cwd);
    out.ran_around(command, start, &state.cwd);
    note_filled(&command.words[start..], &command.outputs, state, out, reads);
    // In a line that is not fully understood, any word may be a target.
    if out.mentions.opaque
        && let Some(program) = words.first()
    {
        out.ran("?", std::slice::from_ref(program), &state.cwd, reads);
    }
    match state.follow(command, start) {
        Ok(true) => return,
        Ok(false) => {}
        Err(()) => {
            out.lost = true;
            return;
        }
    }
    let Some(first) = words.first() else {
        out.lost_removal |= state.unknown && !command.outputs.is_empty();
        return;
    };
    out.mentions.fed |= words.iter().any(|word| is_feeder(word));
    let named = flash_call::program_words(&out.values, words);
    match unwrap_wrappers(&named, &state.cwd) {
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
                out.lost_removal |= state.unknown
                    && (folders::removes_here(basename(&name), &args)
                        || !command.outputs.is_empty());
            }
            out.unnamed_off |=
                flash_call::unnamed_weakens(&out.values, &name, &args, !command.subs.is_empty());
            if base == "flash" {
                let fed = !command.subs.is_empty() || words.iter().any(|word| is_feeder(word));
                out.switches_off |= flash_call::weakens(&out.values, &args, fed);
            } else if base == "find" && depth < MAX_SHELL_DEPTH {
                for words in flash_call::found_runs(&args) {
                    // Read only for what it does to protection: what to save
                    // is worked out from the `find` itself.
                    let mut inner = Found {
                        values: out.values.clone(),
                        ..Found::default()
                    };
                    let run = SimpleCommand {
                        words,
                        ..SimpleCommand::default()
                    };
                    handle_command(&run, &mut state.clone(), &mut inner, depth + 1);
                    out.switches_off |= inner.switches_off;
                    out.unnamed_off |= inner.unnamed_off;
                }
            } else if base == "git" {
                let wrapped = out.under_flash_run && runs_plain_git(&command.words);
                out.git.push(GitInvocation {
                    args: args.into_iter().map(OsString::from).collect(),
                    cwd,
                    wrapped,
                });
            } else if let Some(suffix) = base.strip_prefix("git-") {
                let mut git_args = vec![OsString::from(suffix)];
                git_args.extend(args.into_iter().map(OsString::from));
                out.git.push(GitInvocation {
                    args: git_args,
                    cwd,
                    wrapped: false,
                });
            }
        }
        Some(Unwrapped::Shell {
            command: inner,
            cwd,
        }) => {
            // `sh -c 'rm "$1"' _ /path` names its target outside the script.
            out.mentions.note(&words[1..], reads, &cwd);
            out.runs_in(&cwd);
            let before = &command.words[..start];
            let mut child = state.child(cwd, before);
            let outer = out.under_flash_run;
            // A line that names `PATH` may take the wrapper off it.
            out.under_flash_run =
                (outer || starts_shell_by_flash_run(&named)) && !inner.contains("PATH");
            parse_into(&inner, &mut child, out, depth + 1);
            out.under_flash_run = outer;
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

/// Name the paths a command holds in variables as well as as written. This
/// only adds folders to save: where the shell goes is still read from the line.
fn note_filled(
    words: &[String],
    outputs: &[String],
    state: &Folders,
    out: &mut Found,
    reads: bool,
) {
    let program = words.first().map_or("", |word| basename(word));
    // A `cd` the line spells out is followed. One to an inherited folder is
    // not, so that folder is saved as if it were named for a change.
    let moves = matches!(program, "cd" | "pushd");
    let git = words.iter().any(|word| {
        let name = basename(word);
        name == "git" || name.starts_with("git-")
    });
    let filled: Vec<String> = words
        .iter()
        .filter_map(|word| {
            if moves {
                state.as_inherited(word)
            } else {
                state.as_run(word)
            }
        })
        .collect();
    out.mentions
        .note(&filled, !moves && (reads || git), &state.cwd);
    let outputs: Vec<String> = outputs
        .iter()
        .filter_map(|word| state.as_run(word))
        .collect();
    out.mentions.note(&outputs, false, &state.cwd);
}

/// A program that hands what it reads to another as arguments.
fn is_feeder(word: &str) -> bool {
    matches!(basename(word), "xargs" | "parallel")
}
