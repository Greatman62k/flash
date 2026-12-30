//! What a shell is handed on its input, or through `<(...)`.
//!
//! Text the line spells out is read as the shell's commands, and a file as a
//! script. Anything else cannot be read before it runs.

use super::tokenize::tokenize;
use super::{Folders, Found, ScriptRef, SimpleCommand};
use super::{
    Unwrapped, basename, flash_call, is_assignment, parse_into, simple_words, unwrap_wrappers,
};

pub(super) enum Input {
    /// Another command's output, by its place in the line. None for a group's.
    Pipe(Option<usize>),
    File(String),
    /// A `<<<` word.
    Text(String),
    /// Its lines follow, and are read as commands where they stand.
    Heredoc,
    /// What `<(...)` runs.
    Process(String),
}

enum Fed {
    /// Nothing more to read.
    Nothing,
    Lines(String),
    Files(Vec<String>),
    Unread,
}

/// Read what `command` is handed, if it is a shell that runs its input.
pub(super) fn read(
    command: &SimpleCommand,
    line: &[SimpleCommand],
    state: &mut Folders,
    out: &mut Found,
    depth: usize,
) {
    let Some(input) = &command.input else { return };
    let start = command
        .words
        .iter()
        .take_while(|w| is_assignment(w))
        .count();
    let words = flash_call::program_words(&out.values, &command.words[start..]);
    let Some(sourced) = runs_input(&words, &state.cwd, input) else {
        return;
    };
    let fed = match input {
        Input::Text(text) if command.subs.is_empty() => spelt(text.clone()),
        Input::Text(_) => Fed::Unread,
        _ => from(input, line, 0),
    };
    match fed {
        Fed::Nothing => {}
        Fed::Lines(text) if sourced => parse_into(&text, state, out, depth + 1),
        Fed::Lines(text) => {
            let before = &command.words[..start];
            let mut child = state.child(state.cwd.clone(), before);
            parse_into(&text, &mut child, out, depth + 1);
        }
        Fed::Files(files) => {
            for word in files {
                out.scripts.push(ScriptRef {
                    word,
                    cwd: state.cwd.clone(),
                    sourced,
                    by_name: false,
                    // The last run is this shell, which makes nothing first.
                    after: out.runs.len().saturating_sub(1),
                });
            }
        }
        // As `eval "$(...)"`, which is how tools set a shell up.
        Fed::Unread if sourced && matches!(input, Input::Process(_)) => {}
        Fed::Unread => out.unread_input = true,
    }
}

/// Whether `words` run what they are handed, and if so whether in the shell
/// itself, as `.` does.
pub(super) fn runs_input(words: &[String], cwd: &std::path::Path, input: &Input) -> Option<bool> {
    // A file named as the script leaves the input as data.
    let stdin = |name: &str| matches!(name, "-" | "/dev/stdin" | "/proc/self/fd/0");
    let is_shell = |word: &String| {
        matches!(
            basename(word),
            "bash" | "sh" | "zsh" | "dash" | "ksh" | "mksh" | "ash"
        )
    };
    let args = match unwrap_wrappers(words, cwd) {
        Some(Unwrapped::Exec { name, args, .. }) if name == "." || name == "source" => {
            return match args.first() {
                None => matches!(input, Input::Process(_)).then_some(true),
                Some(name) => stdin(name).then_some(true),
            };
        }
        Some(Unwrapped::Exec { name, args, .. }) if basename(&name) == "flash" => {
            let at = args.iter().position(is_shell)?;
            args[at + 1..].to_vec()
        }
        None => {
            let at = words.iter().position(is_shell)?;
            // `xargs` takes the input itself, and `command -v` runs nothing.
            let taken =
                |word: &String| matches!(basename(word), "xargs" | "parallel" | "-v" | "-V");
            if words[..at].iter().any(taken) {
                return None;
            }
            words[at + 1..].to_vec()
        }
        _ => return None,
    };
    reads_stdin(&args).then_some(false)
}

