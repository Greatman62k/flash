//! Copy what a call may change outside every project, and say what that leaves.

use std::path::{Path, PathBuf};

use anyhow::Result;

use super::warnings::Warning;
use crate::guard::hook::{AtRisk, Gathered, gather, home_label};
use crate::home_files::{self, Store};
use crate::trust;

/// The most left-out paths named in one message.
const NAMED: usize = 3;

pub(super) fn keep(
    find: impl FnOnce(&Path) -> Option<AtRisk>,
    line: &str,
) -> Result<Option<Warning>> {
    let Ok(trusted) = trust::trusted_home() else {
        return Ok(None);
    };
    let Some(risk) = find(&trusted.path) else {
        return Ok(None);
    };
    let mut skip = vec![trusted.path.clone()];
    skip.extend(trust::trust_dir().ok().flatten());
    skip.extend(crate::enrolled_marks::dir());
    let skip: Vec<PathBuf> = skip
        .into_iter()
        .map(|dir| dir.canonicalize().unwrap_or(dir))
        .collect();
    let gathered = gather(&risk, &skip);
    let mut text = Vec::new();
    for store in home_files::STORES {
        let inside = store == Store::Home;
        let here = |path: &Path| path.starts_with(&risk.user) == inside;
        // Flash's own folders are not the user's files.
        let ours = |path: &Path| skip.iter().any(|no| path.starts_with(no));
        let (named, ran_in) = if inside {
            (&risk.named, &risk.ran_in)
        } else {
            (&risk.outside, &risk.outside_ran_in)
        };
        let Some(first) = named.iter().chain(ran_in).find(|path| !ours(path)) else {
            continue;
        };
        let copied = copy(&trusted.path, store, &risk, &gathered, &here, line)?;
        let unnamed = gathered
            .unnamed
            .iter()
            .filter(|dir| here(dir) && !ours(dir))
            .map(|dir| risk.shown(dir))
            .collect();
        let others: Vec<String> = named
            .iter()
            .chain(ran_in)
            .filter(|path| !ours(path) && *path != first)
            .map(|path| risk.shown(path))
            .collect();
        text.push(message(store, &risk.shown(first), others, unnamed, copied));
    }
    Ok((!text.is_empty()).then(|| Warning {
        text: text.join(" "),
        said: false,
    }))
}

/// What was saved of one store's files.
struct Copied {
    kept: usize,
    left_out: Vec<String>,
}

fn copy(
    flash_home: &Path,
    store: Store,
    risk: &AtRisk,
    gathered: &Gathered,
    here: &dyn Fn(&Path) -> bool,
    line: &str,
) -> Result<Copied> {
    let mut left_out: Vec<String> = gathered
        .left_out
        .iter()
        .filter(|(path, _)| here(path))
        .map(|(path, why)| format!("{} ({why})", risk.shown(path)))
        .collect();
    let files: Vec<PathBuf> = gathered
        .files
        .iter()
        .filter(|path| here(path))
        .cloned()
        .collect();
    let mut kept = 0;
    // Like projects, nothing is written before `flash setup`.
    if !files.is_empty() && trust::setup_complete(flash_home) {
        let base = match store {
            Store::Home => risk.user.clone(),
            Store::Outside => store.base()?,
        };
        let set = home_files::save(flash_home, store, &base, &files, &home_label(line))?;
        kept = set.kept.len();
        left_out.extend(
            set.unreadable
                .iter()
                .map(|(path, _)| format!("{} (could not be read)", risk.shown(&base.join(path)))),
        );
    }
    Ok(Copied { kept, left_out })
}

/// What was copied, and what was not.
fn message(
    store: Store,
    first: &str,
    mut others: Vec<String>,
    unnamed: Vec<String>,
    copied: Copied,
) -> String {
    let Copied { kept, mut left_out } = copied;
    let outside = store == Store::Outside;
    let mut text = if kept > 0 {
        let files = if kept == 1 { "file" } else { "files" };
        let place = if outside {
            "outside your home folder and in no Flash project"
        } else {
            "in your home folder, outside every Flash project"
        };
        format!(
            "{first} is {place}. Flash copied {kept} {files} there first: `flash home` lists copies, `flash home restore <id>` puts them back. Only what was copied can be put back."
        )
    } else if outside {
        others.insert(0, first.to_string());
        let verb = if others.len() == 1 { "is" } else { "are" };
        format!(
            "{} {verb} outside your home folder and in no Flash project. Flash made no copy, so what this call changes there cannot be undone.",
            listed(others, ", ", "")
        )
    } else {
        format!(
            "no Flash snapshot covers {first}, in your home folder, so what this call changes there cannot be undone. Work inside a project Flash protects."
        )
    };
    // With nothing copied, the first sentence already says so.
    if kept > 0 && !unnamed.is_empty() {
        text.push_str(" NOT copied: other files in ");
        text.push_str(&listed(unnamed, ", ", " folders"));
        text.push_str(", where a program may write.");
    }
    if !left_out.is_empty() {
        text.push_str(" NOT copied, so changes to them cannot be undone: ");
        left_out.dedup();
        text.push_str(&listed(left_out, ", ", ""));
        text.push('.');
    }
    text
}

/// The first few of `paths`, and how many more there are.
fn listed(mut paths: Vec<String>, between: &str, noun: &str) -> String {
    let more = paths.len().saturating_sub(NAMED);
    paths.truncate(NAMED);
    let mut list = paths.join(between);
    if more > 0 {
        list.push_str(&format!(" and {more} more{noun}"));
    }
    list
}
