#![forbid(unsafe_code)]

use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use flash_engine::vault::Vault;
use flash_engine::watch::{WatchConfig, WatcherHandle, WatcherStatus};
use flash_engine::{HistoryEntry, ScanPolicy, history, restore_to_new_dir, scan_workspace_report};
use tempfile::tempdir;

fn fast_config() -> WatchConfig {
    WatchConfig {
        debounce: Duration::from_millis(50),
        max_delay: Duration::from_millis(200),
        rescan_interval: Duration::from_millis(200),
        fallback_scan_interval: Duration::from_millis(200),
        ..WatchConfig::default()
    }
}

/// A watcher's first check flushes the whole filesystem on Linux, which can
/// take many seconds right after a build. Only a hung watcher should reach this.
const FIRST_CHECK_TIMEOUT: Duration = Duration::from_secs(60);

fn wait_for_snapshots(vault: &Vault, minimum: usize) -> Vec<HistoryEntry> {
    let start = Instant::now();
    loop {
        let entries = history(vault).unwrap_or_default();
        if entries.len() >= minimum {
            return entries;
        }
        if start.elapsed() > FIRST_CHECK_TIMEOUT {
            panic!(
                "timed out waiting for {minimum} snapshots; got {}",
                entries.len()
            );
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn s9_file_deleted_by_plain_script_is_recovered() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");

    let watcher = WatcherHandle::start(&vault, &workspace, fast_config()).expect("start watcher");
    let initial = wait_for_snapshots(&vault, 1);
    let initial_snapshot = initial.last().expect("initial snapshot").id;

    fs::remove_file(workspace.join("keep.txt")).expect("delete file");
    wait_for_snapshots(&vault, 2);
    watcher.stop();

    let restored = temp.path().join("restored");
    restore_to_new_dir(&vault, initial_snapshot, &restored).expect("restore initial snapshot");
    assert_eq!(
        fs::read(restored.join("keep.txt")).expect("read recovered file"),
        b"keep"
    );
}

#[test]
fn s10_nested_file_and_rescan_are_captured() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");

    let watcher = WatcherHandle::start(&vault, &workspace, fast_config()).expect("start watcher");
    wait_for_snapshots(&vault, 1);

    fs::create_dir_all(workspace.join("a/b/c")).expect("create nested dirs");
    fs::write(workspace.join("a/b/c/deep.txt"), b"deep").expect("write nested file");
    watcher.request_rescan().expect("request rescan");
    let entries = wait_for_snapshots(&vault, 2);
    watcher.stop();

    let latest = entries.first().expect("latest snapshot").id;
    let restored = temp.path().join("restored");
    restore_to_new_dir(&vault, latest, &restored).expect("restore latest snapshot");
    assert_eq!(
        fs::read(restored.join("a/b/c/deep.txt")).expect("read nested file"),
        b"deep"
    );
}

#[test]
fn default_timeline_includes_files_over_256_mib() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let large = workspace.join("large.img");
    let file = fs::File::create(&large).expect("create large file");
    file.set_len(260 * 1024 * 1024)
        .expect("make sparse large file");
    drop(file);

    let config = WatchConfig::default();
    let policy = ScanPolicy {
        skip_directories: config.skip_directories.clone(),
        tracked_files: config.tracked_files.clone(),
        skip_git_locks: true,
        max_file_bytes: Some(config.max_timeline_bytes),
    };
    let report = scan_workspace_report(&workspace, &policy).expect("scan");
    assert!(
        report.skipped_files.is_empty(),
        "unexpected skipped files: {:?}",
        report.skipped_files
    );
    assert!(
        report
            .entries
            .iter()
            .any(|entry| entry.relative_path() == Path::new("large.img")),
        "large file was not included in the timeline scan"
    );
}

#[test]
fn large_files_are_left_out_of_timeline_and_reported() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("small.txt"), b"small").expect("write small");
    fs::write(workspace.join("large.bin"), vec![b'x'; 64]).expect("write large");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let config = WatchConfig {
        max_timeline_bytes: 16,
        ..fast_config()
    };

    let watcher = WatcherHandle::start(&vault, &workspace, config).expect("start watcher");
    let entries = wait_for_snapshots(&vault, 1);
    let status = wait_for_status(&vault);
    watcher.stop();

    assert_eq!(
        status.skipped_files,
        vec![std::path::PathBuf::from("large.bin")]
    );
    let latest = entries.first().expect("latest snapshot").id;
    let restored = temp.path().join("restored");
    restore_to_new_dir(&vault, latest, &restored).expect("restore latest snapshot");
    assert_eq!(
        fs::read(restored.join("small.txt")).expect("read small"),
        b"small"
    );
    assert!(!restored.join("large.bin").exists());
}

