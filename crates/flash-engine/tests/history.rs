#![forbid(unsafe_code)]

use std::fs;
use std::path::Path;
use std::thread;
use std::time::Duration;

use flash_engine::vault::Vault;
use flash_engine::{
    ObjectId, SnapshotKind, checkpoint, earlier_guard_snapshots, history_for_path,
    snapshot_at_or_before,
};
use tempfile::tempdir;

#[test]
fn path_history_lists_versions_and_deletions_newest_first() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");

    fs::write(workspace.join("a.txt"), b"v1").expect("write v1");
    let s1 = checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("s1");
    fs::write(workspace.join("a.txt"), b"v2").expect("write v2");
    let s2 = checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("s2");
    fs::remove_file(workspace.join("a.txt")).expect("delete a");
    let s3 = checkpoint(&vault, &workspace, SnapshotKind::Auto, None).expect("s3");
    fs::write(workspace.join("a.txt"), b"v3").expect("write v3");
    let s4 = checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("s4");

    let entries = history_for_path(&vault, Path::new("a.txt")).expect("path history");
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[0].snapshot_id, s4);
    assert!(entries[0].blob.is_some());
    assert_eq!(entries[1].snapshot_id, s3);
    assert!(entries[1].blob.is_none());
    assert_eq!(entries[2].snapshot_id, s2);
    assert!(entries[2].blob.is_some());
    assert_eq!(entries[3].snapshot_id, s1);
    assert!(entries[3].blob.is_some());

    let invalid = history_for_path(&vault, Path::new("../escape"));
    assert!(invalid.is_err());
}

#[test]
fn path_history_accepts_a_directory_prefix() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join("dir")).expect("create dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    fs::write(workspace.join("dir/a.txt"), b"a1").expect("write a1");
    fs::write(workspace.join("dir/b.txt"), b"b1").expect("write b1");
    let _first = checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("first");
    fs::write(workspace.join("dir/a.txt"), b"a2").expect("write a2");
    let _second = checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("second");

    let entries = history_for_path(&vault, Path::new("dir")).expect("directory history");
    assert!(
        entries
            .iter()
            .any(|entry| entry.path == Path::new("dir/a.txt") && entry.blob.is_some())
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry.path == Path::new("dir/b.txt") && entry.blob.is_some())
    );
}

#[test]
fn snapshot_at_or_before_picks_the_newest_snapshot_not_after_the_time() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    fs::write(workspace.join("a.txt"), b"v1").expect("write v1");
    let s1 = checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("s1");
    let t1 = vault.read_snapshot(s1).expect("read s1").time_ms;
    thread::sleep(Duration::from_millis(10));
    fs::write(workspace.join("a.txt"), b"v2").expect("write v2");
    let s2 = checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("s2");
    let t2 = vault.read_snapshot(s2).expect("read s2").time_ms;
    assert!(t2 > t1);

    assert_eq!(snapshot_at_or_before(&vault, t1).expect("at t1"), Some(s1));
    assert_eq!(snapshot_at_or_before(&vault, t2).expect("at t2"), Some(s2));
    assert_eq!(
        snapshot_at_or_before(&vault, u64::MAX).expect("at max"),
        Some(s2)
    );
    assert_eq!(snapshot_at_or_before(&vault, 0).expect("at zero"), None);
}

#[test]
fn history_stops_at_a_missing_parent() {
    use flash_engine::{ObjectId, Snapshot, SnapshotKind};

    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot = Snapshot {
        root: ObjectId::from_content(b"root"),
        parent: Some(ObjectId::from_content(b"missing parent")),
        time_ms: 1,
        kind: SnapshotKind::Manual,
        label: None,
    };
    let id = vault.put_snapshot(&snapshot).expect("put snapshot");
    vault.write_head(id).expect("write head");

    let entries = flash_engine::history(&vault).expect("history with missing parent");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].id, id);
}

#[test]
fn earlier_guard_snapshots_lists_only_recent_guards_before_the_given_one() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");

    fs::write(workspace.join("a.txt"), b"v1").expect("write v1");
    let first = checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: git reset --hard HEAD".to_string()),
    )
    .expect("first guard");
    thread::sleep(Duration::from_millis(20));
    fs::write(workspace.join("a.txt"), b"v2").expect("write v2");
    let _manual = checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("manual");
    thread::sleep(Duration::from_millis(20));
    fs::write(workspace.join("a.txt"), b"v3").expect("write v3");
    let second = checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: git clean -fdx".to_string()),
    )
    .expect("second guard");

    let earlier = earlier_guard_snapshots(&vault, second, 60_000).expect("earlier guards");
    let ids: Vec<ObjectId> = earlier.iter().map(|entry| entry.id).collect();
    assert_eq!(ids, vec![first], "manual snapshots are not guard commands");
    assert_eq!(
        earlier[0].snapshot.label.as_deref(),
        Some("guard: git reset --hard HEAD")
    );

    assert!(
        earlier_guard_snapshots(&vault, first, 60_000)
            .expect("none before the first")
            .is_empty()
    );
    assert!(
        earlier_guard_snapshots(&vault, second, 1)
            .expect("outside the window")
            .is_empty(),
        "a guard older than the window is not part of the same burst"
    );
    assert!(
        earlier_guard_snapshots(&vault, ObjectId::from_content(b"not a snapshot"), 60_000)
            .expect("unknown id")
            .is_empty()
    );
}
