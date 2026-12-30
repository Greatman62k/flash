//! Decoded text handed to a shell.
//!
//! What `base64 -d` and its like print is in no file and on no line, so nobody
//! can read it before it runs. A line that gives it to a shell, or writes it to
//! a file and runs that, is refused. Decoding for any other use is left alone.

use std::path::{Path, PathBuf};

use super::fed::{self, Input};
use super::tokenize::tokenize;
use super::wrappers::expand;
use super::written::words;
use super::{Found, SimpleCommand, Unwrapped, basename, real_path, unwrap_wrappers};

const DEEPEST: usize = 6;

#[derive(Default)]
pub(in crate::guard::hook) struct Decoded {
    /// A shell is handed decoded text.
    run: bool,
    /// Files the line decodes into.
    files: Vec<PathBuf>,
}

/// The program `command` runs, by name, and what it is given.
fn program(command: &SimpleCommand, cwd: &Path) -> Option<(String, Vec<String>)> {
    let words = words(command);
    match unwrap_wrappers(words, cwd) {
        Some(Unwrapped::Exec { name, args, .. }) => Some((basename(&name).to_string(), args)),
        _ => {
            let (first, rest) = words.split_first()?;
            Some((basename(first).to_string(), rest.to_vec()))
        }
    }
}

/// Whether `command` prints or writes what it decodes.
fn decodes(command: &SimpleCommand, cwd: &Path, depth: usize) -> bool {
    let Some((name, args)) = program(command, cwd) else {
        return false;
    };
    // A short option among others, as in `-di`.
    let flag = |letters: &[char]| {
        args.iter()
            .any(|arg| arg.starts_with('-') && !arg.starts_with("--") && arg.contains(letters))
    };
    match name.as_str() {
        "base64" | "base32" | "basenc" => {
            flag(&['d', 'D']) || args.iter().any(|arg| arg == "--decode")
        }
        "xxd" => flag(&['r']),
        "uudecode" => true,
        "openssl" => args.iter().any(|arg| arg == "-d"),
        "echo" | "printf" => subs_decode(&command.subs, cwd, depth + 1),
        _ => false,
    }
}

/// Whether any `$(...)` of a command decodes.
fn subs_decode(subs: &[String], cwd: &Path, depth: usize) -> bool {
    depth < DEEPEST && subs.iter().any(|inner| text_decodes(inner, cwd, depth + 1))
}

fn text_decodes(text: &str, cwd: &Path, depth: usize) -> bool {
    depth < DEEPEST
        && tokenize(text).commands.iter().any(|command| {
            (command.outputs.is_empty() && decodes(command, cwd, depth))
                || subs_decode(&command.subs, cwd, depth)
        })
}

/// Whether what `line[at]` reads was decoded on the way.
fn fed_decoded(at: usize, line: &[SimpleCommand], cwd: &Path, depth: usize) -> bool {
    if depth >= DEEPEST {
        return false;
    }
    let command = &line[at];
    // A group, or `>(...)`: any decoder before it that keeps nothing.
    let grouped = || {
        line[..at]
            .iter()
            .any(|source| source.outputs.is_empty() && decodes(source, cwd, depth))
    };
    match &command.input {
        Some(Input::Pipe(Some(from))) => line.get(*from).is_some_and(|source| {
            if source.words.iter().all(|word| word == "}") {
                return grouped();
            }
            decodes(source, cwd, depth) || fed_decoded(*from, line, cwd, depth + 1)
        }),
        Some(Input::Pipe(None)) => grouped(),
        Some(Input::Process(inner)) => text_decodes(inner, cwd, depth),
        Some(Input::Text(_)) => subs_decode(&command.subs, cwd, depth),
        _ => false,
    }
}

