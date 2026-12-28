#![forbid(unsafe_code)]

use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use flash_engine::status::project_status;
use flash_engine::vault::Vault;
use flash_engine::watch::{WatchConfig, WatcherHandle, WatcherStatus};
use tempfile::tempdir;

#[test]
fn s11_status_never_says_protected_without_a_fresh_watcher() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");

    assert!(
        !project_status(&vault, 10_000, 5_000)
            .expect("status")
            .protected
    );

    let fresh = WatcherStatus {
        pid: 1,
        updated_ms: 10_000,
        last_check_ms: 10_000,
        last_snapshot_ms: Some(10_000),
        last_capture_ms: Some(10_000),
        last_reconcile_ms: Some(10_000),
        ..WatcherStatus::default()
    };
    fresh.write(vault.root()).expect("write fresh status");
    assert!(
        project_status(&vault, 10_000, 5_000)
            .expect("status")
            .protected
    );

    let stale = WatcherStatus {
        updated_ms: 1_000,
        ..fresh.clone()
    };
    stale.write(vault.root()).expect("write stale status");
    assert!(
        !project_status(&vault, 10_000, 5_000)
            .expect("status")
            .protected
    );

    let errored = WatcherStatus {
        error: Some("save failed".to_string()),
        ..fresh
    };
    errored.write(vault.root()).expect("write error status");
    assert!(
        !project_status(&vault, 10_000, 5_000)
            .expect("status")
            .protected
    );
}

#[test]
fn watcher_writes_a_fresh_status() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let config = WatchConfig {
        debounce: Duration::from_millis(50),
        max_delay: Duration::from_millis(200),
        rescan_interval: Duration::from_millis(200),
        fallback_scan_interval: Duration::from_millis(200),
        heartbeat_interval: Duration::from_millis(50),
        ..WatchConfig::default()
    };
    let watcher = WatcherHandle::start(&vault, &workspace, config).expect("start watcher");
    let mut status = None;
    // The first capture can be slow: on Linux it flushes the filesystem first.
    let started = std::time::Instant::now();
    while started.elapsed() < Duration::from_secs(60) {
        status = WatcherStatus::read(vault.root()).expect("read status");
        if status
            .as_ref()
            .is_some_and(|status| status.last_capture_ms.is_some())
        {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    watcher.stop();
    let status = status.expect("watcher status");
    assert!(status.error.is_none());
    assert!(status.event_error.is_none());
    assert!(status.watch_error.is_none());
    assert!(!status.degraded);
    assert!(status.is_fresh(status.updated_ms, 5_000));
    assert!(status.last_capture_ms.is_some());
    assert!(status.last_reconcile_ms.is_some());
}

#[test]
fn status_reports_skipped_files() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let status = WatcherStatus {
        pid: 1,
        updated_ms: 10_000,
        last_check_ms: 10_000,
        skipped_files: vec![PathBuf::from("big.bin")],
        ..WatcherStatus::default()
    };
    status.write(vault.root()).expect("write status");
    let project = project_status(&vault, 10_000, 5_000).expect("status");
    assert_eq!(project.skipped_files, vec![PathBuf::from("big.bin")]);
}

#[test]
fn pending_changes_expose_capture_lag_and_last_check_age() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let status = WatcherStatus {
        pid: 1,
        updated_ms: 10_000,
        last_check_ms: 9_000,
        pending: true,
        oldest_pending_ms: Some(8_500),
        last_event_ms: Some(8_500),
        last_capture_ms: Some(9_000),
        last_reconcile_ms: Some(9_000),
        ..WatcherStatus::default()
    };
    status.write(vault.root()).expect("write status");
    let project = project_status(&vault, 10_000, 5_000).expect("status");
    assert!(!project.protected, "{project:?}");
    assert!(project.pending);
    assert_eq!(project.last_check_age_ms, 1_000);
    assert_eq!(project.capture_lag_ms, Some(1_500));
    assert!(
        project
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("behind")),
        "{project:?}"
    );
}

#[test]
fn degraded_async_error_is_not_protected_and_exposes_the_error() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let status = WatcherStatus {
        pid: 1,
        updated_ms: 10_000,
        last_check_ms: 9_000,
        degraded: true,
        reconciling: true,
        event_error: Some("backend event queue failed".to_string()),
        ..WatcherStatus::default()
    };
    status.write(vault.root()).expect("write status");
    let project = project_status(&vault, 10_000, 5_000).expect("status");
    assert!(!project.protected, "{project:?}");
    assert!(project.degraded);
    assert_eq!(
        project.event_error.as_deref(),
        Some("backend event queue failed")
    );
    assert!(
        project
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("degraded and reconciling")),
        "{project:?}"
    );
}

