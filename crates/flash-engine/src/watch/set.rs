//! Non-recursive watches over the directories that matter.
//!
//! A single recursive watch cannot exclude a subtree: notify documents that a
//! recursive watch above a path keeps reporting it after `unwatch`. Builds
//! write into skipped directories at a rate that can overflow the kernel event
//! queue, which produces rescan events and repeated full saves. Watch each
//! directory that should be watched instead, skipping ignored subtrees.
//!
//! kqueue, the macOS backend, reports a directory change but not a content
//! change to an existing file, so macOS also watches each file directly.

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::{Arc, Mutex};

use notify::event::ModifyKind;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use super::{Message, WatchConfig, events, watcher_config};

const WATCH_FILES: bool = cfg!(target_os = "macos");

pub(super) struct WatchSet {
    watcher: RecommendedWatcher,
    workspace: PathBuf,
    watched_dirs: HashSet<PathBuf>,
    watched_files: HashSet<PathBuf>,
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
                                    events::path_should_enqueue(path, &filter_workspace, &config)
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
            watched_dirs: HashSet::new(),
            watched_files: HashSet::new(),
            filter_config,
        };
        set.watch_tree(workspace)
            .map_err(|error| error.to_string())?;
        Ok(set)
    }

    /// Keep watches in step with creates, removes, and renames.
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
                self.refresh_path(path)?;
                continue;
            }
            if self.watched_dirs.contains(path) {
                self.refresh_children(path)?;
                continue;
            }
            if create {
                self.refresh_path(path)?;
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
            if WATCH_FILES {
                self.watch_file(&self.workspace.join(file))?;
            }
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
            self.watch_one_dir(&dir)?;
        }
        self.prune_unwanted();
        Ok(())
    }

    fn refresh_path(&mut self, path: &Path) -> notify::Result<()> {
        if is_dir(path) {
            self.watch_tree(path)?;
        } else if WATCH_FILES && is_file(path) {
            self.watch_file(path)?;
        } else {
            self.forget_prefix(path);
        }
        Ok(())
    }

    fn prune_unwanted(&mut self) {
        let watched_dirs: Vec<PathBuf> = self.watched_dirs.iter().cloned().collect();
        for path in watched_dirs {
            let relative = path.strip_prefix(&self.workspace).unwrap_or(&path);
            if !self.should_watch_dir(relative) {
                let _ = self.watcher.unwatch(&path);
                self.watched_dirs.remove(&path);
            }
        }
        let watched_files: Vec<PathBuf> = self.watched_files.iter().cloned().collect();
        for path in watched_files {
            let relative = path.strip_prefix(&self.workspace).unwrap_or(&path);
            if !self.should_watch_file(relative) {
                let _ = self.watcher.unwatch(&path);
                self.watched_files.remove(&path);
            }
        }
    }

    fn watch_tree(&mut self, dir: &Path) -> notify::Result<()> {
        let mut stack = vec![dir.to_path_buf()];
        while let Some(current) = stack.pop() {
            if !self.watch_one_dir(&current)? {
                continue;
            }
            let entries = match read_entries(&current) {
                Ok(entries) => entries,
                Err(error) if is_gone(&error) => continue,
                Err(error) => return Err(notify::Error::io(error).add_path(current)),
            };
            for path in entries {
                if is_dir(&path) {
                    stack.push(path);
                } else if WATCH_FILES && is_file(&path) {
                    self.watch_file(&path)?;
                }
            }
        }
        Ok(())
    }

    fn refresh_children(&mut self, dir: &Path) -> notify::Result<()> {
        self.watch_one_dir(dir)?;
        let entries = match read_entries(dir) {
            Ok(entries) => entries,
            Err(error) if is_gone(&error) => {
                self.forget_prefix(dir);
                return Ok(());
            }
            Err(error) => return Err(notify::Error::io(error).add_path(dir.to_path_buf())),
        };
        let mut present_dirs = HashSet::new();
        let mut present_files = HashSet::new();
        for path in entries {
            if is_dir(&path) {
                present_dirs.insert(path.clone());
                self.watch_tree(&path)?;
            } else if WATCH_FILES && is_file(&path) {
                present_files.insert(path.clone());
                self.watch_file(&path)?;
            }
        }
        let gone_dirs: Vec<PathBuf> = self
            .watched_dirs
            .iter()
            .filter(|path| path.parent() == Some(dir) && !present_dirs.contains(path.as_path()))
            .cloned()
            .collect();
        for path in gone_dirs {
            self.forget_prefix(&path);
        }
        if WATCH_FILES {
            let gone_files: Vec<PathBuf> = self
                .watched_files
                .iter()
                .filter(|path| {
                    path.parent() == Some(dir) && !present_files.contains(path.as_path())
                })
                .cloned()
                .collect();
            for path in gone_files {
                self.watched_files.remove(&path);
            }
        }
        Ok(())
    }

    fn watch_one_dir(&mut self, dir: &Path) -> notify::Result<bool> {
        let relative = dir.strip_prefix(&self.workspace).unwrap_or(dir);
        if !self.should_watch_dir(relative) || !is_dir(dir) {
            return Ok(false);
        }
        if self.watched_dirs.contains(dir) {
            return Ok(false);
        }
        self.watcher.watch(dir, RecursiveMode::NonRecursive)?;
        self.watched_dirs.insert(dir.to_path_buf());
        Ok(true)
    }

    fn watch_file(&mut self, path: &Path) -> notify::Result<()> {
        if !WATCH_FILES {
            return Ok(());
        }
        let relative = path.strip_prefix(&self.workspace).unwrap_or(path);
        if !self.should_watch_file(relative) || !is_file(path) {
            return Ok(());
        }
        if self.watched_files.contains(path) {
            return Ok(());
        }
        self.watcher.watch(path, RecursiveMode::NonRecursive)?;
        self.watched_files.insert(path.to_path_buf());
        Ok(())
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

    fn should_watch_file(&self, relative: &Path) -> bool {
        let Ok(config) = self.filter_config.lock() else {
            return true;
        };
        if !is_under_skipped(relative, &config) {
            return true;
        }
        config
            .tracked_files
            .iter()
            .any(|tracked| tracked == relative)
    }

    fn forget_prefix(&mut self, path: &Path) {
        if !self.watched_dirs.contains(path) && !self.watched_files.contains(path) {
            return;
        }
        self.watched_dirs
            .retain(|watched| !watched.starts_with(path));
        self.watched_files
            .retain(|watched| !watched.starts_with(path));
    }

    #[cfg(test)]
    pub(super) fn inert() -> Self {
        let watcher = notify::recommended_watcher(|_result| {}).expect("create inert watcher");
        Self {
            watcher,
            workspace: PathBuf::new(),
            watched_dirs: HashSet::new(),
            watched_files: HashSet::new(),
            filter_config: Arc::new(Mutex::new(WatchConfig::default())),
        }
    }

    #[cfg(test)]
    pub(super) fn is_watching(&self, path: &Path) -> bool {
        self.watched_dirs.contains(path)
    }

    #[cfg(test)]
    fn is_watching_file(&self, path: &Path) -> bool {
        self.watched_files.contains(path)
    }
}

