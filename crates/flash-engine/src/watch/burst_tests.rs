//! How the watcher behaves under bursts of events and while idle.
//!
//! Each test names the behavior it protects. The ones that drive a save while
//! "an event arrives" hold the vault lock so the save is parked at a known
//! point, bump the event counter exactly as the notify callback would, and
//! then let the save finish.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use notify::event::{DataChange, ModifyKind};
use notify::{Event, EventKind};
use tempfile::{TempDir, tempdir};

use super::{LoopState, Message, WatchConfig, WatcherContext, WatcherHandle, events};
use crate::vault::{ObjectKind, Tree, Vault};

const DEBOUNCE: Duration = Duration::from_millis(50);
const MAX_DELAY: Duration = Duration::from_millis(200);

fn fast_config() -> WatchConfig {
    WatchConfig {
        debounce: DEBOUNCE,
        max_delay: MAX_DELAY,
        rescan_interval: Duration::from_secs(600),
        fallback_scan_interval: Duration::from_secs(600),
        heartbeat_interval: Duration::from_millis(50),
        ..WatchConfig::default()
    }
}

struct Fixture {
    _temp: TempDir,
    workspace: PathBuf,
    vault: Vault,
}

fn fixture() -> Fixture {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join("target")).expect("create workspace");
    fs::write(workspace.join("a.txt"), b"a").expect("write a");
    fs::write(workspace.join("b.txt"), b"b").expect("write b");
    fs::write(workspace.join("target/keep.txt"), b"keep").expect("write keep");
    let old = SystemTime::now() - Duration::from_secs(3600);
    for name in ["a.txt", "b.txt", "target/keep.txt"] {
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

/// A loop state whose watcher watches nothing, so the test's own reads and
/// writes raise no events and only the events the test injects exist.
fn state(fx: &Fixture) -> LoopState {
    let (tx, _rx) = mpsc::sync_channel(16);
    let mut context = context(fx, tx);
    context.watcher = Some(super::set::WatchSet::inert());
    context.scan_only = false;
    context.watch_error = None;
    LoopState::new(context)
}

fn context(fx: &Fixture, tx: SyncSender<Message>) -> WatcherContext {
    WatcherContext {
        vault: fx.vault.clone(),
        workspace: fx.workspace.clone(),
        config: fast_config(),
        filter_config: Arc::new(Mutex::new(fast_config())),
        last_error: Arc::new(Mutex::new(None)),
        watch_error_shared: Arc::new(Mutex::new(None)),
        sender: tx,
        overflow: Arc::new(AtomicBool::new(false)),
        control: Arc::default(),
        event_seq: Arc::new(AtomicU64::new(0)),
        watcher: None,
        scan_only: false,
        watch_error: None,
    }
}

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

fn modify_event(path: PathBuf) -> Event {
    Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Any))).add_path(path)
}

/// Run `state.attempt_save` while "an event arrives": the save is parked on
/// the vault lock, the counter is bumped as the notify callback does, then the
/// lock is released and the save finishes. Returns the state afterwards.
fn save_while_an_event_arrives(state: LoopState, vault: &Vault) -> LoopState {
    let event_seq = Arc::clone(&state.event_seq);
    let guard = vault.lock().expect("take vault lock");
    let worker = thread::spawn(move || {
        let mut state = state;
        state.attempt_save(Instant::now());
        state
    });
    thread::sleep(Duration::from_millis(300));
    event_seq.fetch_add(1, Ordering::Relaxed);
    drop(guard);
    worker.join().expect("save thread")
}

/// An event the way the watcher delivers it: the callback counts it as it
/// enters the queue, then the loop handles it.
fn deliver(state: &mut LoopState, event: Event) {
    state.event_seq.fetch_add(1, Ordering::Relaxed);
    state.handle(Message::Event(Ok(event)));
}

/// A started loop with one save done and a ready-to-use primed state.
fn primed(fx: &Fixture) -> LoopState {
    let mut state = state(fx);
    assert!(state.save_and_report(true, &[]));
    state.force_full_save = false;
    state.clear_pending();
    state
}

// ---------------------------------------------------------------------------
// Issue 1: activity the watcher ignores must not keep it saving.
// ---------------------------------------------------------------------------

