use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, TryRecvError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow};
use flash_engine::progress::{self, Progress};
use flash_engine::{
    DEFAULT_RETENTION_MS, Floor, GcReport, MIN_KEPT_ACTIVE_DAYS, MIN_KEPT_SNAPSHOTS, Vault,
    WatchConfig, WatcherHandle, collect_garbage_with_floor,
};

use crate::alerts::Alerts;
use crate::backfill::Backfills;
use crate::identity;
use crate::keeper_sync::{self, Pusher};
use crate::pair;
use crate::project;
use crate::service::stall::{Part, Parts, spawn_heartbeat};
use crate::trust;

const SYNC_INTERVAL: Duration = Duration::from_millis(500);
const MAX_BACKOFF_SECS: u64 = 60;
const METADATA_ERROR_INTERVAL: Duration = Duration::from_secs(60);
const TRACKED_REFRESH_INTERVAL: Duration = Duration::from_secs(10);
const TRACKED_LOOKUP_TIMEOUT: Duration = Duration::from_secs(3);
const MOVED_SEARCH_INTERVAL: Duration = Duration::from_secs(10);
const GC_INTERVAL: Duration = Duration::from_secs(60 * 60);

type TrackedResult = std::result::Result<Vec<PathBuf>, String>;

#[derive(Default)]
struct DaemonState {
    watchers: HashMap<PathBuf, WatcherHandle>,
    /// The folder each watcher was started on.
    watched: HashMap<PathBuf, PathBuf>,
    /// When a vault whose folder is gone last had it searched for.
    searched: HashMap<PathBuf, Instant>,
    failures: HashMap<PathBuf, ProjectFailure>,
    metadata_errors: HashMap<String, Instant>,
    tracked_refreshes: HashMap<PathBuf, mpsc::Receiver<TrackedResult>>,
    last_tracked_refresh: HashMap<PathBuf, Instant>,
    gc_runs: HashMap<PathBuf, mpsc::Receiver<std::result::Result<GcReport, String>>>,
    last_gc: HashMap<PathBuf, Instant>,
    keeper_pushers: HashMap<PathBuf, Pusher>,
    alerts: Alerts,
    backfills: Backfills,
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
    let home = trust::cli_home()?;
    // Before the lock: taking it creates the file that says a daemon has run.
    let ran_before = crate::events::daemon_ran_before(&home);
    let _lock = project::acquire_daemon_lock(&home)?;
    // A marker in the system log between runs, and a check that events reach it.
    if let Err(error) = crate::syslog::mirror("daemon-start", "", "") {
        eprintln!(
            "flash: daemon: events are not being copied to the system log, so a change to events.log cannot be checked against it: {error:#}"
        );
    }
    let main_loop = Progress::default();
    let _counting = main_loop.install();
    let parts = Parts::default();
    parts.replace(vec![Part {
        project: None,
        progress: main_loop.clone(),
    }]);
    spawn_heartbeat(home.clone(), parts.clone(), SYNC_INTERVAL);
    let mut state = DaemonState::default();
    state.alerts.set_ran_before(ran_before);
    loop {
        if let Err(error) = sync_watchers(&home, &mut state, Instant::now()) {
            eprintln!("flash: daemon: {error}");
        }
        parts.replace(moving_parts(&state, &main_loop));
        progress::step();
        thread::sleep(SYNC_INTERVAL);
    }
}

fn moving_parts(state: &DaemonState, main_loop: &Progress) -> Vec<Part> {
    let mut parts = vec![Part {
        project: None,
        progress: main_loop.clone(),
    }];
    parts.extend(state.watchers.iter().map(|(vault_root, watcher)| Part {
        project: state.watched.get(vault_root).cloned(),
        progress: watcher.progress(),
    }));
    parts
}

