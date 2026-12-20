//! Environment variables through which Git would start another program.
//!
//! A few of them are set on almost every developer machine (`EDITOR`, `PAGER`,
//! `GIT_ASKPASS` in VS Code terminals, Ubuntu's `LESSOPEN`), and treating those
//! as a risk for every command made every `git status` take a checkpoint. Each
//! variable is therefore filed under what it can start: a transport or
//! credential helper, an editor, a pager or a man viewer. It counts only for a
//! command that can reach that kind of program (see `reach`). Within the editor
//! and pager groups a value is ordinary when it is a well-known editor or
//! pager, written plainly, found by name or in a standard system directory,
//! with at most a few harmless flags. Anything else, such as a shell string, an
//! unknown program or a path in a user directory, keeps the command guarded.
//! `LESS` is filed with the pagers, because `less` runs a `+cmd` or `!cmd`
//! found there. Variables that replace Git's diff or exec path, or write trace
//! files, are never ordinary and count for every command.

use std::ffi::{OsStr, OsString};

use super::reach::Reach;

const REASON: &str = "external Git command from environment";
const TRACE_REASON: &str = "Git trace output file from environment";

/// Set by the user to name their own tool. Ordinary values are not a risk.
#[derive(Clone, Copy)]
enum Kind {
    Editor,
    Pager,
    LessPipe,
    LessOptions,
}

/// Replace what Git runs for its diff or its own helpers. Any command can reach
/// them, so they count for every command.
const ALWAYS_RISKY: &[&str] = &["GIT_EXTERNAL_DIFF", "GIT_EXEC_PATH"];

/// Replace what Git runs to talk to a remote or to ask for a password. Any
/// value counts, and only for a command that can reach a remote.
const TRANSPORT_RISKY: &[&str] = &[
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "GIT_PROXY_COMMAND",
];

const EDITOR_VARIABLES: &[&str] = &["GIT_EDITOR", "GIT_SEQUENCE_EDITOR", "EDITOR", "VISUAL"];

/// `LESS` is read by `less` on every start, and `less` runs a `+cmd` or `!cmd`
/// it finds there as readily as one on its command line. `BAT_PAGER` names the
/// pager that `bat` starts.
const PAGER_VARIABLES: &[(&str, Kind)] = &[
    ("GIT_PAGER", Kind::Pager),
    ("PAGER", Kind::Pager),
    ("BAT_PAGER", Kind::Pager),
    ("LESS", Kind::LessOptions),
    ("LESSOPEN", Kind::LessPipe),
    ("LESSCLOSE", Kind::LessPipe),
];

/// Replace the program that shows a manual page.
const MAN_VIEWER_VARIABLE: &str = "GIT_MAN_VIEWER";
const MAN_PAGER_VARIABLE: &str = "MANPAGER";
/// `man` pages through `less`, so `LESS` reaches a manual page too.
const MAN_LESS_VARIABLE: &str = "LESS";

/// Known trace variables, for callers that can look names up but not list them.
const TRACE_NAMES: &[&str] = &[
    "GIT_TRACE",
    "GIT_TRACE2",
    "GIT_TRACE2_EVENT",
    "GIT_TRACE2_PERF",
    "GIT_TRACE_PACKET",
    "GIT_TRACE_PERFORMANCE",
    "GIT_TRACE_SETUP",
    "GIT_TRACE_CURL",
];

const EDITORS: &[&str] = &[
    "vi",
    "vim",
    "nvim",
    "view",
    "nano",
    "pico",
    "micro",
    "emacs",
    "emacsclient",
    "hx",
    "kak",
    "code",
    "code-insiders",
    "codium",
    "cursor",
    "subl",
    "mate",
    "gedit",
    "kate",
    "true",
    ":",
];

const PAGERS: &[&str] = &[
    "less", "more", "most", "cat", "bat", "batcat", "delta", "true",
];

const LESSPIPES: &[&str] = &["lesspipe", "lesspipe.sh"];

const SYSTEM_DIRECTORIES: &[&str] = &[
    "/bin",
    "/usr/bin",
    "/usr/local/bin",
    "/opt/homebrew/bin",
    "/snap/bin",
];

