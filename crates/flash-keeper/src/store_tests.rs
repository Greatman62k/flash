use super::*;
use flash_engine::{EntryKind, Snapshot, SnapshotKind, Tree, TreeEntry};

const DAY: u64 = 24 * 60 * 60;

fn add_record(
    store: &mut Store,
    received: u64,
    project: &[u8],
    marker: u64,
) -> (ObjectId, ObjectId) {
    let content = marker.to_be_bytes();
    let blob = store
        .vault
        .put_bytes(ObjectKind::Blob, &content)
        .expect("store blob");
    let root = store
        .vault
        .put_tree(
            &Tree::new(vec![TreeEntry::new("file", EntryKind::File, blob)]).expect("one-file tree"),
        )
        .expect("store tree");
    let snapshot = Snapshot {
        root,
        parent: None,
        time_ms: marker,
        kind: SnapshotKind::Manual,
        label: None,
    };
    let id = store.vault.put_snapshot(&snapshot).expect("store snapshot");
    store
        .record_at(id, project, received)
        .expect("record snapshot");
    (id, blob)
}

#[test]
fn pruning_keeps_recent_snapshots_and_first_historical_snapshot_per_project_day() {
    let temp = tempfile::tempdir().expect("temp dir");
    let mut store = Store::open(&temp.path().join("store"), 1 << 20).expect("open store");
    let now = 100 * DAY;
    let (recent_first, recent_first_blob) = add_record(&mut store, now - 10, b"alpha", 1);
    let (recent_second, _) = add_record(&mut store, now - 5 * DAY, b"alpha", 2);
    let (at_seven_days, _) = add_record(&mut store, now - 7 * DAY, b"alpha", 9);
    let historical_day = (now / DAY - 10) * DAY;
    let (historical_first, historical_first_blob) =
        add_record(&mut store, historical_day + 100, b"alpha", 3);
    let (historical_later, historical_later_blob) =
        add_record(&mut store, historical_day + 200, b"alpha", 4);
    let (historical_other_project, _) = add_record(&mut store, historical_day + 100, b"beta", 5);
    let (historical_other_day, _) = add_record(&mut store, now - 20 * DAY, b"alpha", 6);
    let (just_inside_history_end, just_inside_history_blob) =
        add_record(&mut store, now - 37 * DAY + 1, b"alpha", 10);
    let (at_history_end, at_history_end_blob) =
        add_record(&mut store, now - 37 * DAY, b"alpha", 11);
    let (expired, expired_blob) = add_record(&mut store, now - 38 * DAY, b"alpha", u64::MAX);
    let (late_junk, _) = add_record(&mut store, now - 1, b"alpha", 8);

    store.prune_at(now, &[]).expect("prune history");

    for id in [
        recent_first,
        recent_second,
        at_seven_days,
        historical_first,
        historical_other_project,
        historical_other_day,
        just_inside_history_end,
        late_junk,
    ] {
        assert!(store.has(ObjectKind::Snapshot, id), "missing retained {id}");
    }
    for id in [historical_later, at_history_end, expired] {
        assert!(!store.has(ObjectKind::Snapshot, id), "kept expired {id}");
    }
    for blob in [recent_first_blob, historical_first_blob] {
        assert!(
            store.has(ObjectKind::Blob, blob),
            "lost retained blob {blob}"
        );
    }
    for blob in [historical_later_blob, at_history_end_blob, expired_blob] {
        assert!(
            !store.has(ObjectKind::Blob, blob),
            "kept expired blob {blob}"
        );
    }
    assert!(store.has(ObjectKind::Blob, just_inside_history_blob));
    let list = String::from_utf8(store.list().expect("list snapshots")).expect("UTF-8 log");
    assert!(list.contains(&historical_first.to_hex()));
    assert!(!list.contains(&historical_later.to_hex()));
    assert!(!list.contains(&expired.to_hex()));
}

#[test]
fn malformed_history_prevents_pruning_objects() {
    let temp = tempfile::tempdir().expect("temp dir");
    let mut store = Store::open(&temp.path().join("store"), 1 << 20).expect("open store");
    let (retained, _) = add_record(&mut store, 1, b"alpha", 1);
    let root = store
        .vault
        .put_tree(&Tree::new(Vec::new()).expect("empty tree"))
        .expect("store tree");
    let orphan = store
        .vault
        .put_snapshot(&Snapshot {
            root,
            parent: None,
            time_ms: 2,
            kind: SnapshotKind::Manual,
            label: None,
        })
        .expect("store orphan snapshot");
    fs::write(&store.log, b"not a valid snapshot record\n").expect("corrupt log");

    assert!(store.prune_at(100 * DAY, &[]).is_err());
    assert!(store.has(ObjectKind::Snapshot, retained));
    assert!(store.has(ObjectKind::Snapshot, orphan));
}

#[test]
fn due_pruning_preserves_the_snapshot_being_recorded() {
    let temp = tempfile::tempdir().expect("temp dir");
    let mut store = Store::open(&temp.path().join("store"), 1 << 20).expect("open store");
    store.last_pruned = 0;
    let root = store
        .vault
        .put_tree(&Tree::new(Vec::new()).expect("empty tree"))
        .expect("store tree");
    let id = store
        .vault
        .put_snapshot(&Snapshot {
            root,
            parent: None,
            time_ms: 1,
            kind: SnapshotKind::Manual,
            label: None,
        })
        .expect("store pending snapshot");

    store.record(id, b"alpha").expect("record pending snapshot");

    assert!(store.has(ObjectKind::Snapshot, id));
    assert!(
        store
            .list()
            .expect("list snapshots")
            .starts_with(id.to_hex().as_bytes())
    );
}
