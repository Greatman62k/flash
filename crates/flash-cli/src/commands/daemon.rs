use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use flash_engine::{Vault, WatchConfig, WatcherHandle};

use crate::project;

pub fn run() -> u8 {
    match run_daemon() {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flash: daemon: {error}");
            1
        }
    }
}

fn run_daemon() -> Result<()> {
    let home = project::flash_home()?;
    let mut watchers: HashMap<PathBuf, WatcherHandle> = HashMap::new();
    loop {
        sync_watchers(&home, &mut watchers)?;
        std::thread::sleep(Duration::from_secs(5));
    }
}

fn sync_watchers(home: &Path, watchers: &mut HashMap<PathBuf, WatcherHandle>) -> Result<()> {
    let enrolled = project::enrolled_projects(home)?;
    let mut active = HashSet::new();
    for enrolled in enrolled {
        if project::is_disabled(&enrolled.vault_root) {
            continue;
        }
        active.insert(enrolled.vault_root.clone());
        if watchers.contains_key(&enrolled.vault_root) {
            continue;
        }
        let vault = Vault::open(&enrolled.vault_root)?;
        let tracked = project::tracked_files(home, &enrolled.workspace).unwrap_or_default();
        let config = WatchConfig {
            tracked_files: tracked,
            ..WatchConfig::default()
        };
        let watcher = WatcherHandle::start(&vault, &enrolled.workspace, config)?;
        watchers.insert(enrolled.vault_root, watcher);
    }
    watchers.retain(|vault_root, _| active.contains(vault_root));
    Ok(())
}