const LONG_FLAGS: &[&str] = &["--wait", "--no-pager"];

/// `less` options that only change display or when it quits. Options that name
/// a file or a command (`-k`, `-o`, `-O`, `-t`, `-T`, `-p`, `-P`, `+cmd`) are
/// not in the set.
const LESS_LETTERS: &str = "FRXiIrqQnNSMmeEgGwWscxjz";

/// The letters in `LESS_LETTERS` that take a number (`-x4`, `-j5`).
const LESS_NUMBER_LETTERS: &str = "xjz";

const LESS_LONG_FLAGS: &[&str] = &[
    "--quit-if-one-screen",
    "--RAW-CONTROL-CHARS",
    "--raw-control-chars",
    "--no-init",
    "--ignore-case",
    "--IGNORE-CASE",
    "--chop-long-lines",
    "--squeeze-blank-lines",
    "--quiet",
    "--silent",
    "--LONG-PROMPT",
];

/// Short flags that only change display or buffering. Flags that take a
/// command or a script (`-c`, `-S`, `-s`, `-u`, `+cmd`) are not in the set.
const SHORT_FLAG_LETTERS: &str = "FRXirqQnN";

/// The risky variables found in an environment, filed by what they can start.
/// Each field holds the reason to report, or `None` when nothing in that group
/// is set to something risky.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct AmbientRisk {
    pub always: Option<&'static str>,
    pub transport: Option<&'static str>,
    pub editor: Option<&'static str>,
    pub pager: Option<&'static str>,
    pub man: Option<&'static str>,
}

impl AmbientRisk {
    /// The reason to guard a command that can reach what `reach` says it can.
    pub(super) fn applying_to(&self, reach: &Reach) -> Option<&'static str> {
        self.always
            .or(self.transport.filter(|_| reach.transport))
            .or(self.editor.filter(|_| reach.editor))
            .or(self.pager.filter(|_| reach.pager))
            .or(self.man.filter(|_| reach.man))
    }
}

/// Risky variables among those a caller can look up by name.
pub(super) fn risk_from_lookup<F>(env: &F) -> AmbientRisk
where
    F: Fn(&str) -> Option<OsString>,
{
    let set = |name: &str| env(name).filter(|value| !value.is_empty());
    let risky = |ordinary: bool| (!ordinary).then_some(REASON);
    let any_set = |names: &[&str]| names.iter().any(|name| set(name).is_some());
    let unordinary =
        |name: &str, kind: Kind| set(name).is_some_and(|value| !is_ordinary(&value, kind));
    AmbientRisk {
        always: any_set(ALWAYS_RISKY).then_some(REASON).or_else(|| {
            trace_risk(
                TRACE_NAMES
                    .iter()
                    .filter_map(|name| Some((*name, env(name)?))),
            )
        }),
        transport: any_set(TRANSPORT_RISKY).then_some(REASON),
        editor: risky(
            !EDITOR_VARIABLES
                .iter()
                .any(|name| unordinary(name, Kind::Editor)),
        ),
        pager: risky(
            !PAGER_VARIABLES
                .iter()
                .any(|(name, kind)| unordinary(name, *kind)),
        ),
        man: (set(MAN_VIEWER_VARIABLE).is_some()
            || unordinary(MAN_PAGER_VARIABLE, Kind::Pager)
            || unordinary(MAN_LESS_VARIABLE, Kind::LessOptions))
        .then_some(REASON),
    }
}

/// The same check on the real process environment, which can list every
/// `GIT_TRACE*` name and so catches ones Git adds later.
pub(super) fn risk_from_process() -> AmbientRisk {
    let mut risk = risk_from_lookup(&|name| std::env::var_os(name));
    risk.always = risk.always.or_else(|| {
        trace_risk(std::env::vars_os().filter_map(|(name, value)| {
            let name = name.into_string().ok()?;
            name.starts_with("GIT_TRACE").then_some((name, value))
        }))
    });
    risk
}

