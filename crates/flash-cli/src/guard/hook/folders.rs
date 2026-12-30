//! The folder a line's shell is in: `cd`, `pushd`, `popd`, and the values the
//! line sets, so that `cd "$D"` goes where the shell would.
//!
//! Only what the line spells out is filled in. A folder that depends on
//! anything else is unknown, which is said if something is then removed.

use std::collections::HashMap;
use std::path::PathBuf;

use super::wrappers::{basename, is_assignment, resolve_dir};
use super::{SimpleCommand, expand};

/// Words the shell allows in front of a command.
const LEADING: &[&str] = &[
    "!", "{", "if", "then", "else", "elif", "while", "until", "do", "builtin", "command",
];
const DECLARES: &[&str] = &["export", "declare", "typeset", "local", "readonly"];

#[derive(Clone)]
struct Value {
    /// `None`: set to something the text does not tell.
    text: Option<String>,
    /// A shell started from this one sees it.
    exported: bool,
}

#[derive(Clone)]
pub(super) struct Folders {
    pub(super) cwd: PathBuf,
    /// A `cd` went somewhere unknown, so `cwd` may be wrong.
    pub(super) unknown: bool,
    stack: Vec<(PathBuf, bool)>,
    values: HashMap<String, Value>,
}

impl Folders {
    pub(super) fn new(cwd: PathBuf) -> Self {
        Self {
            cwd,
            unknown: false,
            stack: Vec::new(),
            values: HashMap::new(),
        }
    }

    /// What a shell started here begins with. `before` are the values set in
    /// front of the program that starts it.
    pub(super) fn child(&self, cwd: PathBuf, before: &[String]) -> Self {
        let mut child = Self::new(cwd);
        child.unknown = self.unknown;
        child.values.clone_from(&self.values);
        child.values.retain(|_, value| value.exported);
        for word in before {
            child.set(word, true, false);
        }
        child
    }

    /// Keep what `command` sets, and follow it if it changes folder. `start` is
    /// where its program is. Returns whether it did change folder.
    pub(super) fn follow(&mut self, command: &SimpleCommand, start: usize) -> Result<bool, ()> {
        let skipped = command.words[start..]
            .iter()
            .take_while(|word| LEADING.contains(&word.as_str()))
            .count();
        let words = &command.words[start + skipped..];
        let filled = !command.subs.is_empty();
        let Some((first, rest)) = words.split_first() else {
            for word in &command.words[..start] {
                self.set(word, false, filled);
            }
            return Ok(false);
        };
        match basename(first) {
            "cd" => self.change(command, words),
            "pushd" => {
                self.stack.push((self.cwd.clone(), self.unknown));
                self.change(command, words)
            }
            "popd" => {
                if let Some((cwd, unknown)) = self.stack.pop() {
                    (self.cwd, self.unknown) = (cwd, unknown);
                }
                Ok(true)
            }
            name => {
                self.note(name, rest, filled);
                Ok(false)
            }
        }
    }

    /// The values a command that is not a `cd` sets.
    fn note(&mut self, program: &str, args: &[String], filled: bool) {
        let names = args.iter().filter(|arg| !arg.starts_with('-'));
        if DECLARES.contains(&program) {
            let export = program == "export"
                || args
                    .iter()
                    .any(|arg| arg.starts_with('-') && arg.contains('x'));
            for word in names {
                if is_assignment(word) {
                    self.set(word, export, filled);
                } else if let Some(value) = self.values.get_mut(word) {
                    value.exported |= export;
                }
            }
        } else if matches!(
            program,
            "read" | "mapfile" | "readarray" | "unset" | "getopts"
        ) {
            for name in names {
                self.forget(name);
            }
        } else if matches!(program, "for" | "select")
            && let Some(name) = args.first()
        {
            self.forget(name);
        }
    }

    fn forget(&mut self, name: &str) {
        let exported = self.values.get(name).is_some_and(|value| value.exported);
        let value = Value {
            text: None,
            exported,
        };
        self.values.insert(name.to_string(), value);
    }

    /// Keep `NAME=value`. `filled`: a command fills part of the line in.
    fn set(&mut self, word: &str, export: bool, filled: bool) {
        if !is_assignment(word) {
            return;
        }
        let Some((name, value)) = word.split_once('=') else {
            return;
        };
        let added = name.ends_with('+');
        let name = name.trim_end_matches('+');
        let mut text = self.fill(value);
        // `~` and `$PWD` mean what they do where the value is set.
        if ["~", "$HOME", "${HOME}", "$PWD", "${PWD}"]
            .iter()
            .any(|start| text.starts_with(start))
            && let Some(path) = expand(&self.cwd, &text)
            && let Some(path) = path.to_str()
        {
            text = path.to_string();
        }
        // A substitution is written `_`, so a value holding one is not known.
        let known = !(added || (filled && value.contains('_')));
        let exported = export || self.values.get(name).is_some_and(|value| value.exported);
        let value = Value {
            text: known.then_some(text),
            exported,
        };
        self.values.insert(name.to_string(), value);
    }

