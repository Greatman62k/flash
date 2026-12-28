//! Paths a shell line names, so that one reaching into another project saves it.
//!
//! This reads the line's text. A path held in a variable set elsewhere, or
//! written inside a script file, is not seen.

use std::path::{Component, Path, PathBuf};

use super::SimpleCommand;
use super::wrappers::{expand, is_assignment};

struct Mention {
    cwd: PathBuf,
    word: String,
    /// The command naming it only reads.
    reads: bool,
}

/// What a line's commands name.
#[derive(Default)]
pub(in super::super) struct Mentions {
    words: Vec<Mention>,
    /// Some command takes its targets from elsewhere on the line, so what a
    /// reader names may be what gets changed.
    pub(in super::super) fed: bool,
    /// Part of the line is not understood (a here-document, say), so any word
    /// of it may be a target.
    pub(in super::super) opaque: bool,
}

/// A folder the line reaches.
pub(in super::super) struct Reach {
    pub(in super::super) dir: PathBuf,
    /// Patterns for the entries of `dir` the line reaches, `*` when it names
    /// `dir` itself. Projects inside matching entries are reached too.
    pub(in super::super) under: Vec<String>,
}

impl Mentions {
    /// Each word that may be changed, with the folder it was named in.
    pub(in super::super) fn changed(&self) -> impl Iterator<Item = (&Path, &str)> {
        self.words
            .iter()
            .filter(|mention| self.fed || !mention.reads)
            .map(|mention| (mention.cwd.as_path(), mention.word.as_str()))
    }

    pub(super) fn note(&mut self, words: &[String], reads: bool, cwd: &Path) {
        self.words.extend(words.iter().map(|word| Mention {
            cwd: cwd.to_path_buf(),
            word: word.clone(),
            reads,
        }));
    }

    /// The parts of `command` that are not its program's arguments: redirect
    /// targets, assignments before it, and the program word of unclear lines.
    pub(super) fn note_around(
        &mut self,
        command: &SimpleCommand,
        start: usize,
        reads: bool,
        cwd: &Path,
    ) {
        self.note(&command.outputs, false, cwd);
        self.note(&command.words[..start], true, cwd);
        if let Some(program) = command.words.get(start)
            && self.opaque
        {
            self.note(std::slice::from_ref(program), reads, cwd);
        }
        // `export DIR=/path`, for a later `$DIR`.
        let values: Vec<String> = command.words[start..]
            .iter()
            .filter(|word| is_assignment(word))
            .cloned()
            .collect();
        self.note(&values, true, cwd);
    }
}

/// The folders reached by what may be changed.
pub(in super::super) fn reached(mentions: &Mentions) -> Vec<Reach> {
    let mut out: Vec<Reach> = Vec::new();
    // Prose in a here-document often holds a lone `/` or `~`.
    let too_wide: Vec<PathBuf> = [Some("/".into()), std::env::var_os("HOME")]
        .into_iter()
        .flatten()
        .filter_map(|dir| PathBuf::from(dir).canonicalize().ok())
        .filter(|_| mentions.opaque)
        .collect();
    for (cwd, word) in mentions.changed() {
        for path in paths_in(word) {
            let Some(mut reach) = resolve(cwd, path) else {
                continue;
            };
            if too_wide.contains(&reach.dir) {
                reach.under.clear();
            }
            match out.iter_mut().find(|seen| seen.dir == reach.dir) {
                Some(seen) => seen.under.append(&mut reach.under),
                None => out.push(reach),
            }
        }
    }
    out
}

/// The word itself, the value of `name=value` and `-Cvalue`, and quoted paths
/// inside code given to an interpreter.
pub(in super::super) fn paths_in(word: &str) -> Vec<&str> {
    let mut paths = vec![word];
    if let Some((_, value)) = word.split_once('=') {
        paths.push(value);
    }
    if word.starts_with('-')
        && !word.starts_with("--")
        && let Some(value) = word.get(2..).filter(|value| *value != "/")
    {
        paths.push(value);
    }
    for quote in ['\'', '"'] {
        let quoted = word.split(quote).skip(1).step_by(2);
        paths.extend(quoted.filter(|text| {
            ["/", "~/", "../", "$HOME/"]
                .iter()
                .any(|start| text.len() > start.len() && text.starts_with(start))
        }));
    }
    paths
}

/// The deepest existing folder of `path`. A pattern (`dir/x*`) stands for the
/// entries it could match in the folder before it.
fn resolve(cwd: &Path, path: &str) -> Option<Reach> {
    if path.is_empty() || path == "{}" {
        return None;
    }
    let full = expand(cwd, path)?;
    let mut fixed = PathBuf::new();
    let mut pattern = None;
    for part in full.components() {
        if let Component::Normal(name) = part
            && name.to_string_lossy().contains(['*', '?', '[', '{', '$'])
        {
            // An unknown variable at the start could be any folder at all.
            if path.starts_with('$') && full.starts_with(cwd) {
                return None;
            }
            pattern = Some(wildcard(&name.to_string_lossy()));
            break;
        }
        fixed.push(part);
    }
    let dir = fixed.ancestors().find(|dir| dir.is_dir())?;
    // Text with spaces and a `*` is more likely code than a shell pattern.
    let under = match pattern {
        _ if dir != fixed => None,
        Some(_) if path.contains(char::is_whitespace) => None,
        pattern => Some(pattern.unwrap_or_else(|| "*".to_string())),
    };
    Some(Reach {
        dir: dir.canonicalize().ok()?,
        under: under.into_iter().collect(),
    })
}

/// `part` with whatever the shell would fill in (`$name`, `{a,b}`, `[ab]`)
/// taken as `*`.
pub(in super::super) fn wildcard(part: &str) -> String {
    let mut out = String::new();
    let mut chars = part.chars().peekable();
    while let Some(ch) = chars.next() {
        let close = match ch {
            '{' => Some('}'),
            '[' => Some(']'),
            '$' => chars.next_if_eq(&'{').map(|_| '}'),
            _ => None,
        };
        match close {
            Some(close) => while chars.next().is_some_and(|next| next != close) {},
            None if ch == '$' => {
                while chars
                    .next_if(|next| next.is_ascii_alphanumeric() || *next == '_')
                    .is_some()
                {}
            }
            None => {
                out.push(ch);
                continue;
            }
        }
        out.push('*');
    }
    out
}

/// Whether `name` matches `pattern`, where `*` is any text and `?` any letter.
pub(in super::super) fn matches(pattern: &str, name: &str) -> bool {
    let name: Vec<char> = name.chars().collect();
    // `ends[i]`: the pattern read so far can match the first `i` letters.
    let mut ends = vec![false; name.len() + 1];
    ends[0] = true;
    for ch in pattern.chars() {
        if ch == '*' {
            for i in 1..ends.len() {
                ends[i] |= ends[i - 1];
            }
        } else {
            for i in (1..ends.len()).rev() {
                ends[i] = ends[i - 1] && (ch == '?' || ch == name[i - 1]);
            }
            ends[0] = false;
        }
    }
    ends[name.len()]
}
