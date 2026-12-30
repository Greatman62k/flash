//! Whether a command or an edit would take Flash's hooks or saved state apart.
//!
//! This reads the text of the call. It stops the plain routes: naming a file,
//! the folder around it, or the agent's own command for disabling a hook. It
//! does not stop a script file, or a path put together while the line runs.

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};

use super::copy::copies_over;
use super::parse::{self, Found, Run};
use super::patch::real_path;
use crate::agent_hooks::{Switch, hook_files, switches};
use crate::{project, trust};

pub(super) struct Protected {
    /// Files and folders no agent may change.
    whole: Vec<PathBuf>,
    switches: Vec<Switch>,
    user_home: PathBuf,
    flash_home: PathBuf,
    exe: Option<PathBuf>,
}

impl Protected {
    pub(super) fn load(flash_home: &Path) -> Self {
        let user_home = project::home_dir().unwrap_or_default();
        let mut whole = hook_files(&user_home);
        whole.push(flash_home.to_path_buf());
        whole.extend(trust::trust_dir().ok().flatten());
        whole.extend(crate::enrolled_marks::dir());
        let exe = std::env::current_exe().ok().map(|exe| real_path(&exe));
        Self {
            whole: whole.iter().map(|path| real_path(path)).collect(),
            switches: switches(&user_home),
            user_home: real_path(&user_home),
            flash_home: flash_home.to_path_buf(),
            exe,
        }
    }

    fn all(&self) -> impl Iterator<Item = &PathBuf> {
        self.whole.iter().chain(&self.exe)
    }

    /// Whether `target` is a protected file or lies in a protected folder.
    pub(super) fn inside(&self, target: &Path) -> bool {
        self.all()
            .any(|path| relation(target, path) == Some(Relation::Inside))
    }

    /// Whether removing `target` would take something protected with it.
    pub(super) fn covers(&self, target: &Path) -> bool {
        self.all().any(|path| relation(target, path).is_some())
    }

    /// Where the protected paths under the folder `target` sit within it.
    pub(super) fn under<'a>(&'a self, target: &'a Path) -> impl Iterator<Item = PathBuf> + 'a {
        let depth = target.components().count();
        self.all()
            .filter(move |path| relation(target, path) == Some(Relation::Holds))
            .map(move |path| path.components().skip(depth).collect())
    }

    /// Whether writing `text` to `target` turns hooks off.
    pub(super) fn turns_off(&self, target: &Path, text: &str) -> bool {
        let text: String = text.split_whitespace().collect();
        self.switches.iter().any(|(file, words)| {
            target.ends_with(file) && words.iter().any(|word| text.contains(word))
        })
    }

    /// Whether program code names a protected file, in full or from the home
    /// folder.
    pub(super) fn named_in(&self, code: &str) -> bool {
        self.whole.iter().any(|path| {
            let from_home = path
                .strip_prefix(&self.user_home)
                .ok()
                .filter(|rest| rest.components().count() > 1);
            [Some(path.as_path()), from_home]
                .into_iter()
                .flatten()
                .filter_map(Path::to_str)
                .any(|name| code.contains(name))
        })
    }

    /// `word` as the path it stands for, if that can be told.
    pub(super) fn path(&self, cwd: &Path, word: &str) -> Option<PathBuf> {
        if word.is_empty() || word.starts_with('-') {
            return None;
        }
        let mut word = word.to_string();
        let hermes = self.user_home.join(".hermes");
        for (name, value) in [("FLASH_HOME", &self.flash_home), ("HERMES_HOME", &hermes)] {
            for form in [format!("${{{name}}}"), format!("${name}")] {
                word = word.replace(&form, &value.to_string_lossy());
            }
        }
        let known = ["$HOME", "${HOME}", "$PWD", "${PWD}"];
        if word.starts_with('$') && !known.iter().any(|name| word.starts_with(name)) {
            return None;
        }
        Some(real_path(&parse::expand(cwd, &word)?))
    }

    /// The paths a word of a command names.
    fn paths(&self, cwd: &Path, word: &str) -> Vec<PathBuf> {
        parse::paths_in(word)
            .into_iter()
            .filter_map(|path| self.path(cwd, path))
            .collect()
    }
}

#[derive(PartialEq, Eq)]
enum Relation {
    /// The target is the path, or under it.
    Inside,
    /// The target is a folder around the path.
    Holds,
}

/// How `target`, whose parts may be shell patterns, stands to `path`.
fn relation(target: &Path, path: &Path) -> Option<Relation> {
    let mut parts = path.components();
    for wanted in target.components() {
        let Some(part) = parts.next() else {
            return Some(Relation::Inside);
        };
        if !part_matches(wanted, part) {
            return None;
        }
    }
    Some(if parts.next().is_none() {
        Relation::Inside
    } else {
        Relation::Holds
    })
}

fn part_matches(wanted: Component, part: Component) -> bool {
    if wanted == part {
        return true;
    }
    let wanted = wanted.as_os_str().to_string_lossy();
    let part = part.as_os_str().to_string_lossy();
    // As in a shell, a pattern does not reach a hidden name unless it says so.
    wanted.contains(['*', '?', '[', '{', '$'])
        && (!part.starts_with('.') || wanted.starts_with('.'))
        && parse::matches(&parse::wildcard(&wanted), &part)
}

