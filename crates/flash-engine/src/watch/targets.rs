//! Planning which workspace paths an incremental save must look at.

use std::collections::{BTreeSet, HashSet};
use std::path::{Component, Path, PathBuf};

use crate::error::{Error, Result};
use crate::vault::EntryKind;
use crate::vault::cache::StatCache;
use crate::workspace::{
    ScanPolicy, ScanReport, ScannedEntry, scan_entries_report, scan_paths_report,
};

/// Paths to reconcile for one batch of watcher events.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Targets {
    /// Event paths, scanned with their whole subtree. No path is below another.
    pub(super) deep: Vec<PathBuf>,
    /// Immediate parents of event paths, refreshed as a single entry. Their
    /// other children are kept as they are. None is inside a deep path.
    pub(super) parents: Vec<PathBuf>,
}

pub(super) fn plan_targets(event_paths: &[PathBuf]) -> Result<Targets> {
    let mut events = BTreeSet::new();
    for path in event_paths {
        if path.as_os_str().is_empty() || !is_relative_normal(path) {
            return Err(Error::InvalidWorkspace {
                path: path.clone(),
                reason: "incremental event path is not a normal relative path",
            });
        }
        events.insert(path.clone());
    }

    // Paths sort component-wise, so a path is followed directly by its
    // descendants. Keeping the first of each run drops every nested target.
    let mut deep: BTreeSet<PathBuf> = BTreeSet::new();
    let mut last: Option<&PathBuf> = None;
    for path in &events {
        if last.is_some_and(|ancestor| path.starts_with(ancestor)) {
            continue;
        }
        deep.insert(path.clone());
        last = Some(path);
    }

    let parents: BTreeSet<PathBuf> = deep
        .iter()
        .filter_map(|path| path.parent())
        .filter(|parent| !parent.as_os_str().is_empty())
        .filter(|parent| !parent.ancestors().any(|ancestor| deep.contains(ancestor)))
        .map(Path::to_path_buf)
        .collect();

    Ok(Targets {
        deep: deep.into_iter().collect(),
        parents: parents.into_iter().collect(),
    })
}

pub(super) fn scan_targets(
    workspace: &Path,
    targets: &Targets,
    policy: &ScanPolicy,
) -> Result<ScanReport> {
    let mut report = scan_paths_report(workspace, &targets.deep, policy)?;
    let parents = scan_entries_report(workspace, &targets.parents, policy)?;
    report.entries.extend(parents.entries);
    report.skipped_files.extend(parents.skipped_files);
    report
        .entries
        .sort_by(|left, right| left.relative_path().cmp(right.relative_path()));
    report
        .entries
        .dedup_by(|left, right| left.relative_path() == right.relative_path());
    report.skipped_files.sort();
    report.skipped_files.dedup();
    Ok(report)
}

pub(super) fn is_directory_entry(scan: &ScanReport, path: &Path) -> bool {
    scan.entries
        .binary_search_by(|entry| entry.relative_path().cmp(path))
        .is_ok_and(|index| scan.entries[index].kind() == EntryKind::Directory)
}

/// Drop cache entries for files below an event path that the scan no longer
/// finds, so deleted files do not accumulate in the cache forever.
pub(super) fn forget_vanished_files(
    cache: &mut StatCache,
    workspace: &Path,
    targets: &Targets,
    scan: &ScanReport,
    policy: &ScanPolicy,
) {
    let present: HashSet<&Path> = scan
        .entries
        .iter()
        .map(ScannedEntry::absolute_path)
        .collect();
    for target in &targets.deep {
        cache.retain_under(&workspace.join(target), |path| {
            present.contains(path)
                || path
                    .strip_prefix(workspace)
                    .is_ok_and(|relative| policy.may_omit(relative))
        });
    }
}

fn is_relative_normal(path: &Path) -> bool {
    path.components()
        .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(values: &[&str]) -> Vec<PathBuf> {
        values.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn a_file_event_targets_the_file_and_its_parent_entry() {
        let targets = plan_targets(&paths(&["src/a/f.rs"])).expect("plan");
        assert_eq!(targets.deep, paths(&["src/a/f.rs"]));
        assert_eq!(targets.parents, paths(&["src/a"]));
    }

    #[test]
    fn root_level_events_have_no_parent() {
        let targets = plan_targets(&paths(&["top.txt"])).expect("plan");
        assert_eq!(targets.deep, paths(&["top.txt"]));
        assert!(targets.parents.is_empty());
    }

    #[test]
    fn nested_events_collapse_into_the_outermost_path() {
        let targets = plan_targets(&paths(&["a/b/c", "a/b", "a/b/c/d.rs", "a-b/x"])).expect("plan");
        assert_eq!(targets.deep, paths(&["a/b", "a-b/x"]));
        assert_eq!(targets.parents, paths(&["a", "a-b"]));
    }

    #[test]
    fn a_parent_inside_a_deep_path_is_not_listed_again() {
        let targets = plan_targets(&paths(&["a/b", "a/b/c/d.rs"])).expect("plan");
        assert_eq!(targets.deep, paths(&["a/b"]));
        assert_eq!(targets.parents, paths(&["a"]));
    }

    #[test]
    fn sibling_events_share_one_parent() {
        let targets = plan_targets(&paths(&["a/x.rs", "a/y.rs"])).expect("plan");
        assert_eq!(targets.deep, paths(&["a/x.rs", "a/y.rs"]));
        assert_eq!(targets.parents, paths(&["a"]));
    }

    #[test]
    fn non_normal_paths_are_rejected() {
        assert!(plan_targets(&paths(&["../escape"])).is_err());
        assert!(plan_targets(&paths(&["/absolute"])).is_err());
        assert!(plan_targets(&paths(&[""])).is_err());
    }
}
