#![forbid(unsafe_code)]

use std::fs;
use std::time::{Duration, SystemTime};

use flash_engine::checkpoint::checkpoint;
use flash_engine::history::{history, latest_guard_snapshot};
use flash_engine::restore::restore_to_new_dir;
use flash_engine::vault::Vault;
use flash_engine::vault::gc::{
    DEFAULT_RETENTION_MS, Floor, MIN_KEPT_ACTIVE_DAYS, collect_garbage, collect_garbage_with_floor,
};
use flash_engine::{ObjectId, Snapshot, SnapshotKind, build_snapshot, commit_snapshot};
use tempfile::tempdir;

#[test]
fn s12_gc_keeps_latest_guard_and_the_expired_parent_chain_needed_to_reach_it() {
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

    // All four snapshots are older than `now_ms - retention_ms`. The latest
    // Guard and the intermediate parent chain remain because undo walks from
    // HEAD to locate that Guard; older history before the Guard is pruned.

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
    let missing = ObjectId::from_content(b"missing snapshot");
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

#[test]
fn gc_forgets_verified_records_of_removed_objects() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");

    fs::write(workspace.join("file.txt"), b"A").expect("write A");
    let old = checkpoint(&vault, &workspace, SnapshotKind::Auto, None).expect("old");
    fs::write(workspace.join("file.txt"), b"B").expect("write B");
    let newer = checkpoint(&vault, &workspace, SnapshotKind::Auto, None).expect("newer");
    let verified = vault.root().join("VERIFIED");
    let before = fs::read(&verified).expect("verified file");
    assert!(before.windows(32).any(|window| window == old.as_bytes()));

    let report = collect_garbage(&vault, u64::MAX, DEFAULT_RETENTION_MS).expect("gc");
    assert!(report.removed_objects > 0);

    let after = fs::read(&verified).expect("verified file after gc");
    assert!(!after.windows(32).any(|window| window == old.as_bytes()));
    assert!(after.windows(32).any(|window| window == newer.as_bytes()));
}

fn two_snapshots(vault: &Vault, workspace: &std::path::Path) -> flash_engine::ObjectId {
    fs::write(workspace.join("file.txt"), b"A").expect("write A");
    let older = checkpoint(vault, workspace, SnapshotKind::Auto, None).expect("older");
    fs::write(workspace.join("file.txt"), b"B").expect("write B");
    checkpoint(vault, workspace, SnapshotKind::Auto, None).expect("newer");
    older
}

fn age_file(path: &std::path::Path, age: Duration) {
    let file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open pin to age it");
    file.set_modified(SystemTime::now() - age)
        .expect("set pin mtime");
}

#[test]
fn recent_legacy_pin_without_a_lock_still_protects_its_snapshot() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let older = two_snapshots(&vault, &workspace);

    // What an older version wrote: the bare id, no owner suffix, no lock.
    let legacy = vault.root().join("pins").join(older.to_hex());
    fs::write(&legacy, b"pin\n").expect("write legacy pin");

    collect_garbage(&vault, u64::MAX, 0).expect("gc with recent legacy pin");
    assert!(legacy.exists(), "recent legacy pin must be kept");
    assert!(
        vault.read_snapshot(older).is_ok(),
        "pinned snapshot must survive"
    );
}

#[test]
fn old_legacy_pin_is_reclaimed_so_a_crashed_process_cannot_pin_forever() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let older = two_snapshots(&vault, &workspace);

    let legacy = vault.root().join("pins").join(older.to_hex());
    fs::write(&legacy, b"pin\n").expect("write legacy pin");
    age_file(&legacy, Duration::from_secs(48 * 60 * 60));

    collect_garbage(&vault, u64::MAX, 0).expect("gc with old legacy pin");
    assert!(!legacy.exists(), "old legacy pin should be removed");
    assert!(
        vault.read_snapshot(older).is_err(),
        "stale pin must not retain it"
    );
}

#[test]
fn old_owner_named_pin_is_not_covered_by_the_legacy_grace() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let older = two_snapshots(&vault, &workspace);

    // Current pins prove liveness with a lock, so a fresh unlocked file is
    // abandoned however recent it is.
    let abandoned = vault
        .root()
        .join("pins")
        .join(format!("{}.999999.1.1", older.to_hex()));
    fs::write(&abandoned, b"pin\n").expect("write abandoned pin");

    collect_garbage(&vault, u64::MAX, 0).expect("gc with abandoned pin");
    assert!(!abandoned.exists());
    assert!(vault.read_snapshot(older).is_err());
}

