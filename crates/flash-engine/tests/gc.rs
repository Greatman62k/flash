#![forbid(unsafe_code)]

use std::fs;

use flash_engine::SnapshotKind;
use flash_engine::checkpoint::checkpoint;
use flash_engine::history::{history, latest_guard_snapshot};
use flash_engine::restore::restore_to_new_dir;
use flash_engine::vault::Vault;
use flash_engine::vault::gc::{DEFAULT_RETENTION_MS, collect_garbage};
use tempfile::tempdir;

#[test]
fn s12_gc_keeps_latest_and_latest_guard_without_removing_needed_objects() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");

    fs::write(workspace.join("file.txt"), b"A").expect("write A");
    let s0 = checkpoint(&vault, &workspace, SnapshotKind::Auto, None).expect("s0");
    fs::write(workspace.join("file.txt"), b"B").expect("write B");
    let s1 = checkpoint(&vault, &workspace, SnapshotKind::Guard, None).expect("s1");
    fs::write(workspace.join("file.txt"), b"C").expect("write C");
    let s2 = checkpoint(&vault, &workspace, SnapshotKind::Auto, None).expect("s2");
    fs::write(workspace.join("file.txt"), b"D").expect("write D");
    let s3 = checkpoint(&vault, &workspace, SnapshotKind::Auto, None).expect("s3");

    let report = collect_garbage(&vault, u64::MAX, DEFAULT_RETENTION_MS).expect("gc");
    assert!(report.removed_objects > 0);
    assert!(vault.read_snapshot(s0).is_err());
    assert!(vault.read_snapshot(s1).is_ok());
    assert!(vault.read_snapshot(s2).is_ok());
    assert!(vault.read_snapshot(s3).is_ok());

    let entries = history(&vault).expect("history after gc");
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0].id, s3);
    assert_eq!(entries[2].id, s1);
    assert_eq!(
        latest_guard_snapshot(&vault).expect("latest guard"),
        Some(s1)
    );

    let restored_guard = temp.path().join("restored-guard");
    restore_to_new_dir(&vault, s1, &restored_guard).expect("restore guard");
    assert_eq!(
        fs::read(restored_guard.join("file.txt")).expect("read guard"),
        b"B"
    );

    let restored_latest = temp.path().join("restored-latest");
    restore_to_new_dir(&vault, s3, &restored_latest).expect("restore latest");
    assert_eq!(
        fs::read(restored_latest.join("file.txt")).expect("read latest"),
        b"D"
    );
}

#[test]
fn pinned_snapshot_survives_gc_until_unpinned() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");

    fs::write(workspace.join("file.txt"), b"A").expect("write A");
    let s0 = checkpoint(&vault, &workspace, SnapshotKind::Auto, None).expect("s0");
    fs::write(workspace.join("file.txt"), b"B").expect("write B");
    let _s1 = checkpoint(&vault, &workspace, SnapshotKind::Auto, None).expect("s1");
    fs::write(workspace.join("file.txt"), b"C").expect("write C");
    let _s2 = checkpoint(&vault, &workspace, SnapshotKind::Auto, None).expect("s2");

    let pin = vault.pin_snapshot(s0).expect("pin s0");
    assert!(vault.pinned_snapshots().expect("pins").contains(&s0));
    let report = collect_garbage(&vault, u64::MAX, 0).expect("gc");
    assert_eq!(report.kept_snapshots, 2);
    assert!(vault.read_snapshot(s0).is_ok());
    let restored = temp.path().join("restored-pinned");
    restore_to_new_dir(&vault, s0, &restored).expect("restore pinned");
    assert_eq!(
        fs::read(restored.join("file.txt")).expect("read restored"),
        b"A"
    );

    drop(pin);
    assert!(!vault.pinned_snapshots().expect("pins").contains(&s0));
    collect_garbage(&vault, u64::MAX, 0).expect("gc after unpin");
    assert!(vault.read_snapshot(s0).is_err());
}