fn read_entries(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let entries = fs::read_dir(dir)?;
    let mut paths = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => paths.push(entry.path()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(paths)
}

fn is_gone(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
    )
}

fn is_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_dir())
}

fn is_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.file_type().is_file())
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
        fs::write(workspace.join("src/a/file.txt"), b"file").expect("write src file");
        fs::write(workspace.join("target/debug/out"), b"out").expect("write target file");
        let set = start(&workspace, WatchConfig::default());

        assert!(set.is_watching(&workspace));
        assert!(set.is_watching(&workspace.join("src")));
        assert!(set.is_watching(&workspace.join("src/a")));
        assert!(!set.is_watching(&workspace.join("target")));
        assert!(!set.is_watching(&workspace.join("target/debug")));
        if WATCH_FILES {
            assert!(set.is_watching_file(&workspace.join("src/a/file.txt")));
            assert!(!set.is_watching_file(&workspace.join("target/debug/out")));
        }
    }

    #[test]
    fn tracked_file_inside_skipped_directory_is_watched() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(workspace.join("target")).expect("create target");
        fs::write(workspace.join("target/keep.txt"), b"keep").expect("write keep");
        let config = WatchConfig {
            tracked_files: vec![PathBuf::from("target/keep.txt")],
            ..WatchConfig::default()
        };
        let set = start(&workspace, config);
        assert!(set.is_watching(&workspace.join("target")));
        if WATCH_FILES {
            assert!(set.is_watching_file(&workspace.join("target/keep.txt")));
        }
    }

    #[test]
    fn new_directory_event_adds_watches_for_its_tree() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        let mut set = start(&workspace, WatchConfig::default());
        fs::create_dir_all(workspace.join("src/a")).expect("create src/a");
        fs::write(workspace.join("src/a/file.txt"), b"file").expect("write file");
        let event =
            Event::new(EventKind::Create(CreateKind::Folder)).add_path(workspace.join("src"));
        set.on_event(&event).expect("handle event");
        assert!(set.is_watching(&workspace.join("src")));
        assert!(set.is_watching(&workspace.join("src/a")));
        if WATCH_FILES {
            assert!(set.is_watching_file(&workspace.join("src/a/file.txt")));
        }
    }

    #[test]
    fn refresh_tracked_adds_and_drops_ignored_watches() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(workspace.join("target")).expect("create target");
        fs::write(workspace.join("target/keep.txt"), b"keep").expect("write keep");
        let mut set = start(&workspace, WatchConfig::default());
        assert!(!set.is_watching(&workspace.join("target")));

        *set.filter_config.lock().expect("config") = WatchConfig {
            tracked_files: vec![PathBuf::from("target/keep.txt")],
            ..WatchConfig::default()
        };
        set.refresh_tracked().expect("refresh tracked");
        assert!(set.is_watching(&workspace.join("target")));
        if WATCH_FILES {
            assert!(set.is_watching_file(&workspace.join("target/keep.txt")));
        }

        *set.filter_config.lock().expect("config") = WatchConfig::default();
        set.refresh_tracked().expect("refresh tracked");
        assert!(!set.is_watching(&workspace.join("target")));
        if WATCH_FILES {
            assert!(!set.is_watching_file(&workspace.join("target/keep.txt")));
        }
    }

    #[test]
    fn directory_modify_event_adds_new_children_and_forgets_removed_ones() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        let mut set = start(&workspace, WatchConfig::default());
        fs::create_dir_all(workspace.join("src/a")).expect("create src/a");
        fs::write(workspace.join("src/a/file.txt"), b"file").expect("write file");
        let event = Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Any)))
            .add_path(workspace.clone());
        set.on_event(&event).expect("handle modify");
        assert!(set.is_watching(&workspace.join("src")));
        assert!(set.is_watching(&workspace.join("src/a")));
        if WATCH_FILES {
            assert!(set.is_watching_file(&workspace.join("src/a/file.txt")));
        }

        fs::remove_dir_all(workspace.join("src")).expect("remove src");
        set.on_event(&event).expect("handle modify");
        assert!(!set.is_watching(&workspace.join("src")));
        assert!(!set.is_watching(&workspace.join("src/a")));
        if WATCH_FILES {
            assert!(!set.is_watching_file(&workspace.join("src/a/file.txt")));
        }
    }
}
