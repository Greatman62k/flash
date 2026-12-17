use std::path::{Component, Path, PathBuf};

use crate::error::{Error, Result};

/// Workspace-relative path filter used by log and restore.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathFilter {
    paths: Vec<PathBuf>,
}

impl PathFilter {
    /// Validate and normalize filter paths. An empty filter or `.` matches everything.
    pub fn new(paths: &[PathBuf]) -> Result<Self> {
        let mut normalized = Vec::new();
        for path in paths {
            if let Some(path) = normalize(path)? {
                normalized.push(path);
            }
        }
        Ok(Self { paths: normalized })
    }

    /// Whether this filter matches the whole workspace.
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    /// Normalized filter paths.
    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Whether a workspace-relative path is selected by this filter.
    pub fn matches(&self, path: &Path) -> bool {
        self.paths.is_empty()
            || self
                .paths
                .iter()
                .any(|filter| path == filter || path.starts_with(filter))
    }
}

fn normalize(path: &Path) -> Result<Option<PathBuf>> {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => out.push(name),
            Component::CurDir => {}
            _ => {
                return Err(Error::InvalidWorkspace {
                    path: path.to_path_buf(),
                    reason: "path must be workspace-relative and contain no '..'",
                });
            }
        }
    }
    if out.as_os_str().is_empty() {
        Ok(None)
    } else {
        Ok(Some(out))
    }
}
