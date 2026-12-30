//! Text a line puts into files and may then run.
//!
//! Such a script is not on disk when the hook runs, but `echo` and `printf`
//! spell it out on the line. It is read for the files it names, so they are
//! saved first. This never refuses anything, and reading too much only saves
//! more.

use std::path::{Path, PathBuf};

use super::fed::Input;
use super::{Found, SimpleCommand, basename, is_assignment};

/// The most pieces of text read for one line, and folders they are read from.
const MOST: usize = 32;
const FOLDERS: usize = 4;

/// What a line writes and what it could run it with.
#[derive(Default)]
pub(in crate::guard::hook) struct Handed {
    printed: Vec<String>,
    writes: bool,
    /// A program on the line can run a file.
    runs: bool,
    /// A program on the line picks a file by a name it is not given directly.
    pub(super) picks: bool,
    pub(super) shell: bool,
    pub(super) make: bool,
}

/// Words that open a command without being its program.
const KEYWORDS: &[&str] = &[
    "{", "!", "if", "then", "else", "elif", "while", "until", "do", "time",
];

/// The program of `command` and what follows it.
pub(super) fn words(command: &SimpleCommand) -> &[String] {
    let start = command
        .words
        .iter()
        .take_while(|word| is_assignment(word) || KEYWORDS.contains(&word.as_str()))
        .count();
    &command.words[start..]
}

/// Note what `line[at]` writes and can run.
pub(super) fn note(at: usize, line: &[SimpleCommand], out: &mut Found) {
    let command = &line[at];
    let words = words(command);
    for word in &command.words {
        let handed = &mut out.handed;
        match basename(word) {
            "bash" | "sh" | "zsh" | "dash" | "ksh" | "mksh" | "ash" => handed.shell = true,
            "make" | "gmake" => handed.make = true,
            "xargs" | "parallel" | "-exec" | "-execdir" | "-ok" | "-okdir" => handed.picks = true,
            "." | "source" | "eval" => handed.runs = true,
            _ => {}
        }
    }
    let program = words.first().map_or("", |word| basename(word));
    out.handed.writes |= !command.outputs.is_empty() || program == "tee";
    if !kept(at, line) || out.handed.printed.len() >= MOST {
        return;
    }
    let text = match (program, &command.input) {
        ("echo" | "printf", _) => printed(program, &words[1..]),
        ("cat" | "tee", Some(Input::Text(text))) => Some(text.clone()),
        _ => None,
    };
    out.handed.printed.extend(text);
}

/// Whether what `line[at]` prints may end up in a file.
fn kept(at: usize, line: &[SimpleCommand]) -> bool {
    let piped =
        |other: &SimpleCommand| matches!(other.input, Some(Input::Pipe(Some(from))) if from == at);
    // The redirect of a `{ ...; }` or `( ... )` group stands alone.
    let group = |other: &SimpleCommand| {
        !other.outputs.is_empty() && other.words.iter().all(|word| word == "}")
    };
    !line[at].outputs.is_empty() || line.iter().any(|other| piped(other) || group(other))
}

/// What `echo` or `printf` prints, as near as can be told.
fn printed(program: &str, args: &[String]) -> Option<String> {
    let text = if program == "echo" {
        let flags = |arg: &&String| matches!(arg.as_str(), "-n" | "-e" | "-E");
        let skip = args.iter().take_while(flags).count();
        args[skip..].join(" ")
    } else {
        let args = args.strip_prefix(&["--".to_string()]).unwrap_or(args);
        let (format, rest) = args.split_first()?;
        filled(format, rest)
    };
    Some(text.replace("\\n", "\n").replace("\\t", "\t"))
}

/// `format` with each `%s` filled in, used again until the words run out.
fn filled(format: &str, words: &[String]) -> String {
    let pieces: Vec<&str> = format.split("%s").collect();
    if pieces.len() == 1 {
        return format.to_string();
    }
    let mut words = words.iter();
    let mut text = String::new();
    loop {
        for (at, piece) in pieces.iter().enumerate() {
            text.push_str(piece);
            if at + 1 < pieces.len() {
                text.push_str(words.next().map_or("", String::as_str));
            }
        }
        if words.len() == 0 {
            return text;
        }
    }
}

/// The text `found` writes and may run, with each folder it could run in.
pub(super) fn lines(found: &Found) -> Vec<(String, PathBuf)> {
    let handed = &found.handed;
    let runs = handed.runs || handed.shell || handed.make || handed.picks;
    if !handed.writes || !runs && found.scripts.is_empty() {
        return Vec::new();
    }
    let mut texts = handed.printed.clone();
    // Together too: a `cd` in one line of a script holds for the next.
    if texts.len() > 1 {
        texts.push(texts.join("\n"));
    }
    let folders: Vec<&Path> = found
        .dirs
        .iter()
        .take(FOLDERS)
        .map(PathBuf::as_path)
        .collect();
    texts
        .iter()
        .flat_map(|text| folders.iter().map(|dir| (text.clone(), dir.to_path_buf())))
        .collect()
}
