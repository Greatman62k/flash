//! Which shell lines clearly change no file.
//!
//! The hook saves a snapshot before every other line, so this is a list of
//! what is known to only read. Anything left off it costs one extra save.
//! Anything wrongly on it can lose work: add a program only if no option of it
//! writes a file or runs another program, or that option is rejected here.
//!
//! Git is left to the Git guard, which has its own rules.

use std::path::Path;

use super::tokenize::tokenize;
use super::wrappers::{is_assignment, shell_c_command};
use super::{MAX_SHELL_DEPTH, SimpleCommand, scan};

/// Programs with no option that writes a file or runs a program.
const READERS: &[&str] = &[
    ":",
    "[",
    "[[",
    "basename",
    "cat",
    "cd",
    "cksum",
    "cmp",
    "column",
    "comm",
    "cut",
    "date",
    "df",
    "diff",
    "dirname",
    "du",
    "echo",
    "egrep",
    "exit",
    "expr",
    "false",
    "fgrep",
    "free",
    "grep",
    "head",
    "hexdump",
    "id",
    "join",
    "jq",
    "ls",
    "md5sum",
    "nl",
    "nproc",
    "od",
    "paste",
    "popd",
    "printenv",
    "printf",
    "ps",
    "pushd",
    "pwd",
    "readlink",
    "realpath",
    "rev",
    "seq",
    "sha1sum",
    "sha256sum",
    "shasum",
    "sleep",
    "stat",
    "tac",
    "tail",
    "test",
    "tr",
    "true",
    "type",
    "uname",
    "uptime",
    "wc",
    "which",
    "whoami",
];

/// Words that say nothing about what runs.
const KEYWORDS: &[&str] = &[
    "!", "{", "}", "do", "done", "elif", "else", "fi", "if", "then", "until", "while",
];

/// Variables that change how a reader prints, never what runs.
const HARMLESS: &[&str] = &[
    "CLICOLOR",
    "COLUMNS",
    "FORCE_COLOR",
    "LANG",
    "LC_ALL",
    "LC_COLLATE",
    "LC_CTYPE",
    "NO_COLOR",
    "TERM",
    "TZ",
];

const SHELLS: &[&str] = &["ash", "bash", "dash", "ksh", "mksh", "sh", "zsh"];

pub(in super::super) fn is_read_only(line: &str) -> bool {
    reads_only(line, 0)
}

fn reads_only(line: &str, depth: usize) -> bool {
    if depth > MAX_SHELL_DEPTH {
        return false;
    }
    let tokens = tokenize(line);
    !tokens.opaque
        && tokens
            .commands
            .iter()
            .all(|command| command_reads_only(command, depth))
}