/// Whether a configured editor command is a plain, well-known editor.
pub(super) fn is_ordinary_editor(value: &OsStr) -> bool {
    is_ordinary(value, Kind::Editor)
}

/// Whether a configured pager command is a plain, well-known pager.
pub(super) fn is_ordinary_pager(value: &OsStr) -> bool {
    is_ordinary(value, Kind::Pager)
}

/// A trace variable is harmless when it only turns tracing on or off.
fn trace_risk<N: AsRef<str>>(vars: impl Iterator<Item = (N, OsString)>) -> Option<&'static str> {
    vars.into_iter()
        .any(|(_, value)| !matches!(value.to_string_lossy().trim(), "" | "0" | "1" | "2"))
        .then_some(TRACE_REASON)
}

fn is_ordinary(value: &OsStr, kind: Kind) -> bool {
    let Some(text) = value.to_str() else {
        return false;
    };
    let allowed = |character: char| {
        character.is_ascii_alphanumeric()
            || matches!(character, ' ' | '/' | '.' | '_' | '-' | ':')
            || matches!(kind, Kind::LessPipe) && matches!(character, '|' | '%')
    };
    if !text.chars().all(allowed) {
        return false;
    }
    match kind {
        Kind::Editor => program_and_flags(text, EDITORS),
        Kind::Pager => program_and_flags(text, PAGERS),
        Kind::LessPipe => is_lesspipe(text),
        Kind::LessOptions => is_less_options(text),
    }
}

fn program_and_flags(text: &str, programs: &[&str]) -> bool {
    let mut words = text.split(' ').filter(|word| !word.is_empty());
    match words.next() {
        Some(program) => is_listed_program(program, programs) && words.all(is_harmless_flag),
        None => true,
    }
}

/// `less` or `/usr/bin/less`, never `/tmp/less` or `../less`.
fn is_listed_program(program: &str, programs: &[&str]) -> bool {
    match program.rsplit_once('/') {
        None => programs.contains(&program),
        Some((directory, name)) => {
            SYSTEM_DIRECTORIES.contains(&directory) && programs.contains(&name)
        }
    }
}

fn is_harmless_flag(word: &str) -> bool {
    if LONG_FLAGS.contains(&word) {
        return true;
    }
    word.strip_prefix('-').is_some_and(|letters| {
        !letters.is_empty()
            && letters
                .chars()
                .all(|letter| SHORT_FLAG_LETTERS.contains(letter))
    })
}

/// `FRX`, `-R` or `-FRX -i`: only display options. Git itself sets `LESS=FRX`,
/// and `less` accepts the first option in the variable without its dash.
fn is_less_options(text: &str) -> bool {
    text.split(' ')
        .filter(|word| !word.is_empty())
        .enumerate()
        .all(|(index, word)| {
            if word.starts_with("--") {
                return LESS_LONG_FLAGS.contains(&word);
            }
            match word.strip_prefix('-') {
                Some(letters) => is_less_cluster(letters),
                None => index == 0 && is_less_cluster(word),
            }
        })
}

/// One or more option letters, with digits only straight after a letter that
/// takes a number.
fn is_less_cluster(letters: &str) -> bool {
    let mut takes_number = false;
    !letters.is_empty()
        && letters.chars().all(|letter| {
            if letter.is_ascii_digit() {
                return takes_number;
            }
            takes_number = LESS_NUMBER_LETTERS.contains(letter);
            LESS_LETTERS.contains(letter)
        })
}

/// `| /usr/bin/lesspipe %s` and `/usr/bin/lesspipe %s %s`, as written by
/// `eval "$(lesspipe)"` in Debian and Ubuntu shell startup files.
fn is_lesspipe(text: &str) -> bool {
    let rest = text.trim_start_matches(['|', ' ']);
    let mut words = rest.split(' ').filter(|word| !word.is_empty());
    match words.next() {
        Some(program) => is_listed_program(program, LESSPIPES) && words.all(|word| word == "%s"),
        None => false,
    }
}

#[cfg(test)]
#[path = "ambient_tests.rs"]
mod tests;