fn sync_watchers(home: &Path, state: &mut DaemonState, now: Instant) -> Result<()> {
    let mut report = project::enrolled_projects_report(home)?;
    if track_folders(home, state, &report.projects, now) {
        report = project::enrolled_projects_report(home)?;
    }
    report_metadata_errors(state, report.errors, now);
    let trust_dir = trust::trust_dir().ok().flatten();
    state
        .alerts
        .tick(home, trust_dir.as_deref(), &report.projects, now);
    poll_tracked_refreshes(state);
    poll_gc_runs(state);

    let mut active = HashSet::new();
    for enrolled in report.projects {
        progress::step();
        let vault_root = enrolled.vault_root.clone();
        active.insert(vault_root.clone());
        if project::is_disabled(&vault_root) {
            remove_watcher(state, &vault_root);
            state.keeper_pushers.remove(&vault_root);
            continue;
        }
        if state
            .watched
            .get(&vault_root)
            .is_some_and(|path| *path != enrolled.workspace)
        {
            remove_watcher(state, &vault_root);
        }
        if state
            .watchers
            .get(&vault_root)
            .is_some_and(|watcher| !watcher.is_running())
        {
            eprintln!(
                "flash: daemon: watcher for {} stopped; restarting",
                enrolled.workspace.display()
            );
            remove_watcher(state, &vault_root);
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
                    state
                        .watched
                        .insert(vault_root.clone(), enrolled.workspace.clone());
                    // The watcher already read tracked files at startup; avoid an
                    // immediate duplicate refresh in the next sync pass.
                    state.last_tracked_refresh.insert(vault_root.clone(), now);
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
        sync_keeper(state, &vault_root, &enrolled.workspace)?;
        if project::activation_requested(&vault_root) {
            let failed = match state.watchers.get(&vault_root) {
                Some(watcher) => watcher.request_rescan().is_err(),
                None => true,
            };
            if failed {
                remove_watcher(state, &vault_root);
            } else {
                let _ = project::clear_activation(&vault_root);
            }
        }
        let due = state
            .last_tracked_refresh
            .get(&vault_root)
            .is_none_or(|last| now.duration_since(*last) >= TRACKED_REFRESH_INTERVAL);
        if due && !state.tracked_refreshes.contains_key(&vault_root) {
            spawn_tracked_refresh(state, home, &vault_root, &enrolled.workspace, now);
        }
        // Cleanup waits: what has been copied so far is in no snapshot yet.
        let copying = state.backfills.tick(&vault_root, &enrolled.workspace, now);
        let initial_check_complete = state
            .watchers
            .get(&vault_root)
            .is_some_and(WatcherHandle::initial_check_complete);
        if initial_check_complete
            && !copying
            && gc_due(state.last_gc.get(&vault_root).copied(), now)
            && !state.gc_runs.contains_key(&vault_root)
        {
            spawn_gc(state, home, &vault_root, now);
        }
    }
    collect_home_files(home, state, &mut active, now);
    let inactive: Vec<PathBuf> = state
        .watchers
        .keys()
        .filter(|root| !active.contains(*root))
        .cloned()
        .collect();
    for root in inactive {
        remove_watcher(state, &root);
    }
    state.failures.retain(|root, _| active.contains(root));
    state.gc_runs.retain(|root, _| active.contains(root));
    state.last_gc.retain(|root, _| active.contains(root));
    state.keeper_pushers.retain(|root, _| active.contains(root));
    state.searched.retain(|root, _| active.contains(root));
    Ok(())
}

fn sync_keeper(state: &mut DaemonState, vault_root: &Path, workspace: &Path) -> Result<()> {
    match keeper_sync::endpoint(vault_root) {
        Ok(Some(_)) => {}
        Ok(None) => {
            state.keeper_pushers.remove(vault_root);
            return Ok(());
        }
        Err(_) => return Ok(()),
    }
    let latest = Vault::open(vault_root)?.read_head()?;
    let recreate = state
        .keeper_pushers
        .get(vault_root)
        .is_none_or(|pusher| !pusher.watches(workspace));
    if recreate {
        state.keeper_pushers.remove(vault_root);
        state.keeper_pushers.insert(
            vault_root.to_path_buf(),
            Pusher::start(vault_root, workspace)?,
        );
    }
    if let Some(snapshot) = latest
        && let Some(pusher) = state.keeper_pushers.get_mut(vault_root)
    {
        pusher.submit(snapshot);
    }
    Ok(())
}

/// Store missing folder identities and follow renames. Returns whether any
/// project moved. A failure is reported and does not stop the other projects.
fn track_folders(
    home: &Path,
    state: &mut DaemonState,
    projects: &[project::EnrolledProject],
    now: Instant,
) -> bool {
    let mut search = Vec::new();
    for enrolled in projects {
        let vault_root = &enrolled.vault_root;
        let due = state
            .searched
            .get(vault_root)
            .is_none_or(|last| now.duration_since(*last) >= MOVED_SEARCH_INTERVAL);
        if !due {
            continue;
        }
        let lost = identity::backfill(vault_root, &enrolled.workspace)
            .and_then(|()| Ok(identity::lost(vault_root)?.is_some()));
        match lost {
            Ok(false) => continue,
            Ok(true) => search.push(vault_root.as_path()),
            Err(error) => eprintln!(
                "flash: daemon: could not check whether {} moved: {error:#}",
                enrolled.workspace.display()
            ),
        }
        state.searched.insert(vault_root.clone(), now);
    }
    let followed = identity::follow_beside(home, search);
    for error in followed.errors {
        eprintln!("flash: daemon: could not follow a moved project: {error:#}");
    }
    followed.moved
}

fn report_metadata_errors(state: &mut DaemonState, errors: Vec<String>, now: Instant) {
    let mut seen = HashSet::new();
    for error in errors {
        seen.insert(error.clone());
        if should_report_metadata_error(state, &error, now) {
            eprintln!("flash: daemon: {error}");
            state.metadata_errors.insert(error, now);
        }
    }
    state
        .metadata_errors
        .retain(|error, _| seen.contains(error));
}

fn should_report_metadata_error(state: &DaemonState, error: &str, now: Instant) -> bool {
    state
        .metadata_errors
        .get(error)
        .is_none_or(|last| now.duration_since(*last) >= METADATA_ERROR_INTERVAL)
}

fn poll_tracked_refreshes(state: &mut DaemonState) {
    let roots: Vec<PathBuf> = state.tracked_refreshes.keys().cloned().collect();
    for root in roots {
        let outcome = match state.tracked_refreshes.get(&root).map(|rx| rx.try_recv()) {
            Some(Ok(result)) => Some(result),
            Some(Err(TryRecvError::Empty)) | None => None,
            Some(Err(TryRecvError::Disconnected)) => {
                Some(Err("tracked-file refresh stopped".to_string()))
            }
        };
        let Some(result) = outcome else {
            continue;
        };
        state.tracked_refreshes.remove(&root);
        if let Some(watcher) = state.watchers.get(&root) {
            let _ = watcher.update_tracked_files(result);
        }
    }
}

fn poll_gc_runs(state: &mut DaemonState) {
    let roots: Vec<PathBuf> = state.gc_runs.keys().cloned().collect();
    for root in roots {
        let outcome = match state.gc_runs.get(&root).map(|rx| rx.try_recv()) {
            Some(Ok(result)) => Some(result),
            Some(Err(TryRecvError::Empty)) | None => None,
            Some(Err(TryRecvError::Disconnected)) => {
                Some(Err("garbage collection stopped".to_string()))
            }
        };
        let Some(result) = outcome else {
            continue;
        };
        state.gc_runs.remove(&root);
        if let Err(error) = result {
            eprintln!(
                "flash: daemon: garbage collection for {} failed: {error}",
                root.display()
            );
        }
    }
}

/// Copies of files expire like snapshots, though no project lists them.
fn collect_home_files(
    home: &Path,
    state: &mut DaemonState,
    active: &mut HashSet<PathBuf>,
    now: Instant,
) {
    for store in crate::home_files::STORES {
        let copies = home.join(store.dir());
        if !copies.is_dir() {
            continue;
        }
        active.insert(copies.clone());
        if gc_due(state.last_gc.get(&copies).copied(), now) && !state.gc_runs.contains_key(&copies)
        {
            spawn_gc(state, home, &copies, now);
        }
    }
}

fn gc_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|last| now.duration_since(last) >= GC_INTERVAL)
}

