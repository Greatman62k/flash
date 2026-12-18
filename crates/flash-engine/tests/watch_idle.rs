//! The real watcher, left alone, must do nothing.
//!
//! A save reads every file it looks at. If the backend reports those reads as
//! workspace activity, each save schedules the next one and the watcher loops
//! forever with no edit anywhere, burning a core's worth of scanning. Saves of
//! an unchanged workspace store nothing, so the history stays flat and only
//! the watcher's own record of when it last checked gives the loop away.

#![forbid(unsafe_code)]
#![cfg(target_os = "linux")]

use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use flash_engine::history;
use flash_engine::vault::Vault;
use flash_engine::watch::{WatchConfig, WatcherHandle, WatcherStatus};
use tempfile::tempdir;

const FILES: usize = 300;
const SETTLE_QUIET: Duration = Duration::from_millis(1_500);
const SETTLE_LIMIT: Duration = Duration::from_secs(15);
const IDLE: Duration = Duration::from_secs(6);

fn last_check_ms(vault: &Vault) -> u64 {
    WatcherStatus::read(vault.root())
        .ok()
        .flatten()
        .map_or(0, |status| status.last_check_ms)
}

#[test]
fn idle_watcher_does_not_save_in_a_loop() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    for index in 0..FILES {
        let dir = workspace.join(format!("d{}", index / 50));
        fs::create_dir_all(&dir).expect("create directory");
        fs::write(dir.join(format!("f{index}.txt")), vec![b'x'; 512]).expect("write file");
    }
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");

    // The engine's own settings: this is what runs all day.
    let watcher =
        WatcherHandle::start(&vault, &workspace, WatchConfig::default()).expect("start watcher");

    let started = Instant::now();
    while history(&vault).map_or(0, |entries| entries.len()) == 0 {
        assert!(
            started.elapsed() < SETTLE_LIMIT,
            "no first snapshot after {SETTLE_LIMIT:?}"
        );
        thread::sleep(Duration::from_millis(50));
    }

    // Startup may check more than once. Wait for the checks to stop.
    let mut checked = last_check_ms(&vault);
    let mut quiet_since = Instant::now();
    while quiet_since.elapsed() < SETTLE_QUIET {
        assert!(
            started.elapsed() < SETTLE_LIMIT,
            "the watcher was still checking {SETTLE_LIMIT:?} after it started: \
             with no edit anywhere, it is saving in a loop"
        );
        thread::sleep(Duration::from_millis(100));
        let now = last_check_ms(&vault);
        if now != checked {
            checked = now;
            quiet_since = Instant::now();
        }
    }

    thread::sleep(IDLE);
    let after = last_check_ms(&vault);
    watcher.stop();
    assert_eq!(
        after, checked,
        "the watcher checked the workspace again during {IDLE:?} with no edit: \
         its own reads are being reported as activity"
    );
}
