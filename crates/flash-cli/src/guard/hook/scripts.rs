//! Shell scripts a line runs, read for where they go.
//!
//! A `cd` inside a script is not in the line. Reading the script finds the
//! folders its commands work in, so that those are saved too. Only shell
//! scripts named on the line are read, not programs in other languages.

use std::fs;
use std::path::{Path, PathBuf};

use super::parse::{self, ScriptRef};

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
    for named in parse::scan(line, cwd).scripts {
        if found.len() >= MOST {
            return;
        }
        let Some((path, body)) = read(&named) else {
            continue;
        };
        let body = own_folder(&body, &path);
        if found
            .iter()
            .any(|seen| seen.cwd == named.cwd && seen.body == body)
        {
            continue;
        }
        let scan = parse::scan(&body, &named.cwd);
        found.push(Script {
            body: body.clone(),
            cwd: named.cwd.clone(),
            sourced: named.sourced,
            end: scan.end,
            // Only a warning worth giving: many scripts `cd` to a variable
            // and delete nothing.
            lost: scan.lost && scan.runs.iter().any(|run| removes(&run.program)),
        });
        follow(&body, &named.cwd, depth + 1, found);
    }
}

fn removes(program: &str) -> bool {
    matches!(
        program,
        "rm" | "rmdir" | "mv" | "truncate" | "shred" | "rsync" | "dd"
    )
}

fn read(named: &ScriptRef) -> Option<(PathBuf, String)> {
    let path = parse::expand(&named.cwd, &named.word)?;
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > LARGEST {
        return None;
    }
    let body = fs::read_to_string(&path).ok()?;
    if body.contains('\0') {
        return None;
    }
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
