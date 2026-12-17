use std::fs;
use std::path::{Component, Path, PathBuf};

use notify::Event;

use super::WatchConfig;

pub(super) fn should_react(event: &Event, workspace: &Path, config: &WatchConfig) -> bool {
    if event.need_rescan() || event.paths.is_empty() {
        return true;
    }
    event
        .paths
        .iter()
        .any(|path| path_should_react(path, workspace, config))
}

fn path_should_react(path: &Path, workspace: &Path, config: &WatchConfig) -> bool {
    let Ok(relative) = path.strip_prefix(workspace) else {
        return false;
    };
    if is_skipped(workspace, relative, config) {
        return false;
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
        let is_directory =
            fs::symlink_metadata(workspace.join(&prefix)).is_ok_and(|metadata| metadata.is_dir());
        if is_directory
            && config
                .skip_directories
                .iter()
                .any(|skip| skip.as_os_str() == name)
        {
            inside_skipped = true;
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