fn spawn_gc(state: &mut DaemonState, home: &Path, vault_root: &Path, now: Instant) {
    let (tx, rx) = mpsc::channel();
    let root = vault_root.to_path_buf();
    let home = home.to_path_buf();
    thread::spawn(move || {
        let _ = tx.send(collect_with_pair_roots(&home, &root, current_time_ms()));
    });
    state.gc_runs.insert(vault_root.to_path_buf(), rx);
    state.last_gc.insert(vault_root.to_path_buf(), now);
}

/// Collect one vault, keeping the partner snapshots that pair records in
/// other vaults name, then drop this vault's own records whose snapshot is
/// gone. If the pair records cannot be read the pass is skipped: collecting
/// without them could remove a snapshot a worktree undo needs.
fn collect_with_pair_roots(home: &Path, root: &Path, now_ms: u64) -> Result<GcReport, String> {
    let keep = pair::partner_snapshots_for(home, root).map_err(|error| {
        format!("could not read pair records, so nothing was collected: {error:#}")
    })?;
    let vault = Vault::open(root).map_err(|error| error.to_string())?;
    // `open` leaves stored objects alone, so check them all here.
    vault.harden().map_err(|error| error.to_string())?;
    let report = collect_garbage_with_floor(
        &vault,
        now_ms,
        DEFAULT_RETENTION_MS,
        &keep,
        Floor {
            snapshots: MIN_KEPT_SNAPSHOTS,
            active_days: MIN_KEPT_ACTIVE_DAYS,
        },
    )
    .map_err(|error| error.to_string())?;
    pair::prune_records(root).map_err(|error| format!("{error:#}"))?;
    Ok(report)
}

