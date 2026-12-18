//! Non-recursive watches over the directories that matter.
//!
//! A single recursive watch cannot exclude a subtree: notify documents that a
//! recursive watch above a path keeps reporting it after `unwatch`. Builds
//! write into skipped directories at a rate that can overflow the kernel event
//! queue, which produces rescan events and repeated full saves. Watch each
//! directory that should be watched instead, skipping ignored subtrees.

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex};

use notify::event::ModifyKind;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use super::{Message, WatchConfig, events, watcher_config};

pub(super) struct WatchSet {
    watcher: RecommendedWatcher,
    workspace: PathBuf,
    watched: HashSet<PathBuf>,
    filter_config: Arc<Mutex<WatchConfig>>,
}

impl WatchSet {
    pub(super) fn start(
        workspace: &Path,
        sender: SyncSender<Message>,
        overflow: Arc<AtomicBool>,
        event_seq: Arc<AtomicU64>,
        filter_config: Arc<Mutex<WatchConfig>>,
    ) -> std::result::Result<Self, String> {
        let filter_workspace = workspace.to_path_buf();
        let callback_filter = Arc::clone(&filter_config);
        let watcher = RecommendedWatcher::new(
            move |event: notify::Result<Event>| {
                let deliver = match &event {
                    Ok(event) => {
                        event.need_rescan()
                            || event.paths.is_empty()
                            || match callback_filter.lock() {
                                Ok(config) => event.paths.iter().any(|path| {
                                    events::path_should_react(path, &filter_workspace, &config)
                                }),
                                Err(_) => true,
                            }
                    }
                    Err(_) => true,
                };
                if !deliver {
                    return;
                }
                match sender.try_send(Message::Event(event)) {
                    // The counter counts events that reached the queue, so the loop can
                    // tell whether any are still waiting. A dropped event never will
                    // be, and is announced by the overflow flag instead.
                    Ok(()) => {
                        event_seq.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(TrySendError::Full(_)) => {
                        overflow.store(true, Ordering::Relaxed);
                    }
                    Err(TrySendError::Disconnected(_)) => {}
                }
            },
            watcher_config(),
        )
        .map_err(|error| error.to_string())?;

        let mut set = Self {
            watcher,
            workspace: workspace.to_path_buf(),
            watched: HashSet::new(),
            filter_config,
        };
        set.watch_tree(workspace)
            .map_err(|error| error.to_string())?;
        Ok(set)
    }

    /// Keep watches in step with directory creates, removes, and renames.
    ///
    /// kqueue reports a change inside a watched directory on the directory
    /// itself, so a watched directory event also refreshes its direct children.
    pub(super) fn on_event(&mut self, event: &Event) -> notify::Result<()> {
        let create = event.kind.is_create();
        let rename = matches!(event.kind, EventKind::Modify(ModifyKind::Name(_)));
        let remove = event.kind.is_remove();
        for path in &event.paths {
            if remove {
                self.forget_prefix(path);
                continue;
            }
            if rename {
                if is_dir(path) {
                    self.watch_tree(path)?;
                } else {
                    self.forget_prefix(path);
                }
                continue;
            }
            if self.watched.contains(path) {
                self.refresh_children(path)?;
                continue;
            }
            if create && is_dir(path) {
                self.watch_tree(path)?;
            }
        }
        Ok(())
    }

    /// Add watches for tracked files inside skipped directories and drop
    /// watches for skipped directories that no longer contain any.
    pub(super) fn refresh_tracked(&mut self) -> notify::Result<()> {
        let tracked = match self.filter_config.lock() {
            Ok(config) => config.tracked_files.clone(),
            Err(_) => return Ok(()),
        };
        let mut dirs = Vec::new();
        for file in &tracked {
            let mut parent = file.parent();
            while let Some(dir) = parent {
                if dir.as_os_str().is_empty() {
                    break;
                }
                dirs.push(self.workspace.join(dir));
                parent = dir.parent();
            }
        }
        dirs.sort();
        dirs.dedup();
        for dir in dirs {
            self.watch_one(&dir)?;
        }
        let watched: Vec<PathBuf> = self.watched.iter().cloned().collect();
        for path in watched {
            let relative = path.strip_prefix(&self.workspace).unwrap_or(&path);
            if !self.should_watch_dir(relative) {
                let _ = self.watcher.unwatch(&path);
                self.watched.remove(&path);
            }
        }
        Ok(())
    }

    fn watch_tree(&mut self, dir: &Path) -> notify::Result<()> {
        let mut stack = vec![dir.to_path_buf()];
        while let Some(current) = stack.pop() {
            if !self.watch_one(&current)? {
                continue;
            }
            let entries = match fs::read_dir(&current) {
                Ok(entries) => entries,
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                    ) =>
                {
                    continue;
                }
                Err(error) => {
                    return Err(notify::Error::io(error).add_path(current));
                }
            };
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => {
                        return Err(notify::Error::io(error).add_path(current));
                    }
                };
                let path = entry.path();
                if is_dir(&path) {
                    stack.push(path);
                }
            }
        }
        Ok(())
    }

    fn refresh_children(&mut self, dir: &Path) -> notify::Result<()> {
        self.watch_one(dir)?;
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                self.forget_prefix(dir);
                return Ok(());
            }
            Err(error) => return Err(notify::Error::io(error).add_path(dir.to_path_buf())),
        };
        let mut present = HashSet::new();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(notify::Error::io(error).add_path(dir.to_path_buf())),
            };
            let path = entry.path();
            if is_dir(&path) {
                present.insert(path.clone());
                self.watch_tree(&path)?;
            }
        }
        let gone: Vec<PathBuf> = self
            .watched
            .iter()
            .filter(|path| path.parent() == Some(dir) && !present.contains(path.as_path()))
            .cloned()
            .collect();
        for path in gone {
            self.forget_prefix(&path);
        }
        Ok(())
    }

    fn watch_one(&mut self, dir: &Path) -> notify::Result<bool> {
        let relative = dir.strip_prefix(&self.workspace).unwrap_or(dir);
        if !self.should_watch_dir(relative) || !is_dir(dir) {
            return Ok(false);
        }
        if self.watched.contains(dir) {
            return Ok(false);
        }
        self.watcher.watch(dir, RecursiveMode::NonRecursive)?;
        self.watched.insert(dir.to_path_buf());
        Ok(true)
    }

    fn should_watch_dir(&self, relative: &Path) -> bool {
        let Ok(config) = self.filter_config.lock() else {
            return true;
        };
        if !is_under_skipped(relative, &config) {
            return true;
        }
        config
            .tracked_files
            .iter()
            .any(|tracked| tracked.starts_with(relative))
    }

    fn forget_prefix(&mut self, path: &Path) {
        self.watched.retain(|watched| !watched.starts_with(path));
    }

    #[cfg(test)]
    pub(super) fn inert() -> Self {
        let watcher = notify::recommended_watcher(|_result| {}).expect("create inert watcher");
        Self {
            watcher,
            workspace: PathBuf::new(),
            watched: HashSet::new(),
            filter_config: Arc::new(Mutex::new(WatchConfig::default())),
        }
    }

    #[cfg(test)]
    fn is_watching(&self, path: &Path) -> bool {
        self.watched.contains(path)
    }
}