/// Whether `line` may change files. `is_read_only` leaves Git to the Git guard,
/// which only looks at the session's own folder: for any other folder a Git
/// command that is not plainly a reader counts as a change.
pub(in crate::guard::hook) fn may_change(line: &str) -> bool {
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

fn command_reads_only(command: &SimpleCommand, depth: usize) -> bool {
    !command.writes && program_only_reads(command, depth)
}

/// Whether what `command` runs only reads, wherever its output goes.
pub(super) fn program_only_reads(command: &SimpleCommand, depth: usize) -> bool {
    if !command.subs.iter().all(|sub| reads_only(sub, depth + 1)) {
        return false;
    }
    let mut words = command.words.as_slice();
    while let Some(word) = words.first() {
        if is_assignment(word) {
            let name = word.split('=').next().unwrap_or_default();
            if !HARMLESS.contains(&name) {
                return false;
            }
        } else if !KEYWORDS.contains(&word.as_str()) {
            break;
        }
        words = &words[1..];
    }
    program_reads_only(words, !command.subs.is_empty(), depth)
}

/// `computed`: some argument comes from a substitution, so it is not known.
fn program_reads_only(words: &[String], computed: bool, depth: usize) -> bool {
    let Some((word, args)) = words.split_first() else {
        return true;
    };
    // `./ls` or `/tmp/ls` could be anything.
    let name = word
        .strip_prefix("/usr/bin/")
        .or_else(|| word.strip_prefix("/bin/"))
        .unwrap_or(word);
    let unknown_args = computed || args.iter().any(|arg| arg.contains('$'));
    // Bash evaluates a subscript such as `a[$(cmd)]` in these, even when it
    // is single-quoted.
    let evaluates = matches!(name, "[" | "[[" | "test" | "printf")
        && args
            .iter()
            .any(|arg| arg.contains("$(") || arg.contains('`'));
    match name {
        _ if evaluates => false,
        _ if READERS.contains(&name) => true,
        _ if SHELLS.contains(&name) => shell_reads_only(args, depth),
        "time" | "nice" | "timeout" | "stdbuf" | "command" | "xargs" => {
            wrapped_reads_only(name, args, computed, depth)
        }
        "env" | "hostname" => args.is_empty(),
        // Its script may hold `$`, the last line, so it is judged first.
        "sed" => !computed && sed_only_prints(args),
        // Their harmful forms are options, which a variable could supply.
        _ if unknown_args => false,
        "git" => !has_long(args, "--output"),
        "flash" => args.first().is_some_and(|arg| {
            // Flash takes its own safety snapshot where one is needed.
            [
                "status",
                "log",
                "doctor",
                "undo",
                "restore",
                "checkpoint",
                "--help",
                "--version",
            ]
            .contains(&arg.as_str())
        }),
        "find" => !args.iter().any(|arg| {
            matches!(
                arg.as_str(),
                "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir" | "-fls"
            ) || arg.starts_with("-fprint")
        }),
        "sort" => !has_short(args, 'o') && !has_long(args, "--o") && !has_long(args, "--co"),
        "tree" => !has_short(args, 'o') && !has_short(args, 'R'),
        "file" => !has_short(args, 'C') && !has_long(args, "--c"),
        "rg" => !has_long(args, "--pre") && !has_long(args, "--hostname-bin"),
        // A second file name is where `uniq` writes.
        // A pattern can expand to two names.
        "uniq" => operands(args) <= 1 && !args.iter().any(|arg| arg.contains(['*', '?', '[', '{'])),
        _ => false,
    }
}

fn shell_reads_only(args: &[String], depth: usize) -> bool {
    // A start-up file of the caller's choosing runs first.
    if has_long(args, "--rcfile") || has_long(args, "--init-file") {
        return false;
    }
    shell_c_command(args).is_some_and(|line| reads_only(&line, depth + 1))
}

fn wrapped_reads_only(name: &str, args: &[String], computed: bool, depth: usize) -> bool {
    // Each wrapper is one level, or a long chain of them can run out of stack.
    // Past the limit the line is not clearly read-only, so it is saved first.
    if depth >= MAX_SHELL_DEPTH {
        return false;
    }
    let mut args = args;
    if name == "command" && args.first().is_some_and(|arg| arg == "-v" || arg == "-V") {
        return true;
    }
    let takes_value: &[&str] = match name {
        "nice" => &["-n"],
        "timeout" => &["-s", "-k", "--signal", "--kill-after"],
        "stdbuf" => &["-i", "-o", "-e"],
        "xargs" => &["-I", "-n", "-L", "-P", "-d", "-E", "-s"],
        _ => &[],
    };
    while let Some(arg) = args.first().filter(|arg| arg.starts_with('-')) {
        // `xargs -a FILE` and friends are not worth telling apart.
        // `/usr/bin/time` can write its report to a file.
        if name == "command" || (name == "xargs" && arg == "-a") || (name == "time" && arg != "-p")
        {
            return false;
        }
        let skip = if takes_value.contains(&arg.as_str()) {
            2
        } else {
            1
        };
        args = args.get(skip..).unwrap_or_default();
    }
    if name == "timeout" {
        args = args.get(1..).unwrap_or_default();
    }
    // `xargs` adds arguments that are not known here.
    program_reads_only(args, computed || name == "xargs", depth + 1)
}

/// How many arguments are not options. `-` alone is standard input, and after
/// `--` everything is a file.
fn operands(args: &[String]) -> usize {
    let end = args.iter().position(|arg| arg == "--");
    let (before, after) = args.split_at(end.unwrap_or(args.len()));
    before
        .iter()
        .filter(|arg| *arg == "-" || !arg.starts_with('-'))
        .count()
        + after.len().saturating_sub(1)
}

/// A short option, alone or bundled: `-o`, `-uo`, `-ofile`.
fn has_short(args: &[String], flag: char) -> bool {
    args.iter()
        .any(|arg| arg.starts_with('-') && !arg.starts_with("--") && arg.contains(flag))
}

/// A long option starting with `prefix`; GNU tools accept abbreviations.
fn has_long(args: &[String], prefix: &str) -> bool {
    args.iter().any(|arg| arg.starts_with(prefix))
}

/// Only `sed -n 'N,Mp' file...`, the way agents read part of a file. Other
/// scripts can write files and run programs.
fn sed_only_prints(args: &[String]) -> bool {
    let [flag, script, files @ ..] = args else {
        return false;
    };
    let address = |part: &str| part == "$" || part.chars().all(|ch| ch.is_ascii_digit());
    flag == "-n"
        && script.split(';').all(|step| {
            step.strip_suffix('p')
                .is_some_and(|range| range.split(',').all(address))
        })
        && files.iter().all(|file| !file.starts_with(['-', '$']))
}

#[cfg(test)]
#[path = "read_only_tests.rs"]
mod tests;