#[test]
fn ignored_activity_during_a_save_does_not_trigger_another_full_scan() {
    let fx = fixture();
    let mut state = primed(&fx);

    fs::write(fx.workspace.join("a.txt"), b"a edited").expect("edit a");
    deliver(&mut state, modify_event(fx.workspace.join("a.txt")));
    assert!(state.pending);

    // While that save runs, a build writes into the skipped `target/`.
    let mut state = save_while_an_event_arrives(state, &fx.vault);
    state.handle(Message::Event(Ok(modify_event(
        fx.workspace.join("target/out.o"),
    ))));
    assert!(state.pending_paths.is_empty());

    // Nothing is left to save, however long the loop waits.
    thread::sleep(DEBOUNCE + Duration::from_millis(40));
    let checked = state.last_check_ms;
    state.maybe_save(Instant::now());
    assert_eq!(
        state.last_check_ms, checked,
        "a save ran although nothing but ignored paths changed"
    );
    assert!(
        !state.pending,
        "the watcher stayed pending for ignored events"
    );
}

#[test]
fn a_root_directory_event_schedules_a_full_save() {
    let fx = fixture();
    let mut state = primed(&fx);
    // kqueue reports a change inside the root on the root path itself, whose
    // relative path is empty.
    deliver(&mut state, modify_event(fx.workspace.clone()));
    assert!(state.force_full_save);
    assert!(state.pending, "a root directory event left no pending save");
}

#[test]
fn ignored_activity_keeps_the_status_honest_until_it_is_seen() {
    let fx = fixture();
    let mut state = primed(&fx);
    fs::write(fx.workspace.join("a.txt"), b"a edited").expect("edit a");
    deliver(&mut state, modify_event(fx.workspace.join("a.txt")));

    // An event that arrived during the save and has not been looked at yet
    // must not read as "protected".
    let state = save_while_an_event_arrives(state, &fx.vault);
    assert!(
        state.pending,
        "an unhandled event arrived during the save but pending was cleared"
    );
}

// ---------------------------------------------------------------------------
// Issue 2: a burst that overlaps a save keeps its debounce.
// ---------------------------------------------------------------------------

#[test]
fn a_burst_overlapping_a_save_does_not_save_once_per_event() {
    let fx = fixture();
    let mut state = primed(&fx);

    fs::write(fx.workspace.join("a.txt"), b"a edited").expect("edit a");
    deliver(&mut state, modify_event(fx.workspace.join("a.txt")));
    // The burst has been going for longer than `max_delay`.
    state.first_event = Some(
        Instant::now()
            .checked_sub(MAX_DELAY * 4)
            .expect("monotonic clock has run a while"),
    );

    let mut state = save_while_an_event_arrives(state, &fx.vault);
    let head = fx.vault.read_head().expect("head");

    // The event that arrived during the save is delivered now.
    fs::write(fx.workspace.join("b.txt"), b"b edited").expect("edit b");
    state.handle(Message::Event(Ok(modify_event(fx.workspace.join("b.txt")))));
    let checked = state.last_check_ms;
    state.maybe_save(Instant::now());
    assert_eq!(
        state.last_check_ms, checked,
        "the debounce was skipped: a save ran for one fresh event"
    );

    // Once quiet for the debounce, the change is saved.
    thread::sleep(DEBOUNCE + Duration::from_millis(40));
    state.maybe_save(Instant::now());
    assert_ne!(
        fx.vault.read_head().expect("head"),
        head,
        "b was never saved"
    );
    assert!(!state.pending);
}

// ---------------------------------------------------------------------------
// Issue 3: dropped events must lead to a full scan, not a partial one.
// ---------------------------------------------------------------------------

#[test]
fn a_full_event_queue_forces_a_full_scan() {
    let fx = fixture();
    let mut state = primed(&fx);

    // Events were dropped, so the paths waiting are not the whole story.
    state.pending_paths.insert(PathBuf::from("a.txt"));
    state.mark_pending();
    fs::write(fx.workspace.join("c.txt"), b"c").expect("write c");
    state.overflow.store(true, Ordering::Relaxed);

    state.maybe_save(Instant::now());
    thread::sleep(DEBOUNCE + Duration::from_millis(40));
    state.maybe_save(Instant::now());

    assert!(
        head_names(&fx.vault).contains(&"c.txt".to_string()),
        "a change whose event was dropped was not found"
    );
}

#[test]
fn a_tracked_file_update_survives_a_full_event_queue() {
    let fx = fixture();
    let handle = WatcherHandle::start(&fx.vault, &fx.workspace, fast_config()).expect("start");
    wait_for_head(&fx.vault);
    assert!(
        !head_names(&fx.vault).contains(&"target".to_string()),
        "target/ is skipped unless a file in it is tracked"
    );

    // Park the loop inside a save, then fill its queue.
    let guard = fx.vault.lock().expect("take vault lock");
    let filler = || Message::Event(Ok(Event::new(EventKind::Any)));
    handle.rescan_tx.try_send(filler()).expect("first filler");
    thread::sleep(Duration::from_millis(400));
    let mut queued = 0;
    loop {
        match handle.rescan_tx.try_send(filler()) {
            Ok(()) => queued += 1,
            Err(TrySendError::Full(_)) => break,
            Err(TrySendError::Disconnected(_)) => panic!("watcher stopped"),
        }
        assert!(queued < 10_000, "the queue never filled");
    }

    // The queue is full when the daemon hands over a new tracked-file list.
    handle
        .update_tracked_files(Ok(vec![PathBuf::from("target/keep.txt")]))
        .expect("update tracked files");
    drop(guard);

    let start = Instant::now();
    while !head_names(&fx.vault).contains(&"target".to_string()) {
        assert!(
            start.elapsed() < Duration::from_secs(8),
            "the tracked-file update was lost"
        );
        thread::sleep(Duration::from_millis(50));
    }
    handle.stop();
}

