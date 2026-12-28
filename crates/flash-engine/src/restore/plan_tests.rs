//! `removal_plan` must match a plain per-entry reading of its rules.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::removal_plan;
use crate::vault::EntryKind;
use crate::vault::cache::FileFingerprint;
use crate::workspace::{PathFilter, ScannedEntry};

fn entry(path: &str, kind: EntryKind) -> ScannedEntry {
    ScannedEntry::new_for_test(
        PathBuf::from(path),
        PathBuf::from(path),
        kind,
        0o644,
        FileFingerprint::new_for_test(0, 0, 0, 1),
        None,
    )
}

/// Entries in the order a scan returns them.
fn scan(entries: &[(&str, EntryKind)]) -> Vec<ScannedEntry> {
    let mut list: Vec<ScannedEntry> = entries
        .iter()
        .map(|(path, kind)| entry(path, *kind))
        .collect();
    list.sort_by(|left, right| left.relative_path().cmp(right.relative_path()));
    list
}

fn kinds(entries: &[(&str, EntryKind)]) -> HashMap<PathBuf, EntryKind> {
    entries
        .iter()
        .map(|(path, kind)| (PathBuf::from(path), *kind))
        .collect()
}

fn paths(plan: &HashSet<PathBuf>) -> Vec<String> {
    let mut list: Vec<String> = plan.iter().map(|p| p.display().to_string()).collect();
    list.sort();
    list
}

/// The rules written the slow, obvious way: every conflicting directory is
/// compared with every entry.
fn reference_plan(
    current: &[ScannedEntry],
    snapshot_kinds: &HashMap<PathBuf, EntryKind>,
    exact: bool,
) -> HashSet<PathBuf> {
    let filter = PathFilter::default();
    let mut plan = HashSet::new();
    for entry in current {
        let path = entry.relative_path().to_path_buf();
        match snapshot_kinds.get(&path) {
            Some(kind) if *kind == entry.kind() => {}
            Some(kind) if *kind == EntryKind::Directory => {
                plan.insert(path);
            }
            Some(_) => {
                plan.insert(path.clone());
                if entry.kind() == EntryKind::Directory {
                    for other in current {
                        if other.relative_path() != path && other.relative_path().starts_with(&path)
                        {
                            plan.insert(other.relative_path().to_path_buf());
                        }
                    }
                }
            }
            None => {
                if filter.matches(&path) && super::fs::should_remove_extra(&path, exact, false) {
                    plan.insert(path);
                }
            }
        }
    }
    plan
}

#[test]
fn a_directory_that_became_a_file_takes_its_whole_subtree_and_only_that() {
    use EntryKind::{Directory, File};
    let current = scan(&[
        ("a", Directory),
        ("a/b", Directory),
        ("a/b/c.txt", File),
        ("a/d.txt", File),
        ("a-b", Directory),
        ("a-b/x.txt", File),
        ("a.txt", File),
        ("z.txt", File),
    ]);
    let target = kinds(&[
        ("a", File),
        ("a-b", Directory),
        ("a-b/x.txt", File),
        ("a.txt", File),
        ("z.txt", File),
    ]);
    let plan = removal_plan(
        &current,
        &target,
        &PathFilter::default(),
        false,
        false,
        false,
    );
    assert_eq!(paths(&plan), ["a", "a/b", "a/b/c.txt", "a/d.txt"]);
}

#[test]
fn a_file_that_became_a_directory_is_replaced() {
    use EntryKind::{Directory, File};
    let current = scan(&[("a", File), ("b", File)]);
    let target = kinds(&[("a", Directory), ("a/inner.txt", File), ("b", File)]);
    let plan = removal_plan(
        &current,
        &target,
        &PathFilter::default(),
        false,
        false,
        false,
    );
    assert_eq!(paths(&plan), ["a"]);
}

#[test]
fn nested_conflicts_are_all_planned() {
    use EntryKind::{Directory, File};
    let current = scan(&[
        ("a", Directory),
        ("a/b", Directory),
        ("a/b/c", Directory),
        ("a/b/c/f", File),
        ("a/b/g", File),
    ]);
    let target = kinds(&[("a", File), ("a/b", File), ("a/b/c", File)]);
    let plan = removal_plan(
        &current,
        &target,
        &PathFilter::default(),
        false,
        false,
        false,
    );
    assert_eq!(paths(&plan), ["a", "a/b", "a/b/c", "a/b/c/f", "a/b/g"]);
}

#[test]
fn extras_are_removed_only_when_exact() {
    use EntryKind::File;
    let current = scan(&[("keep", File), ("extra", File)]);
    let target = kinds(&[("keep", File)]);
    let filter = PathFilter::default();
    assert!(removal_plan(&current, &target, &filter, false, false, false).is_empty());
    assert_eq!(
        paths(&removal_plan(
            &current, &target, &filter, true, false, false
        )),
        ["extra"]
    );
}

/// Many conflicting directories side by side, compared with the slow reading.
#[test]
fn many_conflicting_directories_match_the_reference() {
    use EntryKind::{Directory, File};
    let mut owned: Vec<(String, EntryKind)> = Vec::new();
    let mut target: Vec<(String, EntryKind)> = Vec::new();
    for dir in 0..400 {
        let base = format!("d{dir:04}");
        owned.push((base.clone(), Directory));
        owned.push((format!("{base}-twin"), File));
        for child in 0..10 {
            owned.push((format!("{base}/f{child}"), File));
        }
        // Every third directory becomes a file; the rest stay directories.
        if dir % 3 == 0 {
            target.push((base.clone(), File));
        } else {
            target.push((base.clone(), Directory));
            for child in 0..5 {
                target.push((format!("{base}/f{child}"), File));
            }
        }
        target.push((format!("{base}-twin"), File));
    }
    let current_pairs: Vec<(&str, EntryKind)> =
        owned.iter().map(|(p, k)| (p.as_str(), *k)).collect();
    let target_pairs: Vec<(&str, EntryKind)> =
        target.iter().map(|(p, k)| (p.as_str(), *k)).collect();
    let current = scan(&current_pairs);
    let snapshot = kinds(&target_pairs);

    let started = Instant::now();
    let plan = removal_plan(
        &current,
        &snapshot,
        &PathFilter::default(),
        true,
        false,
        false,
    );
    println!(
        "removal_plan: {} entries in {:?}",
        current.len(),
        started.elapsed()
    );

    assert_eq!(plan, reference_plan(&current, &snapshot, true));
    assert!(plan.contains(Path::new("d0000/f9")));
    assert!(!plan.contains(Path::new("d0001/f0")));
}
