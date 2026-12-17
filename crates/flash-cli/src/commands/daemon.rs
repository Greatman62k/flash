use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;
use flash_engine::{Vault, WatchConfig, WatcherHandle};

use crate::project;

const SYNC_INTERVAL: Duration = Duration::from_millis(500);
const MAX_BACKOFF_SECS: u64 = 60;

#[derive(Default)]
struct DaemonState {
    watchers: HashMap<PathBuf, WatcherHandle>,
    failures: HashMap<PathBuf, ProjectFailure>,
}

struct ProjectFailure {
    attempts: u32,
    retry_at: Instant,
}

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
    let heartbeat_home = home.clone();
    std::thread::spawn(move || {
        loop {
            if let Err(error) = project::write_daemon_heartbeat(&heartbeat_home) {
                eprintln!("flash: daemon: {error}");
            }
            std::thread::sleep(SYNC_INTERVAL);
        }
    });
    let mut state = DaemonState::default();
    loop {
        if let Err(error) = sync_watchers(&home, &mut state, Instant::now()) {
            eprintln!("flash: daemon: {error}");
        }
        std::thread::sleep(SYNC_INTERVAL);
    }
}

fn sync_watchers(home: &Path, state: &mut DaemonState, now: Instant) -> Result<()> {
    let report = project::enrolled_projects_report(home)?;
    for error in report.errors {
        eprintln!("flash: daemon: {error}");
    }
    let mut active = HashSet::new();
    for enrolled in report.projects {
        let vault_root = enrolled.vault_root.clone();
        active.insert(vault_root.clone());
        if project::is_disabled(&vault_root) {
            state.watchers.remove(&vault_root);
            state.failures.remove(&vault_root);
            continue;
        }
        if !state.watchers.contains_key(&vault_root) {
            if let Some(failure) = state.failures.get(&vault_root)
                && now < failure.retry_at
            {
                continue;
            }
            match start_watcher(home, &enrolled) {
                Ok(watcher) => {
                    state.failures.remove(&vault_root);
                    state.watchers.insert(vault_root.clone(), watcher);
                }
                Err(error) => {
                    let attempts = state
                        .failures
                        .get(&vault_root)
                        .map(|failure| failure.attempts.saturating_add(1))
                        .unwrap_or(1);
                    let delay = backoff(attempts);
                    eprintln!(
                        "flash: daemon: project {} failed: {error}; retrying in {}s",
                        enrolled.workspace.display(),
                        delay.as_secs()
                    );
                    state.failures.insert(
                        vault_root.clone(),
                        ProjectFailure {
                            attempts,
                            retry_at: now + delay,
                        },
                    );
                    continue;
                }
            }
        }
        if project::activation_requested(&vault_root) {
            let request_failed = match state.watchers.get(&vault_root) {
                Some(watcher) => watcher.request_rescan().is_err(),
                None => true,
            };
            if request_failed {
                state.watchers.remove(&vault_root);
            } else {
                let _ = project::clear_activation(&vault_root);
            }
        }
    }
    state.watchers.retain(|root, _| active.contains(root));
    state.failures.retain(|root, _| active.contains(root));
    Ok(())
}

fn start_watcher(home: &Path, enrolled: &project::EnrolledProject) -> Result<WatcherHandle> {
    let vault = Vault::open(&enrolled.vault_root)?;
    let tracked = match project::tracked_files(home, &enrolled.workspace) {
        Ok(files) => files,
        Err(error) => {
            eprintln!("flash: daemon: {}: {error}", enrolled.workspace.display());
            Vec::new()
        }
    };
    let config = WatchConfig {
        tracked_files: tracked,
        ..WatchConfig::default()
    };
    WatcherHandle::start(&vault, &enrolled.workspace, config).map_err(Into::into)
}

fn backoff(attempts: u32) -> Duration {
    let exponent = attempts.min(6);
    let seconds = (1u64 << exponent).min(MAX_BACKOFF_SECS);
    Duration::from_secs(seconds)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::thread;

    use flash_engine::history;
    use tempfile::tempdir;

    use super::*;

    #[test]
    fn broken_vault_does_not_stop_healthy_project_watcher() {
        let temp = tempdir().expect("temp dir");
        let home = temp.path().join("flash-home");
        fs::create_dir_all(&home).expect("create flash home");

        let healthy_workspace = temp.path().join("healthy");
        fs::create_dir_all(&healthy_workspace).expect("create healthy workspace");
        fs::write(healthy_workspace.join("file.txt"), b"healthy").expect("write healthy");
        let healthy_vault_root =
            project::vault_path(&home, &healthy_workspace).expect("vault path");
        let healthy_vault = Vault::create(&healthy_vault_root).expect("create healthy vault");
        project::write_workspace(&healthy_vault_root, &healthy_workspace)
            .expect("write healthy workspace");

        let broken_workspace = temp.path().join("broken");
        fs::create_dir_all(&broken_workspace).expect("create broken workspace");
        fs::write(broken_workspace.join("file.txt"), b"broken").expect("write broken");
        let broken_vault_root = project::vault_path(&home, &broken_workspace).expect("vault path");
        Vault::create(&broken_vault_root).expect("create broken vault");
        project::write_workspace(&broken_vault_root, &broken_workspace)
            .expect("write broken workspace");
        fs::remove_file(broken_vault_root.join("FORMAT")).expect("corrupt broken vault");

        let mut state = DaemonState::default();
        let now = Instant::now();
        sync_watchers(&home, &mut state, now).expect("sync");
        assert!(state.watchers.contains_key(&healthy_vault_root));
        assert!(state.failures.contains_key(&broken_vault_root));

        let started = Instant::now();
        loop {
            if !history(&healthy_vault).expect("history").is_empty() {
                break;
            }
            if started.elapsed() > Duration::from_secs(5) {
                panic!("healthy watcher did not produce a snapshot");
            }
            thread::sleep(Duration::from_millis(20));
        }

        Vault::create(&broken_vault_root).expect("repair broken vault");
        sync_watchers(&home, &mut state, now + Duration::from_secs(1)).expect("early sync");
        assert!(!state.watchers.contains_key(&broken_vault_root));
        assert!(state.failures.contains_key(&broken_vault_root));

        sync_watchers(&home, &mut state, now + Duration::from_secs(10)).expect("retry sync");
        assert!(state.watchers.contains_key(&broken_vault_root));
        assert!(!state.failures.contains_key(&broken_vault_root));
        drop(state);
    }
}