/// Whether the line `found` was read from, `text`, takes Flash apart.
pub(super) fn line_switches_off(protected: &Protected, found: &Found, text: &str) -> bool {
    // Whether something on the line can change a file it was not told by name:
    // a program that writes, or output sent to a variable.
    let acts = found.runs.iter().any(|run| {
        (!run.reads && run.program != "=") || run.outputs.iter().any(|to| to.contains('$'))
    });
    found.runs.iter().any(|run| {
        let written =
            |target: &PathBuf| protected.inside(target) || protected.turns_off(target, text);
        if run
            .outputs
            .iter()
            .filter_map(|word| protected.path(&run.cwd, word))
            .any(|target| written(&target))
        {
            return true;
        }
        // What a reader names may be handed on to something that changes it.
        if run.reads && !(found.mentions.fed && acts) {
            return false;
        }
        if disables(&run.program, &run.args) {
            return true;
        }
        match run.program.as_str() {
            "=" => {
                acts && named(protected, run, &run.args)
                    .iter()
                    .any(|target| protected.inside(target))
            }
            "rm" | "rmdir" | "unlink" | "shred" | "trash" | "trash-put" | "chmod" | "chown"
            | "chgrp" => named(protected, run, &run.args)
                .iter()
                .any(|target| protected.covers(target)),
            "find" => find_reaches(protected, run),
            "cp" | "mv" | "ln" | "install" | "rsync" => copies_over(protected, run, text),
            _ => named(protected, run, &run.args).iter().any(written),
        }
    })
}

pub(super) fn named(protected: &Protected, run: &Run, words: &[String]) -> Vec<PathBuf> {
    words
        .iter()
        .flat_map(|word| protected.paths(&run.cwd, word))
        .collect()
}

/// `find` with an action reaches everything under where it starts.
fn find_reaches(protected: &Protected, run: &Run) -> bool {
    let starts: Vec<String> = run
        .args
        .iter()
        .take_while(|arg| !arg.starts_with(['-', '(', '!']))
        .cloned()
        .collect();
    let starts = if starts.is_empty() {
        vec![".".to_string()]
    } else {
        starts
    };
    named(protected, run, &starts)
        .iter()
        .any(|target| protected.covers(target))
}

/// The agents' own commands for switching a hook off.
fn disables(program: &str, args: &[String]) -> bool {
    let has = |word: &str| args.iter().any(|arg| arg == word);
    let after = |word: &str| {
        let at = args.iter().position(|arg| arg == word)?;
        Some(args[at + 1..].iter().filter(|arg| !arg.starts_with('-')))
    };
    match program {
        "hermes" if !has("--help") && !has("-h") => {
            let plugins = after("plugins").is_some_and(|mut rest| match rest.next() {
                // The bare command opens a screen that switches plugins.
                None => true,
                Some(verb) => {
                    ["disable", "remove", "uninstall", "rm"].contains(&verb.as_str())
                        && has("flash")
                }
            });
            let config = after("config").is_some_and(|mut rest| match rest.next() {
                Some(verb) if verb == "edit" => true,
                Some(verb) if verb == "set" || verb == "unset" => rest
                    .next()
                    .is_some_and(|key| key.starts_with("plugins") || key.starts_with("hooks")),
                _ => false,
            });
            plugins || config
        }
        "gemini" | "qwen" => {
            has("hooks")
                && (has("disable-all") || (has("disable") && (has("flash-guard") || has("--all"))))
        }
        "codex" => {
            (has("disable") && has("hooks"))
                || args.windows(2).any(|pair| pair == ["--disable", "hooks"])
                || args.iter().any(|arg| arg.contains("features.hooks=false"))
                || (has("enable") && has("unified_exec_tty"))
                || args
                    .windows(2)
                    .any(|pair| pair == ["--enable", "unified_exec_tty"])
                || args.iter().any(|arg| {
                    arg.contains("unified_exec_tty=true") || arg == "--enable=unified_exec_tty"
                })
        }
        "cargo" => has("uninstall") && has("flash-cli"),
        _ => false,
    }
}

/// `line` without the bodies of here-documents that only feed `cat` or `tee`:
/// those are text being written, not commands.
pub(super) fn without_data(line: &str) -> Cow<'_, str> {
    if !line.contains("<<") {
        return Cow::Borrowed(line);
    }
    let mut kept = Vec::new();
    let mut lines = line.lines();
    while let Some(start) = lines.next() {
        kept.push(start);
        let Some((end, quoted)) = data_heredoc(start) else {
            continue;
        };
        let body: Vec<&str> = lines.by_ref().take_while(|l| l.trim() != end).collect();
        // Without quotes the shell still runs what is substituted in the body.
        if !quoted && body.iter().any(|l| l.contains("$(") || l.contains('`')) {
            kept.extend(body);
        }
    }
    Cow::Owned(kept.join("\n"))
}

/// The closing word of the here-document `line` starts for `cat` or `tee`, and
/// whether it is quoted.
fn data_heredoc(line: &str) -> Option<(String, bool)> {
    let program = line.split_whitespace().next()?;
    if !matches!(program, "cat" | "tee") || line.contains(['|', ';', '&', '(']) {
        return None;
    }
    let rest = &line[line.find("<<")? + 2..];
    if rest.starts_with('<') {
        return None;
    }
    let word = rest.strip_prefix('-').unwrap_or(rest);
    let word = word.split_whitespace().next()?;
    let quoted = word.contains(['\'', '"', '\\']);
    let end: String = word.chars().filter(|c| !"'\"\\".contains(*c)).collect();
    Some((end, quoted))
}
