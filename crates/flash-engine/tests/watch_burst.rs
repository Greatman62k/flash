#![forbid(unsafe_code)]

//! The watcher while the workspace is busy in ways it should ignore.

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use flash_engine::history;
use flash_engine::vault::Vault;
use flash_engine::watch::{WatchConfig, WatcherHandle, WatcherStatus};
use tempfile::tempdir;

fn config() -> WatchConfig {
    WatchConfig {
        debounce: Duration::from_millis(50),
        max_delay: Duration::from_millis(200),
        rescan_interval: Duration::from_secs(600),
        fallback_scan_interval: Duration::from_secs(600),
        heartbeat_interval: Duration::from_millis(50),
        ..WatchConfig::default()
    }
}

/// Count how often the watcher ran a save over `window`, by watching its
/// status file for a new "last checked" time.
fn saves_during(vault: &Vault, window: Duration) -> usize {
    let start = Instant::now();
    let mut last = None;
    let mut saves = 0;
    while start.elapsed() < window {
        if let Ok(Some(status)) = WatcherStatus::read(vault.root()) {
            if last.is_some_and(|seen| seen != status.last_check_ms) {
                saves += 1;
            }
            last = Some(status.last_check_ms);
        }
        thread::sleep(Duration::from_millis(2));
    }
    saves
}

#[test]
fn heavy_writing_in_a_skipped_directory_does_not_keep_the_watcher_saving() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join("target")).expect("create workspace");
    fs::write(workspace.join("lib.rs"), b"fn main() {}").expect("write lib");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let watcher = WatcherHandle::start(&vault, &workspace, config()).expect("start");
    let start = Instant::now();
    while history(&vault).unwrap_or_default().is_empty() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "no first snapshot"
        );
        thread::sleep(Duration::from_millis(20));
    }
    thread::sleep(Duration::from_millis(300));

    // A build writes into `target/` without pause for a couple of seconds,
    // and one real edit lands in the middle of it.
    let busy = Arc::new(AtomicBool::new(true));
    let writer = {
        let busy = Arc::clone(&busy);
        let target = workspace.join("target");
        thread::spawn(move || {
            let mut index = 0u64;
            while busy.load(Ordering::Relaxed) {
                let _ = fs::write(
                    target.join(format!("obj-{}.o", index % 64)),
                    index.to_le_bytes(),
                );
                index += 1;
            }
        })
    };
    thread::sleep(Duration::from_millis(100));
    fs::write(workspace.join("lib.rs"), b"fn main() { edited(); }").expect("edit");
    let saves = saves_during(&vault, Duration::from_millis(2_000));
    busy.store(false, Ordering::Relaxed);
    writer.join().expect("writer");
    watcher.stop();

    // One save for the edit is expected. A loop that treats the ignored
    // writes as work saves again and again.
    assert!(saves <= 6, "{saves} saves while only ignored paths changed");
    assert!(
        history(&vault).unwrap_or_default().len() >= 2,
        "edit not saved"
    );
}