#[test]
fn fresh_status_without_completed_reconciliation_is_not_protected() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let status = WatcherStatus {
        pid: 1,
        updated_ms: 10_000,
        last_check_ms: 10_000,
        last_snapshot_ms: Some(10_000),
        ..WatcherStatus::default()
    };
    status.write(vault.root()).expect("write status");
    let project = project_status(&vault, 10_000, 5_000).expect("status");
    assert!(!project.protected, "{project:?}");
    assert!(
        project
            .reason
            .as_deref()
            .is_some_and(|reason| reason.contains("not completed a reconciliation")),
        "{project:?}"
    );
}

#[test]
fn status_disk_size_is_cached_for_five_seconds() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let before = project_status(&vault, 10_000, 5_000)
        .expect("first status")
        .disk_bytes;

    let filler = vault.root().join("objects").join("filler");
    fs::write(&filler, b"more data").expect("write filler");
    let cached = project_status(&vault, 12_000, 5_000)
        .expect("cached status")
        .disk_bytes;
    assert_eq!(cached, before, "five-second cache must avoid a fresh scan");

    let refreshed = project_status(&vault, 15_001, 5_000)
        .expect("refreshed status")
        .disk_bytes;
    assert!(refreshed >= cached + 9, "{before} {cached} {refreshed}");
}

#[test]
fn tracked_files_and_status_write_errors_are_not_protected() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let base = WatcherStatus {
        pid: 1,
        updated_ms: 10_000,
        last_check_ms: 10_000,
        last_capture_ms: Some(10_000),
        last_reconcile_ms: Some(10_000),
        last_reconcile_started_ms: Some(9_900),
        ..WatcherStatus::default()
    };
    let tracked = WatcherStatus {
        tracked_files_error: Some("git ls-files failed".to_string()),
        ..base.clone()
    };
    tracked.write(vault.root()).expect("write status");
    let project = project_status(&vault, 10_000, 5_000).expect("status");
    assert!(!project.protected, "{project:?}");
    assert_eq!(
        project.tracked_files_error.as_deref(),
        Some("git ls-files failed")
    );

    let status = WatcherStatus {
        status_error: Some("cannot write watcher status".to_string()),
        ..base
    };
    status.write(vault.root()).expect("write status");
    let project = project_status(&vault, 10_000, 5_000).expect("status");
    assert!(!project.protected, "{project:?}");
    assert_eq!(
        project.status_error.as_deref(),
        Some("cannot write watcher status")
    );
}

#[test]
fn reconciliation_started_and_error_fields_roundtrip() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let status = WatcherStatus {
        pid: 9,
        updated_ms: 100,
        last_check_ms: 99,
        last_capture_ms: Some(99),
        last_reconcile_ms: Some(99),
        last_reconcile_started_ms: Some(90),
        tracked_files_error: Some("tracked error".to_string()),
        status_error: Some("status error".to_string()),
        ..WatcherStatus::default()
    };
    status.write(vault.root()).expect("write status");
    let decoded = WatcherStatus::read(vault.root())
        .expect("read status")
        .expect("status exists");
    assert_eq!(decoded, status);
}

#[test]
fn version_one_watcher_status_decodes_with_defaults() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    fs::write(
        vault.root().join("WATCHER"),
        "flash-watcher 1\npid=7\nupdated_ms=100\nlast_check_ms=90\nlast_snapshot_ms=80\nerror=\nwatch_error=\n",
    )
    .expect("write v1 status");
    let status = WatcherStatus::read(vault.root())
        .expect("read status")
        .expect("status exists");
    assert_eq!(status.pid, 7);
    assert_eq!(status.updated_ms, 100);
    assert_eq!(status.last_check_ms, 90);
    assert_eq!(status.last_snapshot_ms, Some(80));
    assert!(!status.pending);
    assert!(!status.degraded);
    assert_eq_none(status.event_error);
    assert_eq_none(status.last_reconcile_ms);
}

fn assert_eq_none<T: PartialEq + std::fmt::Debug>(value: Option<T>) {
    assert_eq!(value, None);
}