fn wait_for_head(vault: &Vault) {
    let start = Instant::now();
    while vault.read_head().ok().flatten().is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "no first snapshot"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

// ---------------------------------------------------------------------------
// Minor: the number of waiting paths stays bounded.
// ---------------------------------------------------------------------------

#[test]
fn waiting_paths_are_bounded_across_a_burst() {
    let fx = fixture();
    let mut state = primed(&fx);

    // Many modest events, none of which is large by itself.
    for batch in 0..40 {
        let mut event = Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Any)));
        for index in 0..50 {
            event = event.add_path(fx.workspace.join(format!("gen/{batch}/f{index}.txt")));
        }
        state.handle(Message::Event(Ok(event)));
    }

    assert!(
        state.pending_paths.len() <= 1_000,
        "{} paths are waiting",
        state.pending_paths.len()
    );
    assert!(
        state.force_full_save,
        "a burst this size should fall back to a full scan"
    );
}

// ---------------------------------------------------------------------------
// Minor: which paths react. These pin the existing behavior so the cheaper
// check cannot change it.
// ---------------------------------------------------------------------------

fn reacts(fx: &Fixture, relative: &str, config: &WatchConfig) -> bool {
    events::path_should_react(&fx.workspace.join(relative), &fx.workspace, config)
}

#[test]
fn only_paths_inside_an_existing_skipped_directory_are_ignored() {
    let fx = fixture();
    let config = fast_config();
    fs::create_dir_all(fx.workspace.join("src/target")).expect("nested target");
    fs::write(fx.workspace.join("src/target/x.o"), b"x").expect("write");
    fs::write(fx.workspace.join("build"), b"a file called build").expect("write");

    assert!(!reacts(&fx, "target", &config), "the directory itself");
    assert!(!reacts(&fx, "target/out.o", &config));
    assert!(!reacts(&fx, "target/deep/er/out.o", &config), "not on disk");
    assert!(!reacts(&fx, "src/target/x.o", &config), "nested skip dir");
    assert!(reacts(&fx, "src/lib.rs", &config));
    assert!(reacts(&fx, "src/deep/er/lib.rs", &config), "not on disk");
    assert!(
        reacts(&fx, "build", &config),
        "a file named like a skip dir"
    );
    assert!(reacts(&fx, "targets/x", &config), "only whole names match");
}

#[test]
fn enqueue_filter_skips_only_ignored_paths() {
    let fx = fixture();
    let config = fast_config();
    assert!(events::path_should_enqueue(
        &fx.workspace.join("a.txt"),
        &fx.workspace,
        &config
    ));
    assert!(!events::path_should_enqueue(
        &fx.workspace.join("target/out.o"),
        &fx.workspace,
        &config
    ));
}

#[test]
fn tracked_files_react_even_inside_skipped_directories() {
    let fx = fixture();
    let config = WatchConfig {
        tracked_files: vec![PathBuf::from("target/keep.txt")].into(),
        ..fast_config()
    };
    assert!(reacts(&fx, "target/keep.txt", &config));
    assert!(
        reacts(&fx, "target", &config),
        "an ancestor of a tracked file"
    );
    assert!(!reacts(&fx, "target/other.o", &config));
}

#[test]
fn oversized_files_do_not_react() {
    let fx = fixture();
    let config = WatchConfig {
        max_timeline_bytes: 4,
        ..fast_config()
    };
    fs::write(fx.workspace.join("big.bin"), b"0123456789").expect("write");
    assert!(!reacts(&fx, "big.bin", &config));
    assert!(reacts(&fx, "a.txt", &config));
}

// ---------------------------------------------------------------------------
// Idle: the loop sleeps until something is due instead of polling.
// ---------------------------------------------------------------------------

