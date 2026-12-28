use std::collections::HashSet;
use std::ops::Deref;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// The files Git tracks, with the index that scans look them up in.
///
/// The index is built at the first scan and shared by every clone. Neither can
/// change afterwards, so the index cannot go stale: a new list is a new value.
#[derive(Debug, Clone, Default)]
pub struct TrackedList(Arc<Listed>);

#[derive(Debug, Default)]
struct Listed {
    files: Vec<PathBuf>,
    index: OnceLock<TrackedIndex>,
}

impl TrackedList {
    pub(crate) fn index(&self) -> &TrackedIndex {
        self.0
            .index
            .get_or_init(|| TrackedIndex::new(&self.0.files))
    }
}

impl Deref for TrackedList {
    type Target = [PathBuf];

    fn deref(&self) -> &[PathBuf] {
        &self.0.files
    }
}

impl From<Vec<PathBuf>> for TrackedList {
    fn from(files: Vec<PathBuf>) -> Self {
        Self(Arc::new(Listed {
            files,
            index: OnceLock::new(),
        }))
    }
}

/// Immutable prefix index for one tracked-file scan pass.
#[derive(Debug, Default)]
pub(crate) struct TrackedIndex {
    files: HashSet<PathBuf>,
    directories: HashSet<PathBuf>,
}

impl TrackedIndex {
    pub(crate) fn new(tracked_files: &[PathBuf]) -> Self {
        let _perf = crate::perf::span("scan.tracked_index_build");
        crate::perf::add("scan.tracked_index_paths", tracked_files.len() as u64);
        let mut index = Self::default();
        for tracked in tracked_files {
            index.files.insert(tracked.clone());
            let mut prefix = PathBuf::new();
            for component in tracked.components() {
                match component {
                    Component::Normal(name) => prefix.push(name),
                    _ => continue,
                }
                if prefix != tracked.as_path() {
                    index.directories.insert(prefix.clone());
                }
            }
        }
        index
    }

    pub(crate) fn has_under(&self, directory: &Path) -> bool {
        self.directories.contains(directory)
    }

    pub(crate) fn contains(&self, path: &Path) -> bool {
        self.files.contains(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_of_a_list_share_one_index() {
        let list = TrackedList::from(vec![PathBuf::from("a/b/c.txt")]);
        let copy = list.clone();

        assert!(std::ptr::eq(list.index(), copy.index()));
        assert!(copy.index().contains(Path::new("a/b/c.txt")));
        assert!(copy.index().has_under(Path::new("a/b")));
        assert!(!copy.index().has_under(Path::new("a/b/c.txt")));
    }
}