#[test]
fn gc_keeping_retains_listed_snapshots_even_outside_the_retained_chain() {
    use flash_engine::vault::gc::collect_garbage_keeping;

    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");

    fs::write(workspace.join("file.txt"), b"A").expect("write A");
    let listed = checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("listed");
    fs::write(workspace.join("file.txt"), b"B").expect("write B");
    let unlisted = checkpoint(&vault, &workspace, SnapshotKind::Auto, None).expect("unlisted");
    fs::write(workspace.join("file.txt"), b"C").expect("write C");
    let head = checkpoint(&vault, &workspace, SnapshotKind::Auto, None).expect("head");

    // A missing id in the list is tolerated and does not fail the pass.
    let missing = ObjectId::from_content(b"not a snapshot");
    collect_garbage_keeping(&vault, u64::MAX, 0, &[listed, missing]).expect("gc keeping");
    assert!(vault.read_snapshot(head).is_ok());
    assert!(vault.read_snapshot(unlisted).is_err());
    assert!(vault.read_snapshot(listed).is_ok());

    let restored = temp.path().join("restored");
    restore_to_new_dir(&vault, listed, &restored).expect("restore listed");
    assert_eq!(fs::read(restored.join("file.txt")).expect("read"), b"A");
}

#[test]
fn a_floor_keeps_the_newest_snapshots_when_the_clock_jumps_forward() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let ids: Vec<_> = (0..5)
        .map(|index| {
            fs::write(workspace.join("file.txt"), format!("v{index}")).expect("write");
            checkpoint(&vault, &workspace, SnapshotKind::Auto, None).expect("checkpoint")
        })
        .collect();

    // `u64::MAX` as "now" makes every snapshot look expired.
    let floor = Floor {
        snapshots: 3,
        active_days: 0,
    };
    let report = collect_garbage_with_floor(&vault, u64::MAX, DEFAULT_RETENTION_MS, &[], floor)
        .expect("gc with a floor");

    assert_eq!(report.kept_snapshots, 3);
    assert_eq!(history(&vault).expect("history").len(), 3);
    assert!(vault.read_snapshot(ids[1]).is_err());
    let restored = temp.path().join("restored");
    restore_to_new_dir(&vault, ids[2], &restored).expect("restore the oldest kept");
    assert_eq!(fs::read(restored.join("file.txt")).expect("read"), b"v2");
}

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// A vault whose history has one snapshot at each of `days`, oldest first.
fn history_on_days(days: &[u64]) -> (tempfile::TempDir, Vault, Vec<ObjectId>) {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("file.txt"), b"content").expect("write");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let root = build_snapshot(&vault, &workspace, SnapshotKind::Auto, None)
        .expect("build")
        .root_tree;
    let mut ids: Vec<ObjectId> = Vec::new();
    for day in days {
        let snapshot = Snapshot {
            root,
            parent: ids.last().copied(),
            time_ms: day * DAY_MS,
            kind: SnapshotKind::Auto,
            label: None,
        };
        let id = vault.put_snapshot(&snapshot).expect("put");
        commit_snapshot(&vault, id).expect("commit");
        ids.push(id);
    }
    (temp, vault, ids)
}

/// Collect as if the clock had jumped far ahead, and return what is left,
/// oldest first.
fn kept_after_a_jump(vault: &Vault) -> Vec<ObjectId> {
    let floor = Floor {
        snapshots: 0,
        active_days: MIN_KEPT_ACTIVE_DAYS,
    };
    collect_garbage_with_floor(vault, u64::MAX, DEFAULT_RETENTION_MS, &[], floor).expect("gc");
    let mut ids: Vec<_> = history(vault)
        .expect("history")
        .iter()
        .map(|entry| entry.id)
        .collect();
    ids.reverse();
    ids
}

#[test]
fn the_last_seven_active_days_survive_a_forward_clock_jump() {
    // Gaps between the days are idle time, which does not count against them.
    let (_temp, vault, ids) = history_on_days(&[1, 2, 3, 10, 20, 21, 30, 40, 40, 41]);

    // Days 3, 10, 20, 21, 30, 40 and 41 are the last seven with any snapshot.
    assert_eq!(kept_after_a_jump(&vault), ids[2..]);
}

#[test]
fn snapshots_dated_in_the_future_use_up_only_one_day() {
    let (_temp, vault, ids) = history_on_days(&[1, 2, 3, 4, 5, 6, 7, 9_000, 9_000, 9_000]);

    assert_eq!(kept_after_a_jump(&vault), ids[1..]);
}

#[test]
fn a_clock_set_back_does_not_push_real_days_out_of_order() {
    // The newest snapshots are dated 1970: they are still the newest written.
    let (_temp, vault, ids) = history_on_days(&[50, 51, 52, 53, 54, 55, 56, 0, 0]);

    assert_eq!(kept_after_a_jump(&vault), ids[1..]);
}
