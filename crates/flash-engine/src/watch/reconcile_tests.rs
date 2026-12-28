//! When the watcher goes full and when it stays incremental.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use tempfile::{TempDir, tempdir};

use notify::event::{DataChange, ModifyKind};
use notify::{Event, EventKind};

use super::{
    LoopState, Message, WatchConfig, WatcherContext, create_watcher, is_transient_save_failure,
    run_watcher,
};
use crate::error::Error;
use crate::vault::{ObjectKind, Tree, Vault};

struct Fixture {
    _temp: TempDir,
    workspace: PathBuf,
    vault: Vault,
}

fn fixture() -> Fixture {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("a.txt"), b"a").expect("write a");
    fs::write(workspace.join("b.txt"), b"b").expect("write b");
    let old = SystemTime::now() - Duration::from_secs(3600);
    for name in ["a.txt", "b.txt"] {
        fs::File::options()
            .write(true)
            .open(workspace.join(name))
            .expect("open")
            .set_modified(old)
            .expect("age file");
    }
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    Fixture {
        _temp: temp,
        workspace,
        vault,
    }
}

fn context(fx: &Fixture, tx: SyncSender<Message>) -> WatcherContext {
    let overflow = Arc::new(AtomicBool::new(false));
    let event_seq = Arc::new(AtomicU64::new(0));
    let filter_config = Arc::new(Mutex::new(WatchConfig::default()));
    let (watcher, watch_error) = create_watcher(
        &fx.workspace,
        tx.clone(),
        Arc::clone(&overflow),
        Arc::clone(&event_seq),
        Arc::clone(&filter_config),
    );
    let scan_only = watcher.is_none();
    WatcherContext {
        vault: fx.vault.clone(),
        workspace: fx.workspace.clone(),
        config: WatchConfig::default(),
        filter_config,
        last_error: Arc::new(Mutex::new(None)),
        watch_error_shared: Arc::new(Mutex::new(watch_error.clone())),
        sender: tx,
        overflow,
        control: Arc::default(),
        event_seq,
        watcher,
        scan_only,
        watch_error,
    }
}

fn state(fx: &Fixture) -> LoopState {
    let (tx, _rx) = mpsc::sync_channel(16);
    LoopState::new(context(fx, tx))
}

/// Names in the newest snapshot's root tree.
fn head_names(vault: &Vault) -> Vec<String> {
    let head = vault.read_head().expect("head").expect("a snapshot exists");
    let root = vault.read_snapshot(head).expect("snapshot").root;
    let bytes = vault.read_object(ObjectKind::Tree, root).expect("tree");
    Tree::decode(&bytes)
        .expect("decode")
        .entries()
        .iter()
        .map(|entry| String::from_utf8_lossy(entry.name()).into_owned())
        .collect()
}

fn long_ago() -> Instant {
    Instant::now()
        .checked_sub(Duration::from_secs(3600))
        .expect("monotonic clock has run for an hour")
}

#[test]
fn the_periodic_rescan_is_full_even_while_event_paths_wait() {
    let fx = fixture();
    let mut state = state(&fx);
    assert!(state.save_and_report(true, &[]));
    state.force_full_save = false;

    // Changed out of band: no event path names it.
    fs::write(fx.workspace.join("c.txt"), b"c").expect("write c");
    state.pending_paths.insert(PathBuf::from("a.txt"));
    state.last_full_scan = long_ago();

    state.maybe_rescan(Instant::now(), Duration::from_secs(600));

    assert!(head_names(&fx.vault).contains(&"c.txt".to_string()));
    assert!(state.pending_paths.is_empty());
}

#[test]
fn incremental_saves_do_not_postpone_the_periodic_rescan() {
    let fx = fixture();
    let mut state = state(&fx);
    assert!(state.save_and_report(true, &[]));
    state.force_full_save = false;
    let stamp = long_ago();
    state.last_full_scan = stamp;

    fs::write(fx.workspace.join("a.txt"), b"a changed").expect("edit a");
    state.pending_paths.insert(PathBuf::from("a.txt"));
    state.attempt_save(Instant::now());

    assert_eq!(state.last_full_scan, stamp, "an incremental save moved it");
    // Not in the incremental snapshot yet, so only a full scan can add it.
    fs::write(fx.workspace.join("c.txt"), b"c").expect("write c");
    state.maybe_rescan(Instant::now(), Duration::from_secs(600));
    assert!(head_names(&fx.vault).contains(&"c.txt".to_string()));
    assert!(state.last_full_scan > stamp);
}

#[test]
fn a_full_scan_resets_the_clock() {
    let fx = fixture();
    let mut state = state(&fx);
    assert!(state.save_and_report(true, &[]));
    state.last_full_scan = long_ago();
    state.force_full_save = true;
    let before = Instant::now();
    state.attempt_save(before);
    assert_eq!(state.last_full_scan, before);
}

#[test]
fn only_a_changing_workspace_keeps_the_retry_incremental() {
    let path = PathBuf::from("f");
    assert!(is_transient_save_failure(&Error::WorkspaceChanged {
        path: path.clone()
    }));
    assert!(is_transient_save_failure(&Error::UnstableFile {
        path: path.clone()
    }));
    assert!(!is_transient_save_failure(&Error::InvalidWorkspace {
        path,
        reason: "x"
    }));
}

