//! Whether a `flash` call on a line weakens protection.
//!
//! The word that says what `flash` does may be built while the line runs. Such
//! a word cannot be read, so the call is refused rather than trusted.

use std::borrow::Cow;

use super::{basename, is_assignment};

/// `NAME=value` pairs set earlier on the line, in order.
pub(super) type Values = Vec<(String, String)>;

/// Keep the values the words of one command set.
pub(super) fn remember(values: &mut Values, words: &[String]) {
    for word in words.iter().filter(|word| is_assignment(word)) {
        if let Some((name, value)) = word.split_once('=') {
            values.push((name.to_string(), value.to_string()));
        }
    }
}

/// Ways a line asks the shell where `flash` is.
const LOOKUPS: &[&str] = &[
    "which flash",
    "command -v flash",
    "type -p flash",
    "type -P flash",
];

/// `line` with a substitution that only looks `flash` up read as `flash`.
pub(super) fn named_lookups(line: &str) -> Cow<'_, str> {
    let mut line = Cow::Borrowed(line);
    for lookup in LOOKUPS {
        for written in [format!("$({lookup})"), format!("`{lookup}`")] {
            if line.contains(&written) {
                line = Cow::Owned(line.replace(&written, "flash"));
            }
        }
    }
    line
}

/// `word` with each `$NAME` and `${NAME}` the line set replaced by its value,
/// and `${NAME:-other}` by `other` when it did not. Anything else stays as is.
fn filled(values: &Values, word: &str) -> String {
    let mut out = String::new();
    let mut rest = word;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let (name, fallback, used) = reference(after);
        let set = values.iter().rev().find(|(set, _)| set == name);
        match set.map(|(_, value)| value.as_str()).or(fallback) {
            Some(value) if !name.is_empty() => out.push_str(value),
            _ => out.push_str(&rest[at..=at + used]),
        }
        rest = &after[used..];
    }
    out.push_str(rest);
    out
}

/// The name after a `$`, its fallback, and how many bytes they take.
fn reference(after: &str) -> (&str, Option<&str>, usize) {
    if let Some(body) = after.strip_prefix('{')
        && let Some(end) = body.find('}')
    {
        let inner = &body[..end];
        return match inner.split_once(":-") {
            Some((name, fallback)) => (name, Some(fallback), end + 2),
            None => (inner, None, end + 2),
        };
    }
    let length = after
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(after.len());
    (&after[..length], None, length)
}

/// `words` with a program held in a variable read for what it is, split as the
/// shell splits it.
pub(super) fn program_words(values: &Values, words: &[String]) -> Vec<String> {
    let Some((first, rest)) = words.split_first() else {
        return Vec::new();
    };
    let held = filled(values, first);
    if held == *first || held.trim().is_empty() {
        return words.to_vec();
    }
    let mut line: Vec<String> = held.split_whitespace().map(ToOwned::to_owned).collect();
    line.extend_from_slice(rest);
    line
}

/// The commands `find` runs through `-exec` and its relatives.
pub(super) fn found_runs(args: &[String]) -> Vec<Vec<String>> {
    let mut runs = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if !matches!(arg.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir") {
            continue;
        }
        let mut words: Vec<String> = Vec::new();
        for word in args.by_ref() {
            // `+` ends the command only after `{}`.
            if word == ";" || (word == "+" && words.last().is_some_and(|last| last == "{}")) {
                break;
            }
            words.push(word.clone());
        }
        runs.push(words);
    }
    runs
}

/// Whether the shell still has to work `word` out.
fn unread(word: &str) -> bool {
    word.contains(['$', '`'])
}

/// Whether `flash` given `args` may weaken protection. `fed`: this call takes
/// words from another program, through `xargs` or a substitution.
pub(super) fn weakens(values: &Values, args: &[String], fed: bool) -> bool {
    let read: Vec<String> = args.iter().map(|arg| filled(values, arg)).collect();
    let mut words = read
        .iter()
        .map(String::as_str)
        .filter(|arg| !arg.starts_with('-') || *arg == "--remove");
    let Some(command) = words.next() else {
        return fed;
    };
    match basename(command) {
        _ if unread(command) => true,
        "off" | "allow-once" | "uninstall" => true,
        // Showing the limit is harmless; a small one stops every command.
        "limit" => fed || words.next().is_some(),
        // A substitution is written `_` and `xargs -I` uses `{}`; no command
        // holds either.
        _ => fed && (command.contains('_') || command.contains("{}")),
    }
}

/// Whether a program the line does not spell out is asked to weaken
/// protection. `substituted`: the command holds a substitution, written `_`.
pub(super) fn unnamed_weakens(
    values: &Values,
    program: &str,
    args: &[String],
    substituted: bool,
) -> bool {
    (unread(program) || program.contains("{}") || (substituted && program == "_"))
        && args
            .iter()
            .map(|arg| filled(values, arg))
            .find(|arg| !arg.starts_with('-'))
            .is_some_and(|arg| matches!(arg.as_str(), "off" | "allow-once" | "uninstall"))
}

/// Whether `words` hand a line to a shell through `flash run`. What follows the
/// shell is its own arguments, so `flash run` there does not count.
pub(super) fn starts_shell_by_flash_run(words: &[String]) -> bool {
    words
        .iter()
        .take_while(|word| {
            !matches!(
                basename(word),
                "bash" | "sh" | "zsh" | "dash" | "ksh" | "mksh" | "ash"
            )
        })
        .collect::<Vec<_>>()
        .windows(2)
        .any(|pair| basename(pair[0]) == "flash" && pair[1] == "run")
}

/// Whether the command finds `git` on the path: no full path, and nothing such
/// as `sudo`, `env` or `command -p` in front that could look elsewhere.
pub(super) fn runs_plain_git(words: &[String]) -> bool {
    words
        .iter()
        .find(|word| {
            !is_assignment(word)
                && !matches!(
                    word.as_str(),
                    "!" | "if" | "then" | "else" | "elif" | "while" | "until" | "do" | "{"
                )
        })
        .is_some_and(|word| word == "git")
}