    /// `word` with each `$NAME` and `${NAME}` the line set filled in.
    fn fill(&self, word: &str) -> String {
        let mut out = String::new();
        let mut rest = word;
        while let Some((before, after)) = rest.split_once('$') {
            out.push_str(before);
            let (name, tail) = variable(after);
            match (self.values.get(name), tail) {
                (
                    Some(Value {
                        text: Some(text), ..
                    }),
                    Some(tail),
                ) => {
                    out.push_str(text);
                    rest = tail;
                }
                _ => {
                    out.push('$');
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        out
    }

    /// `word` as the shell would most likely see it, if that differs: values
    /// the line set first, then those it inherits. A hook starts with the same
    /// environment as the agent's command.
    pub(super) fn as_run(&self, word: &str) -> Option<String> {
        let filled = self.fill(word);
        let mut out = String::new();
        let mut rest = filled.as_str();
        while let Some((before, after)) = rest.split_once('$') {
            out.push_str(before);
            let (name, tail) = variable(after);
            match tail.and_then(|tail| Some((self.inherited(name)?, tail))) {
                Some((value, tail)) => {
                    out.push_str(&value);
                    rest = tail;
                }
                None => {
                    out.push('$');
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        (out != word).then_some(out)
    }

    /// As `as_run`, but only when an inherited value is what made it differ.
    pub(super) fn as_inherited(&self, word: &str) -> Option<String> {
        self.as_run(word).filter(|run| *run != self.fill(word))
    }

    /// An inherited value that names one path. A name the line sets is left to
    /// the line, and `HOME` and `PWD` are filled in where paths are read.
    fn inherited(&self, name: &str) -> Option<String> {
        if self.values.contains_key(name) || matches!(name, "" | "HOME" | "PWD") {
            return None;
        }
        std::env::var(name)
            .ok()
            .filter(|value| !value.is_empty() && !value.contains([':', '\n']))
    }

    /// Follow `cd` or `pushd`. `Err` when where it goes cannot be told.
    fn change(&mut self, command: &SimpleCommand, words: &[String]) -> Result<bool, ()> {
        let at = if words.get(1).is_some_and(|word| word == "--") {
            2
        } else {
            1
        };
        let target = match words.get(at).map(String::as_str) {
            Some("-") => return Ok(true),
            Some(target) => self.fill(target),
            None => "~".to_string(),
        };
        // Only a full path says where the shell is after an unknown folder.
        let full = ["/", "~", "$HOME", "${HOME}"]
            .iter()
            .any(|start| target.starts_with(start));
        if let Some(path) = resolve_dir(&self.cwd, &target) {
            self.cwd = path;
            self.unknown &= !full;
        } else if unspelt(command, &target) {
            self.unknown = true;
            return Err(());
        }
        Ok(true)
    }
}

/// The name after a `$`, and what follows it; nothing for an unclosed brace.
fn variable(after: &str) -> (&str, Option<&str>) {
    let braced = after.strip_prefix('{');
    let name_in = braced.unwrap_or(after);
    let end = name_in
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .unwrap_or(name_in.len());
    let (name, tail) = name_in.split_at(end);
    let tail = if braced.is_some() {
        tail.strip_prefix('}')
    } else {
        Some(tail)
    };
    (name, tail)
}

/// Whether the shell fills in `target`, so its folder cannot be told from here.
/// A folder that is merely not there yet is not one of these.
fn unspelt(command: &SimpleCommand, target: &str) -> bool {
    target.is_empty() || !command.subs.is_empty() || target.contains(['$', '`', '*', '?'])
}

/// Whether running `program` on `args` removes or overwrites something named
/// from the folder it runs in.
pub(super) fn removes_here(program: &str, args: &[String]) -> bool {
    let takes = removes(program) || (program == "find" && args.iter().any(|arg| arg == "-delete"));
    takes
        && args.iter().any(|arg| {
            !["-", "/", "~", "$HOME", "${HOME}"]
                .iter()
                .any(|start| arg.starts_with(start))
        })
}

pub(in super::super) fn removes(program: &str) -> bool {
    matches!(
        program,
        "rm" | "rmdir" | "mv" | "truncate" | "shred" | "rsync" | "dd"
    )
}
