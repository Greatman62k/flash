use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

/// Immutable prefix index for one tracked-file scan pass.
#[derive(Debug, Default)]
pub(crate) struct TrackedIndex {
    files: HashSet<PathBuf>,
    directories: HashSet<PathBuf>,
}

impl TrackedIndex {
    pub(crate) fn new(tracked_files: &[PathBuf]) -> Self {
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