fn is_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_dir())
}

fn is_under_skipped(relative: &Path, config: &WatchConfig) -> bool {
    relative.components().any(|component| match component {
        Component::Normal(name) => config
            .skip_directories
            .iter()
            .any(|skip| skip.as_os_str() == name),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use tempfile::tempdir;

    use notify::event::{CreateKind, DataChange, ModifyKind};

    fn start(workspace: &Path, config: WatchConfig) -> WatchSet {
        let (tx, _rx) = mpsc::sync_channel(16);
        WatchSet::start(
            workspace,
            tx,
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicU64::new(0)),
            Arc::new(Mutex::new(config)),
        )
        .expect("start watch set")
    }

    #[test]
    fn default_skipped_directories_are_not_watched() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(workspace.join("src/a")).expect("create src");
        fs::create_dir_all(workspace.join("target/debug")).expect("create target");
        let set = start(&workspace, WatchConfig::default());

        assert!(set.is_watching(&workspace));
        assert!(set.is_watching(&workspace.join("src")));
        assert!(set.is_watching(&workspace.join("src/a")));
        assert!(!set.is_watching(&workspace.join("target")));
        assert!(!set.is_watching(&workspace.join("target/debug")));
    }

    #[test]
    fn tracked_file_inside_skipped_directory_is_watched() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(workspace.join("target")).expect("create target");
        let config = WatchConfig {
            tracked_files: vec![PathBuf::from("target/keep.txt")],
            ..WatchConfig::default()
        };
        let set = start(&workspace, config);
        assert!(set.is_watching(&workspace.join("target")));
    }

    #[test]
    fn new_directory_event_adds_watches_for_its_tree() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        let mut set = start(&workspace, WatchConfig::default());
        fs::create_dir_all(workspace.join("src/a")).expect("create src/a");
        let event =
            Event::new(EventKind::Create(CreateKind::Folder)).add_path(workspace.join("src"));
        set.on_event(&event).expect("handle event");
        assert!(set.is_watching(&workspace.join("src")));
        assert!(set.is_watching(&workspace.join("src/a")));
    }

    #[test]
    fn refresh_tracked_adds_and_drops_ignored_watches() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(workspace.join("target")).expect("create target");
        let mut set = start(&workspace, WatchConfig::default());
        assert!(!set.is_watching(&workspace.join("target")));

        *set.filter_config.lock().expect("config") = WatchConfig {
            tracked_files: vec![PathBuf::from("target/keep.txt")],
            ..WatchConfig::default()
        };
        set.refresh_tracked().expect("refresh tracked");
        assert!(set.is_watching(&workspace.join("target")));

        *set.filter_config.lock().expect("config") = WatchConfig::default();
        set.refresh_tracked().expect("refresh tracked");
        assert!(!set.is_watching(&workspace.join("target")));
    }

    #[test]
    fn directory_modify_event_adds_new_children_and_forgets_removed_ones() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        let mut set = start(&workspace, WatchConfig::default());
        fs::create_dir_all(workspace.join("src/a")).expect("create src/a");
        let event = Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Any)))
            .add_path(workspace.clone());
        set.on_event(&event).expect("handle modify");
        assert!(set.is_watching(&workspace.join("src")));
        assert!(set.is_watching(&workspace.join("src/a")));

        fs::remove_dir_all(workspace.join("src")).expect("remove src");
        set.on_event(&event).expect("handle modify");
        assert!(!set.is_watching(&workspace.join("src")));
        assert!(!set.is_watching(&workspace.join("src/a")));
    }
}
