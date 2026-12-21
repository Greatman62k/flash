use std::fs;
use std::path::{Component, Path, PathBuf};

use super::WatchConfig;

/// Filter ignored paths before they enter the bounded event queue.
///
/// This deliberately skips the file-size stat: a normal path must be queued
/// without a system call, or a burst of events overflows the queue and forces
/// a full scan. The loop applies `path_should_react` and drops oversized files.
pub(super) fn path_should_enqueue(path: &Path, workspace: &Path, config: &WatchConfig) -> bool {
    let Ok(relative) = path.strip_prefix(workspace) else {
        return false;
    };
    !is_skipped(workspace, relative, config)
}

pub(super) fn path_should_react(path: &Path, workspace: &Path, config: &WatchConfig) -> bool {
    if !path_should_enqueue(path, workspace, config) {
        return false;
    }
    if config.max_timeline_bytes == u64::MAX {
        return true;
    }
    !matches!(
        fs::symlink_metadata(path),
        Ok(metadata) if metadata.is_file() && metadata.len() > config.max_timeline_bytes
    )
}

fn is_skipped(workspace: &Path, relative: &Path, config: &WatchConfig) -> bool {
    let mut inside_skipped = false;
    let mut prefix = PathBuf::new();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            continue;
        };
        prefix.push(name);
        // Only a name on the skip list needs a look at the disk, to tell a
        // directory from a file that happens to share the name. Everything
        // else is decided without a system call.
        if config
            .skip_directories
            .iter()
            .any(|skip| skip.as_os_str() == name)
            && fs::symlink_metadata(workspace.join(&prefix)).is_ok_and(|metadata| metadata.is_dir())
        {
            inside_skipped = true;
            break;
        }
    }
    if !inside_skipped {
        return false;
    }
    !config
        .tracked_files
        .iter()
        .any(|tracked| tracked == relative || tracked.starts_with(relative))
}