fn wait_for_status(vault: &Vault) -> WatcherStatus {
    let start = Instant::now();
    loop {
        if let Some(status) = WatcherStatus::read(vault.root()).expect("read status")
            && !status.skipped_files.is_empty()
        {
            return status;
        }
        if start.elapsed() > FIRST_CHECK_TIMEOUT {
            panic!("timed out waiting for watcher status with skipped files");
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn timeline_skips_excluded_directories_but_keeps_tracked_files() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join("node_modules/pkg")).expect("create node_modules");
    fs::create_dir_all(workspace.join("target/debug")).expect("create target");
    fs::create_dir_all(workspace.join(".git")).expect("create .git");
    fs::create_dir_all(workspace.join("src")).expect("create src");
    fs::write(workspace.join(".git/HEAD"), b"ref: refs/heads/main\n").expect("write HEAD");
    fs::write(workspace.join("node_modules/pkg/index.js"), b"ignored").expect("write ignored");
    fs::write(workspace.join("node_modules/pkg/tracked.js"), b"tracked").expect("write tracked");
    fs::write(workspace.join("target/debug/out"), b"build").expect("write build");
    fs::write(workspace.join("src/main.rs"), b"main").expect("write main");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let config = WatchConfig {
        tracked_files: vec![std::path::PathBuf::from("node_modules/pkg/tracked.js")].into(),
        ..fast_config()
    };

    let watcher = WatcherHandle::start(&vault, &workspace, config).expect("start watcher");
    let entries = wait_for_snapshots(&vault, 1);
    watcher.stop();
    let latest = entries.first().expect("latest snapshot").id;
    let restored = temp.path().join("restored");
    restore_to_new_dir(&vault, latest, &restored).expect("restore latest snapshot");

    assert!(restored.join("src/main.rs").is_file());
    assert!(restored.join("node_modules/pkg/tracked.js").is_file());
    assert!(!restored.join("node_modules/pkg/index.js").exists());
    assert!(!restored.join("target").exists());
    assert!(restored.join(".git/HEAD").is_file(), "Git history is saved");
}

/// The skip list matches a directory by name at any depth, so a nested
/// `build/` or `dist/` is skipped like a top-level one. Only untracked files
/// inside are missed; tracked ones are kept, and a plain file that happens to
/// be called `build` is not a directory and is kept.
#[test]
fn timeline_skips_nested_build_directories_but_keeps_tracked_files_and_plain_files() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    let app = workspace.join("packages/app");
    for dir in ["src", "build/gen", "dist", "target/debug"] {
        fs::create_dir_all(app.join(dir)).expect("create nested directory");
    }
    fs::create_dir_all(workspace.join("tools")).expect("create tools");
    fs::write(app.join("src/main.rs"), b"main").expect("write main");
    fs::write(app.join("build/keep.rs"), b"tracked").expect("write tracked");
    fs::write(app.join("build/gen/new.rs"), b"untracked").expect("write untracked");
    fs::write(app.join("dist/out.js"), b"untracked").expect("write dist");
    fs::write(app.join("target/debug/out"), b"untracked").expect("write target");
    fs::write(workspace.join("tools/build"), b"#!/bin/sh\n").expect("write build script");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let config = WatchConfig {
        tracked_files: vec![std::path::PathBuf::from("packages/app/build/keep.rs")].into(),
        ..fast_config()
    };

    let watcher = WatcherHandle::start(&vault, &workspace, config).expect("start watcher");
    let entries = wait_for_snapshots(&vault, 1);
    watcher.stop();
    let latest = entries.first().expect("latest snapshot").id;
    let restored = temp.path().join("restored");
    restore_to_new_dir(&vault, latest, &restored).expect("restore latest snapshot");

    let app = restored.join("packages/app");
    assert!(app.join("src/main.rs").is_file());
    assert!(app.join("build/keep.rs").is_file(), "tracked file kept");
    assert!(!app.join("build/gen/new.rs").exists(), "untracked, nested");
    assert!(!app.join("dist").exists());
    assert!(!app.join("target").exists());
    assert!(
        restored.join("tools/build").is_file(),
        "a file is not a dir"
    );
}

#[test]
fn guard_checkpoint_still_includes_timeline_excluded_directories() {
    use flash_engine::SnapshotKind;
    use flash_engine::checkpoint::checkpoint;

    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join("node_modules/pkg")).expect("create node_modules");
    fs::create_dir_all(workspace.join("target/debug")).expect("create target");
    fs::write(workspace.join("node_modules/pkg/index.js"), b"ignored").expect("write ignored");
    fs::write(workspace.join("target/debug/out"), b"build").expect("write build");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");

    let snapshot =
        checkpoint(&vault, &workspace, SnapshotKind::Guard, None).expect("guard checkpoint");
    let restored = temp.path().join("restored");
    restore_to_new_dir(&vault, snapshot, &restored).expect("restore guard snapshot");

    assert_eq!(
        fs::read(restored.join("node_modules/pkg/index.js")).expect("read ignored"),
        b"ignored"
    );
    assert_eq!(
        fs::read(restored.join("target/debug/out")).expect("read build"),
        b"build"
    );
}
