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

#[test]
fn two_pins_for_same_snapshot_survive_until_both_are_dropped() {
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

    let first = vault.pin_snapshot(s0).expect("first pin");
    let second = vault.pin_snapshot(s0).expect("second pin");
    drop(first);

    let report = collect_garbage(&vault, u64::MAX, 0).expect("gc with one pin left");
    assert!(report.kept_snapshots >= 1);
    assert!(vault.read_snapshot(s0).is_ok(), "second pin must keep s0");

    drop(second);
    collect_garbage(&vault, u64::MAX, 0).expect("gc after both pins drop");
    assert!(vault.read_snapshot(s0).is_err());
}

#[test]
fn stale_pin_for_missing_snapshot_is_cleaned_without_aborting_gc() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let missing = flash_engine::ObjectId::from_content(b"missing snapshot");
    let pin = vault
        .root()
        .join("pins")
        .join(format!("{}.999999.0", missing.to_hex()));
    fs::write(&pin, b"pin\n").expect("write stale pin");

    collect_garbage(&vault, u64::MAX, 0).expect("gc tolerates missing pinned snapshot");
    assert!(
        !pin.exists(),
        "stale pin for missing snapshot should be removed"
    );
    assert!(!vault.pinned_snapshots().expect("pins").contains(&missing));
}

#[test]
fn stale_unlocked_pin_for_existing_snapshot_is_cleaned() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");

    fs::write(workspace.join("file.txt"), b"A").expect("write A");
    let s0 = checkpoint(&vault, &workspace, SnapshotKind::Auto, None).expect("s0");
    fs::write(workspace.join("file.txt"), b"B").expect("write B");
    let _s1 = checkpoint(&vault, &workspace, SnapshotKind::Auto, None).expect("s1");

    let pin = vault
        .root()
        .join("pins")
        .join(format!("{}.999999.1", s0.to_hex()));
    fs::write(&pin, b"pin\n").expect("write unlocked stale pin");

    collect_garbage(&vault, u64::MAX, 0).expect("gc cleans stale pin");
    assert!(!pin.exists(), "unlocked stale pin should be removed");
    assert!(
        vault.read_snapshot(s0).is_err(),
        "stale pin must not retain s0"
    );
}

#[test]
fn pinned_corrupt_snapshot_is_cleaned_without_aborting_gc() {
    use flash_engine::{ObjectId, Snapshot, SnapshotKind};

    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot = Snapshot {
        root: ObjectId::from_content(b"missing tree"),
        parent: None,
        time_ms: 1,
        kind: SnapshotKind::Manual,
        label: None,
    };
    let id = vault
        .put_snapshot(&snapshot)
        .expect("put standalone snapshot");
    let pin = vault.pin_snapshot(id).expect("pin snapshot");
    let snapshot_path = vault.object_path(flash_engine::ObjectKind::Snapshot, id);
    fs::write(&snapshot_path, b"corrupt").expect("corrupt snapshot object");

    collect_garbage(&vault, u64::MAX, 0).expect("gc tolerates corrupt pinned snapshot");
    assert!(!vault.pinned_snapshots().expect("pins").contains(&id));
    drop(pin);
}