fn current_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn spawn_tracked_refresh(
    state: &mut DaemonState,
    home: &Path,
    vault_root: &Path,
    workspace: &Path,
    now: Instant,
) {
    let (tx, rx) = mpsc::channel();
    let home = home.to_path_buf();
    let workspace = workspace.to_path_buf();
    thread::spawn(move || {
        let result =
            project::timeline_keep_files(&home, &workspace).map_err(|error| error.to_string());
        let _ = tx.send(result);
    });
    state.tracked_refreshes.insert(vault_root.to_path_buf(), rx);
    state
        .last_tracked_refresh
        .insert(vault_root.to_path_buf(), now);
}

fn remove_watcher(state: &mut DaemonState, vault_root: &Path) {
    if let Some(watcher) = state.watchers.remove(vault_root) {
        thread::spawn(move || watcher.stop());
    }
    state.watched.remove(vault_root);
    state.failures.remove(vault_root);
    state.tracked_refreshes.remove(vault_root);
    state.last_tracked_refresh.remove(vault_root);
}

fn start_watcher(home: &Path, enrolled: &project::EnrolledProject) -> Result<WatcherHandle> {
    let vault = Vault::open(&enrolled.vault_root)?;
    let (tracked_files, tracked_files_error) =
        match tracked_files_with_timeout(home, &enrolled.workspace) {
            Ok(files) => (files, None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
    let config = WatchConfig {
        tracked_files: tracked_files.into(),
        tracked_files_error,
        ..WatchConfig::default()
    };
    WatcherHandle::start(&vault, &enrolled.workspace, config).map_err(Into::into)
}

fn tracked_files_with_timeout(home: &Path, workspace: &Path) -> Result<Vec<PathBuf>> {
    let (tx, rx) = mpsc::sync_channel(1);
    let home = home.to_path_buf();
    let workspace = workspace.to_path_buf();
    let display = workspace.clone();
    thread::spawn(move || {
        let _ = tx.send(project::timeline_keep_files(&home, &workspace));
    });
    rx.recv_timeout(TRACKED_LOOKUP_TIMEOUT)
        .map_err(|_| anyhow!("timed out reading tracked files in {}", display.display()))?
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

    /// For waits that depend on a watcher's first check. On Linux that check
    /// flushes the whole filesystem first, which can take many seconds right
    /// after a build. Only a hung watcher should reach this.
    const FIRST_CHECK_TIMEOUT: Duration = Duration::from_secs(60);

    #[test]
    fn daemon_lock_prevents_a_second_instance() {
        let temp = tempdir().expect("temp dir");
        let home = temp.path().join("flash-home");
        let _first = project::acquire_daemon_lock(&home).expect("first lock");
        let second = project::acquire_daemon_lock(&home);
        assert!(second.is_err(), "second daemon lock should fail");
    }

    #[test]
    fn a_renamed_project_gets_a_watcher_at_its_new_path() {
        let temp = tempdir().expect("temp dir");
        let home = temp.path().join("flash-home");
        let old = temp.path().join("workspace");
        fs::create_dir_all(&old).expect("create workspace");
        let vault_root = project::vault_path(&home, &old).expect("vault path");
        Vault::create(&vault_root).expect("create vault");
        project::write_workspace(&vault_root, &old).expect("write workspace");
        let mut state = DaemonState::default();
        sync_watchers(&home, &mut state, Instant::now()).expect("first pass");

        let new = temp.path().join("renamed");
        fs::rename(&old, &new).expect("rename");
        let new = fs::canonicalize(new).expect("canonical");
        assert_eq!(
            project::vault_path(&home, &new).expect("rebind"),
            vault_root
        );
        sync_watchers(&home, &mut state, Instant::now()).expect("second pass");

        assert_eq!(state.watched.get(&vault_root), Some(&new));
    }

    /// An enrolled folder, its Flash home and its vault.
    fn enrolled_folder(base: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let base = fs::canonicalize(base).expect("canonical");
        let home = base.join("flash-home");
        let workspace = base.join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        let vault_root = project::vault_path(&home, &workspace).expect("vault path");
        Vault::create(&vault_root).expect("create vault");
        project::write_workspace(&vault_root, &workspace).expect("write workspace");
        (home, workspace, vault_root)
    }

    #[test]
    fn a_vault_from_an_earlier_version_learns_its_folder_from_the_daemon() {
        let temp = tempdir().expect("temp dir");
        let (home, _, vault_root) = enrolled_folder(temp.path());
        let _ = fs::remove_file(vault_root.join("IDENTITY"));

        sync_watchers(&home, &mut DaemonState::default(), Instant::now()).expect("sync");

        assert!(vault_root.join("IDENTITY").is_file());
    }

    #[test]
    fn the_daemon_follows_a_rename_beside_the_old_path() {
        let temp = tempdir().expect("temp dir");
        let (home, old, vault_root) = enrolled_folder(temp.path());
        let new = old.with_file_name("renamed");
        fs::rename(&old, &new).expect("rename");
        fs::create_dir(&old).expect("new folder at the old path");
        let mut state = DaemonState::default();

        sync_watchers(&home, &mut state, Instant::now()).expect("sync");

        assert_eq!(state.watched.get(&vault_root), Some(&new));
    }

    #[test]
    fn collection_is_skipped_when_a_pair_record_cannot_be_read() {
        let temp = tempdir().expect("temp dir");
        let home = temp.path().join("flash-home");
        let main_vault = home.join("projects").join("aaaa");
        let worktree_pairs = home.join("projects").join("bbbb").join(pair::DIR);
        fs::create_dir_all(&worktree_pairs).expect("pair dir");
        Vault::create(&main_vault).expect("create vault");
        fs::write(worktree_pairs.join("c".repeat(64)), b"{ damaged").expect("damaged record");

        let error = collect_with_pair_roots(&home, &main_vault, 0).expect_err("must not collect");
        assert!(error.contains("nothing was collected"), "{error}");
        assert!(error.contains("pair record"), "{error}");
    }

    #[test]
    fn a_forward_clock_jump_does_not_empty_the_history() {
        let temp = tempdir().expect("temp dir");
        let home = temp.path().join("flash-home");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        let root = home.join("projects").join("aaaa");
        let vault = Vault::create(&root).expect("create vault");
        for index in 0..4 {
            fs::write(workspace.join("file.txt"), format!("v{index}")).expect("write");
            let kind = flash_engine::SnapshotKind::Auto;
            flash_engine::checkpoint(&vault, &workspace, kind, None).expect("checkpoint");
        }

        collect_with_pair_roots(&home, &root, u64::MAX).expect("collect");

        assert_eq!(history(&vault).expect("history").len(), 4);
    }

    #[test]
    fn metadata_errors_are_rate_limited() {
        let mut state = DaemonState::default();
        let now = Instant::now();
        assert!(should_report_metadata_error(
            &state,
            "broken WORKSPACE",
            now
        ));
        state
            .metadata_errors
            .insert("broken WORKSPACE".to_string(), now);
        assert!(!should_report_metadata_error(
            &state,
            "broken WORKSPACE",
            now + Duration::from_secs(1)
        ));
        assert!(should_report_metadata_error(
            &state,
            "broken WORKSPACE",
            now + METADATA_ERROR_INTERVAL
        ));
    }

    #[test]
    fn daemon_schedules_garbage_collection() {
        let temp = tempdir().expect("temp dir");
        let home = temp.path().join("flash-home");
        fs::create_dir_all(&home).expect("create flash home");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::write(workspace.join("file.txt"), b"old").expect("write old");
        let vault_root = project::vault_path(&home, &workspace).expect("vault path");
        let vault = Vault::create(&vault_root).expect("create vault");
        project::write_workspace(&vault_root, &workspace).expect("write workspace");

        let built = flash_engine::build_snapshot(
            &vault,
            &workspace,
            flash_engine::SnapshotKind::Auto,
            None,
        )
        .expect("build old snapshot");
        let old = flash_engine::Snapshot {
            root: built.root_tree,
            parent: None,
            time_ms: 0,
            kind: flash_engine::SnapshotKind::Auto,
            label: None,
        };
        let old_id = vault.put_snapshot(&old).expect("put old snapshot");
        flash_engine::commit_snapshot(&vault, old_id).expect("commit old snapshot");
        let mut parent = old_id;
        for index in 1..100 {
            // Ten snapshots a day, so day 0 is older than the active days kept.
            let filler = flash_engine::Snapshot {
                parent: Some(parent),
                time_ms: index / 10 * 24 * 60 * 60 * 1000,
                ..old.clone()
            };
            parent = vault.put_snapshot(&filler).expect("put filler");
            flash_engine::commit_snapshot(&vault, parent).expect("commit filler");
        }
        fs::write(workspace.join("file.txt"), b"latest").expect("write latest");
        let latest =
            flash_engine::checkpoint(&vault, &workspace, flash_engine::SnapshotKind::Auto, None)
                .expect("latest snapshot");

        let mut state = DaemonState::default();
        sync_watchers(&home, &mut state, Instant::now()).expect("sync");
        let started = Instant::now();
        while vault.read_snapshot(old_id).is_ok() {
            if started.elapsed() > FIRST_CHECK_TIMEOUT {
                panic!("daemon did not collect the expired snapshot");
            }
            sync_watchers(&home, &mut state, Instant::now()).expect("sync while collection is due");
            thread::sleep(Duration::from_millis(20));
        }
        assert!(vault.read_snapshot(latest).is_ok());
        drop(state);
    }

    #[test]
    fn daemon_waits_for_the_watchers_first_check_before_garbage_collection() {
        let temp = tempdir().expect("temp dir");
        let home = temp.path().join("flash-home");
        fs::create_dir_all(&home).expect("create flash home");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::write(workspace.join("file.txt"), b"first snapshot").expect("write workspace");
        let vault_root = project::vault_path(&home, &workspace).expect("vault path");
        let vault = Vault::create(&vault_root).expect("create vault");
        project::write_workspace(&vault_root, &workspace).expect("write workspace marker");

        let lock = vault
            .lock()
            .expect("hold vault lock during first watcher check");
        let mut state = DaemonState::default();
        sync_watchers(&home, &mut state, Instant::now()).expect("start watcher");
        assert!(state.watchers.contains_key(&vault_root));
        let collection_started_early = state.gc_runs.contains_key(&vault_root);

        drop(lock);
        assert!(
            !collection_started_early,
            "garbage collection must wait for the watcher's first check"
        );
        let started = Instant::now();
        loop {
            let initial_check_complete = state
                .watchers
                .get(&vault_root)
                .is_some_and(WatcherHandle::initial_check_complete);
            let first_snapshot_exists = !history(&vault).expect("history").is_empty();
            if initial_check_complete && first_snapshot_exists {
                break;
            }
            assert!(
                started.elapsed() <= FIRST_CHECK_TIMEOUT,
                "healthy watcher did not finish its first check and snapshot"
            );
            thread::sleep(Duration::from_millis(20));
        }
        sync_watchers(&home, &mut state, Instant::now()).expect("schedule collection after check");
        assert!(state.gc_runs.contains_key(&vault_root));
        drop(state);
    }

    #[test]
    fn gc_is_due_at_start_and_after_the_interval() {
        let now = Instant::now();
        assert!(gc_due(None, now));
        assert!(!gc_due(
            Some(now),
            now + GC_INTERVAL - Duration::from_secs(1)
        ));
        assert!(gc_due(Some(now), now + GC_INTERVAL));
    }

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
            if started.elapsed() > FIRST_CHECK_TIMEOUT {
                let status = flash_engine::watch::WatcherStatus::read(&healthy_vault_root);
                panic!("healthy watcher did not produce a snapshot; status: {status:?}");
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