#[test]
fn a_rescan_that_finds_nothing_leaves_both_cache_files_alone() {
    let fx = fixture();
    // Past the racy window: ctime cannot be aged the way the fixture ages mtime.
    thread::sleep(Duration::from_millis(1_100));
    let mut state = state(&fx);
    assert!(state.save_and_report(true, &[]));
    // The first rescan after objects are written re-records their fingerprints
    // once (their metadata moves right after the write); later ones are quiet.
    assert!(state.save_and_report(true, &[]));
    let inode = |name: &str| fs::metadata(fx.vault.root().join(name)).map(|m| m.ino());
    let cache = inode("cache").expect("stat cache saved");
    let verified = inode("VERIFIED").expect("verified record saved");

    assert!(state.save_and_report(true, &[]));

    assert_eq!(
        inode("cache").expect("cache"),
        cache,
        "stat cache rewritten"
    );
    assert_eq!(
        inode("VERIFIED").expect("verified"),
        verified,
        "VERIFIED rewritten"
    );
}

#[test]
fn an_incremental_save_leaves_the_verified_file_to_the_next_tick() {
    let fx = fixture();
    let mut state = state(&fx);
    assert!(state.save_and_report(true, &[]));
    state.force_full_save = false;
    let record = fx.vault.root().join("VERIFIED");
    let before = fs::metadata(&record).expect("saved by the full save").ino();

    fs::write(fx.workspace.join("a.txt"), b"a changed").expect("edit a");
    state.pending_paths.insert(PathBuf::from("a.txt"));
    state.attempt_save(Instant::now());

    let after = fs::metadata(&record).expect("record exists").ino();
    assert_eq!(before, after, "VERIFIED was rewritten by the save");
    state.maybe_flush_cache(Instant::now() + crate::vault::shared_cache::FLUSH_INTERVAL);
    let bytes = fs::read(&record).expect("verified record");
    let edited = crate::types::ObjectId::from_content(b"a changed");
    assert!(
        bytes.windows(32).any(|window| window == edited.as_bytes()),
        "new object never written"
    );
}

fn wait_for_snapshots(vault: &Vault, minimum: usize) {
    let start = Instant::now();
    while crate::history::history(vault).unwrap_or_default().len() < minimum {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for {minimum} snapshots"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn stopping_the_loop_writes_the_verified_record_it_was_holding() {
    let fx = fixture();
    let (tx, rx) = mpsc::sync_channel(16);
    let mut context = context(&fx, tx.clone());
    // A live watcher reports the loop's own reads (opening the workspace root
    // among them), which force full saves. One that watches nothing keeps
    // coverage intact and leaves the single event below as the only trigger.
    context.watcher = Some(super::set::WatchSet::inert());
    context.scan_only = false;
    context.watch_error = None;
    // Registering the first watch already queued an event for the root.
    while rx.recv_timeout(Duration::from_millis(100)).is_ok() {}
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let initial_check_complete = Arc::new(AtomicBool::new(false));
    let worker = thread::spawn(move || run_watcher(context, rx, flag, initial_check_complete));
    wait_for_snapshots(&fx.vault, 1);

    // One edit event takes the incremental path; far less than the flush
    // interval passes before the loop is stopped.
    fs::write(fx.workspace.join("a.txt"), b"a edited").expect("edit a");
    let event = Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Any)))
        .add_path(fx.workspace.join("a.txt"));
    tx.send(Message::Event(Ok(event))).expect("send event");
    wait_for_snapshots(&fx.vault, 2);
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    worker.join().expect("watcher thread");

    let bytes = fs::read(fx.vault.root().join("VERIFIED")).expect("verified record");
    let edited = crate::types::ObjectId::from_content(b"a edited");
    assert!(
        bytes.windows(32).any(|window| window == edited.as_bytes()),
        "new object never written"
    );
}

fn recreated_directory_state() -> (Fixture, LoopState, PathBuf) {
    let fx = fixture();
    let bulk = fx.workspace.join("bulk");
    fs::create_dir_all(bulk.join("old")).expect("create bulk");
    fs::write(bulk.join("old/file.txt"), b"old").expect("write old");
    let mut state = state(&fx);
    assert!(state.is_watching(&bulk), "bulk should be watched at start");
    assert!(state.save_and_report(true, &[]));
    state.force_full_save = false;

    // A restore deletes and recreates bulk/ while the event queue overflows,
    // so no create event reaches WatchSet and its watch is stale.
    fs::remove_dir_all(&bulk).expect("remove bulk");
    fs::create_dir_all(bulk.join("new")).expect("recreate bulk");
    fs::write(bulk.join("new/file.txt"), b"new").expect("write new");
    assert!(
        !state.is_watching(&bulk.join("new")),
        "the old watch set must not know the recreated child yet"
    );
    (fx, state, bulk)
}

#[test]
fn an_overflow_full_scan_rearms_watches_for_recreated_directories() {
    let (_fx, mut state, bulk) = recreated_directory_state();
    state.overflow.store(true, Ordering::Relaxed);
    state.maybe_save(Instant::now());
    assert!(state.force_full_save, "overflow must force a full scan");
    state.attempt_save(Instant::now());
    assert!(
        state.is_watching(&bulk.join("new")),
        "watches were not rebuilt after an overflow-triggered full scan"
    );
}

#[test]
fn a_periodic_rescan_rearms_watches_for_recreated_directories() {
    let (_fx, mut state, bulk) = recreated_directory_state();
    state.last_full_scan = long_ago();
    state.last_watch_repair = long_ago();
    state.maybe_rescan(Instant::now(), Duration::from_secs(600));
    assert!(
        state.is_watching(&bulk.join("new")),
        "watches were not rebuilt after the periodic rescan"
    );
}