/// Whether the script a shell or `eval` is given is nothing but a `$(...)`.
fn script_is_decoded(command: &SimpleCommand, cwd: &Path) -> bool {
    let script = match unwrap_wrappers(words(command), cwd) {
        Some(Unwrapped::Shell { command, .. } | Unwrapped::Eval { command }) => command,
        _ => return false,
    };
    let filled = |word: &str| word == "_" || word == "${_}";
    script.split_whitespace().all(filled) && subs_decode(&command.subs, cwd, 0)
}

/// Whether `line[at]` hands decoded text to a shell.
fn runs_decoded_input(at: usize, line: &[SimpleCommand], cwd: &Path) -> bool {
    let command = &line[at];
    if script_is_decoded(command, cwd) {
        return true;
    }
    let Some(input) = &command.input else {
        return false;
    };
    let words = words(command);
    let is_shell = |word: &String| matches!(basename(word), "bash" | "sh" | "zsh" | "dash" | "ksh");
    // `xargs sh -c` takes its script from the input.
    let by_xargs = words.iter().any(|word| basename(word) == "xargs")
        && words.iter().position(is_shell).is_some_and(|shell| {
            words
                .last()
                .is_some_and(|last| last.ends_with('c') && last.starts_with('-'))
                && shell < words.len() - 1
        });
    (by_xargs || fed::runs_input(words, cwd, input).is_some()) && fed_decoded(at, line, cwd, 0)
}

/// The files `command` names for what it decodes.
fn own_targets(command: &SimpleCommand, cwd: &Path) -> Vec<String> {
    let mut targets = command.outputs.clone();
    let Some((name, args)) = program(command, cwd) else {
        return targets;
    };
    targets.extend(
        args.windows(2)
            .filter(|pair| matches!(pair[0].as_str(), "-o" | "-out" | "--output"))
            .map(|pair| pair[1].clone()),
    );
    // `xxd -r IN OUT`.
    if name == "xxd" {
        let operands = args.iter().filter(|arg| !arg.starts_with('-'));
        targets.extend(operands.skip(1).cloned());
    }
    targets
}

/// The files that take what `line[at]` decodes, through the pipes after it.
fn targets(at: usize, line: &[SimpleCommand], cwd: &Path) -> Vec<String> {
    let mut found = own_targets(&line[at], cwd);
    let mut chain = vec![at];
    for (next, command) in line.iter().enumerate().skip(at + 1) {
        let follows =
            matches!(command.input, Some(Input::Pipe(Some(from))) if chain.contains(&from));
        if follows {
            chain.push(next);
            found.extend(command.outputs.iter().cloned());
            if let Some((name, args)) = program(command, cwd)
                && name == "tee"
            {
                found.extend(args.into_iter().filter(|arg| !arg.starts_with('-')));
            }
        }
        // The redirect of the group the decoder is in.
        if command.words.iter().all(|word| word == "}") {
            found.extend(command.outputs.iter().cloned());
        }
    }
    found
}

/// Note what `line[at]` does with decoded text.
pub(super) fn note(at: usize, line: &[SimpleCommand], cwd: &Path, out: &mut Found) {
    out.decoded.run |= runs_decoded_input(at, line, cwd);
    if decodes(&line[at], cwd, 0) {
        let files = targets(at, line, cwd)
            .into_iter()
            .filter_map(|word| Some(real_path(&expand(cwd, &word)?)));
        out.decoded.files.extend(files);
    }
}

/// Whether the line runs decoded text, directly or from a file it wrote.
pub(super) fn runs(found: &Found) -> bool {
    let named = |file: &PathBuf| {
        found.scripts.iter().any(|script| {
            expand(&script.cwd, &script.word).is_some_and(|path| real_path(&path) == *file)
        })
    };
    let picked = |file: &PathBuf| {
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        let makefile =
            matches!(name, "Makefile" | "makefile" | "GNUmakefile") || name.ends_with(".mk");
        (found.handed.make && makefile)
            || (found.handed.picks && found.handed.shell && name.ends_with(".sh"))
    };
    found.decoded.run
        || found
            .decoded
            .files
            .iter()
            .any(|file| named(file) || picked(file))
}