#[test]
fn an_idle_loop_sleeps_until_its_next_deadline() {
    let fx = fixture();
    let mut state = primed(&fx);
    state.config.heartbeat_interval = Duration::from_secs(1);
    let now = Instant::now();
    state.last_heartbeat = now;
    state.last_full_scan = now;

    let wait = state.next_wait(now);
    assert!(
        wait > Duration::from_millis(900) && wait <= Duration::from_secs(1),
        "an idle loop should sleep to the heartbeat, not poll: {wait:?}"
    );

    state.config.heartbeat_interval = Duration::from_millis(50);
    assert!(state.next_wait(now) <= Duration::from_millis(50));
}

#[test]
fn a_waiting_save_ends_the_sleep_when_it_falls_due() {
    let fx = fixture();
    let mut state = primed(&fx);
    state.config.heartbeat_interval = Duration::from_secs(1);
    let now = Instant::now();
    state.last_heartbeat = now;
    state.last_full_scan = now;

    state.mark_pending();
    assert!(state.next_wait(Instant::now()) <= DEBOUNCE);

    state.clear_pending();
    state.pending = true;
    state.retry_at = Some(now + Duration::from_millis(30));
    assert!(state.next_wait(now) <= Duration::from_millis(30));
}

#[test]
fn a_held_back_rescan_does_not_make_the_loop_spin() {
    let fx = fixture();
    let mut state = primed(&fx);
    state.config.heartbeat_interval = Duration::from_secs(1);
    let now = Instant::now();
    state.last_heartbeat = now;
    // The rescan is overdue but waits for a retry that is a while away.
    state.last_full_scan = now
        .checked_sub(Duration::from_secs(3600))
        .expect("monotonic clock has run an hour");
    state.pending = true;
    state.retry_at = Some(now + Duration::from_secs(2));

    assert!(
        state.next_wait(now) > Duration::from_millis(500),
        "the loop would wake every millisecond until the retry"
    );
}

#[test]
fn stopping_an_idle_watcher_does_not_wait_for_its_next_deadline() {
    let fx = fixture();
    let config = WatchConfig {
        heartbeat_interval: Duration::from_secs(5),
        ..fast_config()
    };
    let handle = WatcherHandle::start(&fx.vault, &fx.workspace, config).expect("start");
    wait_for_head(&fx.vault);
    thread::sleep(Duration::from_millis(300));

    let started = Instant::now();
    handle.stop();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "stop waited {:?} for the loop to wake",
        started.elapsed()
    );
}

// ---------------------------------------------------------------------------
// Requests from the handle are acted on from their flags, not the queue.
// ---------------------------------------------------------------------------

#[test]
fn a_rescan_request_is_acted_on_from_its_flag() {
    let fx = fixture();
    let mut state = primed(&fx);
    fs::write(fx.workspace.join("c.txt"), b"c").expect("write c");

    state.control.rescan.store(true, Ordering::Relaxed);
    state.take_control();

    assert!(head_names(&fx.vault).contains(&"c.txt".to_string()));
    assert!(!state.control.rescan.load(Ordering::Relaxed));
}

#[test]
fn only_the_newest_tracked_file_list_is_applied() {
    let fx = fixture();
    let mut state = primed(&fx);
    let slot = &state.control.tracked_files;
    *slot.lock().expect("lock") = Some(Ok(vec![PathBuf::from("old.txt")]));
    *slot.lock().expect("lock") = Some(Ok(vec![PathBuf::from("target/keep.txt")]));

    state.take_control();

    assert_eq!(
        state.config.tracked_files.to_vec(),
        vec![PathBuf::from("target/keep.txt")]
    );
    assert!(state.control.tracked_files.lock().expect("lock").is_none());
    assert!(state.force_full_save, "a new list needs a full scan");
}

#[test]
fn a_failed_tracked_file_refresh_is_reported_from_its_slot() {
    let fx = fixture();
    let mut state = primed(&fx);
    *state.control.tracked_files.lock().expect("lock") = Some(Err("git ls-files failed".into()));

    state.take_control();

    assert_eq!(
        state.tracked_files_error.as_deref(),
        Some("git ls-files failed")
    );
    assert!(state.degraded);
}

#[test]
fn requests_to_a_stopped_watcher_are_reported() {
    // With nothing receiving from the queue, a handle looks as it does once
    // its thread has gone.
    let (tx, rx) = mpsc::sync_channel(1);
    drop(rx);
    let orphan = WatcherHandle {
        stop: Arc::new(AtomicBool::new(true)),
        rescan_tx: tx,
        control: Arc::default(),
        join: None,
        progress: Default::default(),
        initial_check_complete: Arc::new(AtomicBool::new(false)),
        last_error: Arc::new(Mutex::new(None)),
        watch_error: Arc::new(Mutex::new(None)),
    };
    assert!(orphan.request_rescan().is_err());
    assert!(orphan.update_tracked_files(Ok(Vec::new())).is_err());
}
