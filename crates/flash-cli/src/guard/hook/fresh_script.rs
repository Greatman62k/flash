//! A line that runs shell commands the hook cannot read: a script the same
//! line writes, or input it does not spell out.
//!
//! The hook reads a line before it runs, so such commands are not there yet.
//! The line runs with a warning: what these commands change outside the saved
//! projects may have no snapshot.

use std::path::{Path, PathBuf};

use super::parse::{self, Run};
use super::patch::real_path;

/// What to warn about, if `command` runs commands the hook cannot read.
pub(crate) fn unread_commands(command: &str, cwd: &Path) -> Option<&'static str> {
    let found = parse::scan(command, cwd);
    if found.unread_input && parse::scan(&without_text(command), cwd).unread_input {
        return Some(
            "Flash cannot read what this line hands to a shell, so what those commands change outside the saved projects may have no snapshot. To have them read, save them to a file, then run `sh FILE` in a separate command.",
        );
    }
    (runs_what_it_writes(&found) || runs_what_a_program_makes(&found)).then_some(
        "Flash may not have read all of a script this line writes before running it, so what it changes outside the saved projects may have no snapshot. To have it read, write it in one command, then run it in a separate command.",
    )
}

/// `command` without the heredocs no shell reads. Their lines are a file's or
/// a message's text, though they are otherwise read as commands.
pub(super) fn without_text(command: &str) -> String {
    let mut lines = command.split('\n');
    let mut kept = Vec::new();
    while let Some(line) = lines.next() {
        kept.push(line);
        let shell = line
            .split(|ch: char| ch.is_whitespace() || "|;&()<".contains(ch))
            .any(|word| {
                matches!(
                    word.rsplit('/').next().unwrap_or(word),
                    "bash" | "sh" | "zsh" | "dash" | "ksh" | "mksh" | "ash" | "source" | "."
                )
            });
        let Some(end) = heredoc_end(line).filter(|_| !shell) else {
            continue;
        };
        let rest = lines.clone().position(|body| body.trim() == end);
        // A `<<` with no closing line is not a heredoc.
        if let Some(at) = rest {
            lines.nth(at);
        }
    }
    kept.join("\n")
}

/// The word that closes the heredoc `line` opens, if it opens one.
fn heredoc_end(line: &str) -> Option<&str> {
    let (_, after) = line.match_indices("<<").find_map(|(at, _)| {
        let after = &line[at + 2..];
        let string = after.starts_with('<') || line[..at].ends_with('<');
        (!string).then_some((at, after))
    })?;
    let word = after
        .trim_start_matches('-')
        .trim_start()
        .trim_start_matches(['\'', '"', '\\']);
    let end = word
        .find(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '-'))
        .unwrap_or(word.len());
    let word = &word[..end];
    word.starts_with(|ch: char| ch.is_alphabetic() || ch == '_')
        .then_some(word)
}

/// Whether the line runs a shell script that it also writes.
fn runs_what_it_writes(found: &parse::Found) -> bool {
    if found.scripts.is_empty() {
        return false;
    }
    let written: Vec<Written> = found.runs.iter().flat_map(written_by).collect();
    found.scripts.iter().any(|script| {
        let Some(path) = place(&script.cwd, &script.word) else {
            return false;
        };
        // Run by its path, a copied or downloaded file may well be a binary.
        let shell = !script.by_name || script.word.ends_with(".sh");
        written
            .iter()
            .any(|file| file.path == path && (file.text || shell))
    })
}

/// Programs that make no script, so that one missing after only these is
/// just missing: `[ -f .env ] && . .env`.
const MAKES_NOTHING: &[&str] = &[
    "=", "?", "cd", "pushd", "popd", "[", "[[", "test", "echo", "printf", "true", "set", "chmod",
    "ls", "if", "then", "cat",
];

/// Whether the line runs a shell script that a program before it may make:
/// one that is not there yet, or one that program code on the line names.
fn runs_what_a_program_makes(found: &parse::Found) -> bool {
    found.scripts.iter().any(|script| {
        let word = script.word.as_str();
        // Run by its path, a new file may well be a binary. A pattern or a
        // variable names no one file to look for.
        if script.by_name && !word.ends_with(".sh") || word.contains(['*', '?', '$']) {
            return false;
        }
        let Some(path) = place(&script.cwd, word) else {
            return false;
        };
        let before = &found.runs[..script.after.min(found.runs.len())];
        if !path.exists() {
            return before
                .iter()
                .any(|run| !MAKES_NOTHING.contains(&run.program.as_str()));
        }
        let name = path.file_name().and_then(|name| name.to_str());
        name.is_some_and(|name| before.iter().any(|run| code_names(run, name)))
    })
}

/// Whether `run` is given program code that names the file `name`.
fn code_names(run: &Run, name: &str) -> bool {
    let language = ["python", "node", "ruby", "perl", "php"]
        .iter()
        .any(|one| run.program.starts_with(one));
    language
        && run
            .args
            .windows(2)
            .any(|pair| matches!(pair[0].as_str(), "-c" | "-e" | "-r") && pair[1].contains(name))
}

struct Written {
    path: PathBuf,
    /// The line writes its contents as text, by a redirect or `tee`.
    text: bool,
}

fn place(cwd: &Path, word: &str) -> Option<PathBuf> {
    Some(real_path(&parse::expand(cwd, word)?))
}

/// The files `run` creates or changes, for the usual ways of making a script.
fn written_by(run: &Run) -> Vec<Written> {
    let args = || run.args.iter().map(String::as_str);
    let operands = || args().filter(|arg| !arg.starts_with('-'));
    let after = |flags: &[&str]| -> Vec<&str> {
        run.args
            .windows(2)
            .filter(|pair| flags.contains(&pair[0].as_str()))
            .map(|pair| pair[1].as_str())
            .collect()
    };
    let remote_name = |url: &str| url.rsplit('/').next().unwrap_or(url).to_string();
    let mut text: Vec<String> = run.outputs.clone();
    let mut words: Vec<String> = Vec::new();
    match run.program.as_str() {
        "tee" => text.extend(operands().map(ToOwned::to_owned)),
        "cp" | "mv" | "ln" | "install" => {
            let names: Vec<&str> = operands().collect();
            if let Some((to, from)) = names.split_last() {
                words.push((*to).to_string());
                words.extend(from.iter().map(|one| format!("{to}/{}", remote_name(one))));
            }
        }
        "curl" | "wget" => {
            words.extend(
                after(&["-o", "--output", "-O", "--output-document"])
                    .into_iter()
                    .map(ToOwned::to_owned),
            );
            words.extend(
                operands()
                    .filter(|arg| arg.contains("://"))
                    .map(remote_name),
            );
        }
        "dd" => words.extend(args().filter_map(|arg| arg.strip_prefix("of=").map(Into::into))),
        "sed" if args().any(|arg| arg.starts_with("-i") || arg.starts_with("--in-place")) => {
            words.extend(operands().map(ToOwned::to_owned));
        }
        _ => {}
    }
    let text = text.iter().map(|word| (word, true));
    text.chain(words.iter().map(|word| (word, false)))
        .filter_map(|(word, text)| {
            let path = place(&run.cwd, word)?;
            Some(Written { path, text })
        })
        .collect()
}