/// Whether a shell given `args` runs what comes on its input.
fn reads_stdin(args: &[String]) -> bool {
    // A file named as the script leaves the input as data.
    let stdin = |name: &str| matches!(name, "-" | "/dev/stdin" | "/proc/self/fd/0");
    let mut args = args.iter().map(String::as_str);
    while let Some(arg) = args.next() {
        match arg {
            "--version" | "--help" => return false,
            "--rcfile" | "--init-file" => drop(args.next()),
            "--" => return args.next().is_none_or(stdin),
            "-" => break,
            _ if arg.starts_with("--") => {}
            _ if arg.starts_with(['-', '+']) => {
                // `-n` only checks the syntax, and `-c` has its own line.
                if arg.starts_with('-') && arg.contains(['n', 'c']) {
                    return false;
                }
                if arg.starts_with('-') && arg.contains('s') {
                    break;
                }
                if arg.ends_with(['o', 'O']) {
                    args.next();
                }
            }
            _ => return stdin(arg),
        }
    }
    true
}

/// What `input` holds.
fn from(input: &Input, line: &[SimpleCommand], depth: usize) -> Fed {
    if depth > 4 {
        return Fed::Unread;
    }
    match input {
        Input::File(path) => Fed::Files(vec![path.clone()]),
        Input::Text(text) => spelt(text.clone()),
        Input::Heredoc => Fed::Nothing,
        Input::Pipe(at) => at
            .and_then(|at| line.get(at))
            .map_or(Fed::Unread, |command| output(command, line, depth + 1)),
        Input::Process(inner) => match tokenize(inner).commands.as_slice() {
            [command] => output(command, &[], depth + 1),
            _ => Fed::Unread,
        },
    }
}

/// What `command` prints, where that can be told without running it.
fn output(command: &SimpleCommand, line: &[SimpleCommand], depth: usize) -> Fed {
    let Some((program, args)) = command.words.split_first() else {
        return Fed::Unread;
    };
    if !command.subs.is_empty() {
        return Fed::Unread;
    }
    match basename(program) {
        "echo" => {
            let flags = |arg: &&String| matches!(arg.as_str(), "-n" | "-e" | "-E");
            let skip = args.iter().take_while(flags).count();
            unescaped(&args[skip..].join(" "))
        }
        "printf" => printed(args),
        "cat" => {
            let files: Vec<String> = args.iter().filter(|arg| *arg != "-").cloned().collect();
            if files.iter().any(|arg| arg.starts_with('-')) {
                Fed::Unread
            } else if !files.is_empty() {
                Fed::Files(files)
            } else {
                let input = command.input.as_ref();
                input.map_or(Fed::Unread, |input| from(input, line, depth))
            }
        }
        _ => Fed::Unread,
    }
}

/// `printf` with a plain format, or with one `%s` for each word.
fn printed(args: &[String]) -> Fed {
    let args = args.strip_prefix(&["--".to_string()]).unwrap_or(args);
    let Some((format, rest)) = args.split_first() else {
        return Fed::Unread;
    };
    match format.as_str() {
        "%s" => unescaped(&rest.concat()),
        "%s\\n" | "%s\n" => unescaped(&rest.join("\n")),
        _ if format.contains('%') || format.starts_with('-') => Fed::Unread,
        _ => unescaped(format),
    }
}

/// `text` with its line breaks made real. An escape that spells a character by
/// its number hides what runs.
fn unescaped(text: &str) -> Fed {
    let hidden = text.split('\\').skip(1).any(|after| {
        after.starts_with(['x', 'u', 'U', 'c']) || after.starts_with(|ch: char| ch.is_ascii_digit())
    });
    if hidden {
        return Fed::Unread;
    }
    spelt(text.replace("\\n", "\n").replace("\\t", "\t"))
}

/// Lines in which no whole command is held in a variable.
fn spelt(text: String) -> Fed {
    let held = |words: &Vec<String>| words.first().is_some_and(|word| word.starts_with('$'));
    if simple_words(&text).iter().any(held) {
        return Fed::Unread;
    }
    Fed::Lines(text)
}
