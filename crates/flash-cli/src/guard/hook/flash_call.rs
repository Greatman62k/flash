//! Whether a `flash` call on a line weakens protection.
//!
//! The word that says what `flash` does may be built while the line runs. Such
//! a word cannot be read, so the call is refused rather than trusted.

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

/// `word` with a whole `$NAME` or `${NAME}` replaced by what the line set.
fn filled<'a>(values: &'a Values, word: &'a str) -> &'a str {
    let Some(name) = word.strip_prefix('$') else {
        return word;
    };
    let name = name
        .strip_prefix('{')
        .and_then(|rest| rest.strip_suffix('}'))
        .unwrap_or(name);
    values
        .iter()
        .rev()
        .find(|(set, _)| set == name)
        .map_or(word, |(_, value)| value.as_str())
}

/// `words` with a program held in a variable read for what it is, split as the
/// shell splits it.
pub(super) fn program_words(values: &Values, words: &[String]) -> Vec<String> {
    let Some((first, rest)) = words.split_first() else {
        return Vec::new();
    };
    let held = filled(values, first);
    if held == first || held.trim().is_empty() {
        return words.to_vec();
    }
    let mut line: Vec<String> = held.split_whitespace().map(ToOwned::to_owned).collect();
    line.extend_from_slice(rest);
    line
}

/// Whether the shell still has to work `word` out.
fn unread(word: &str) -> bool {
    word.contains(['$', '`'])
}

/// Whether `flash` given `args` may weaken protection. `fed`: this call takes
/// words from another program, through `xargs` or a substitution.
pub(super) fn weakens(values: &Values, args: &[String], fed: bool) -> bool {
    let mut words = args
        .iter()
        .map(|arg| filled(values, arg))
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
