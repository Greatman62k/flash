//! Shell scripts a line runs, read for where they go.
//!
//! A `cd` inside a script is not in the line. Reading the script finds the
//! folders its commands work in, so that those are saved too. Shell scripts
//! named on the line are read, and the shell lines that `make` and the
//! `package.json` tools run. Programs in other languages are not.

use std::fs;
use std::path::{Path, PathBuf};

use super::parse::{self, ScriptRef};
use super::{make, package_scripts};

const LARGEST: u64 = 64 * 1024;
const DEEPEST: usize = 3;
const MOST: usize = 16;

pub(crate) struct Script {
    pub(crate) body: String,
    /// The folder it starts in.
    pub(crate) cwd: PathBuf,
    /// It runs in the shell itself, which stays where the script goes.
    pub(crate) sourced: bool,
    /// Where it is after its last line.
    pub(crate) end: PathBuf,
    /// It removes or moves things, and goes somewhere it does not spell out.
    pub(crate) lost: bool,
}

/// The scripts `line` runs from `cwd`, and the ones those run.
pub(crate) fn scripts_run(line: &str, cwd: &Path) -> Vec<Script> {
    let mut found = Vec::new();
    follow(line, cwd, 0, &mut found);
    found
}

fn follow(line: &str, cwd: &Path, depth: usize, found: &mut Vec<Script>) {
    if depth >= DEEPEST {
        return;
    }
    let scan = parse::scan(line, cwd);
    for named in scan.scripts {
        let Some((path, body)) = read(&named) else {
            continue;
        };
        let body = own_folder(&body, &path);
        keep(body, named.cwd, named.sourced, depth, found);
    }
    for run in scan.runs {
        if found.len() >= MOST {
            return;
        }
        let lines = match run.program.as_str() {
            "make" | "gmake" => make::recipes(&run.args, &run.cwd),
            "npm" | "pnpm" | "yarn" | "bun" => {
                package_scripts::lines(&run.program, &run.args, &run.cwd)
            }
            _ => None,
        };
        if let Some((body, dir)) = lines {
            keep(body, dir, false, depth, found);
        }
    }
}

/// Add a script, and the ones it runs.
fn keep(body: String, cwd: PathBuf, sourced: bool, depth: usize, found: &mut Vec<Script>) {
    let seen = |old: &Script| old.cwd == cwd && old.body == body;
    if found.len() >= MOST || found.iter().any(seen) {
        return;
    }
    let scan = parse::scan(&body, &cwd);
    found.push(Script {
        body: body.clone(),
        cwd: cwd.clone(),
        sourced,
        end: scan.end,
        // Only a warning worth giving: many scripts `cd` to a variable
        // and delete nothing.
        lost: scan.lost && scan.runs.iter().any(|run| parse::removes(&run.program)),
    });
    follow(&body, &cwd, depth + 1, found);
}

/// The text of a file small enough to read for where it goes.
pub(super) fn small_text(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > LARGEST {
        return None;
    }
    let body = fs::read_to_string(path).ok()?;
    (!body.contains('\0')).then_some(body)
}

/// A line that goes to `dir`, so that what follows it starts there.
pub(super) fn go_to(dir: &Path) -> String {
    dir.to_str().map_or_else(String::new, |dir| {
        format!("cd '{}'\n", dir.replace('\'', r"'\''"))
    })
}

fn read(named: &ScriptRef) -> Option<(PathBuf, String)> {
    let path = parse::expand(&named.cwd, &named.word)?;
    let body = small_text(&path)?;
    // A file run by its name says which program reads it.
    if named.by_name
        && let Some(first) = body.lines().next()
        && first.starts_with("#!")
        && !first
            .trim_end()
            .split(['/', ' '])
            .any(|word| matches!(word, "sh" | "bash" | "zsh" | "dash" | "ksh" | "ash"))
    {
        return None;
    }
    Some((path, body))
}

/// Fill in the usual ways a script names its own folder.
fn own_folder(body: &str, script: &Path) -> String {
    let folder = script
        .canonicalize()
        .ok()
        .and_then(|real| Some(real.parent()?.to_str()?.to_string()));
    let Some(folder) = folder else {
        return body.to_string();
    };
    let quoted = folder.replace('\'', r"'\''");
    [
        r#""$(dirname "${BASH_SOURCE[0]}")""#,
        r#""$(dirname "$0")""#,
        r#"$(dirname "${BASH_SOURCE[0]}")"#,
        r#"$(dirname "$0")"#,
        r#"$(dirname $0)"#,
        r#""${0%/*}""#,
        r#"${0%/*}"#,
    ]
    .iter()
    .fold(body.to_string(), |body, idiom| {
        body.replace(idiom, &format!("'{quoted}'"))
    })
}
