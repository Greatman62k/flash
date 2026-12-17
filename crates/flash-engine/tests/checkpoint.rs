#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::fs;
use std::fs::FileTimes;
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use flash_engine::checkpoint::{build_snapshot, checkpoint, commit_snapshot};
use flash_engine::vault::{ObjectKind, Vault};
use flash_engine::{EntryKind, Error, ObjectId, SnapshotKind, Tree};
use tempfile::tempdir;

fn collect_tree(
    vault: &Vault,
    tree_id: ObjectId,
    prefix: &[u8],
    out: &mut HashMap<Vec<u8>, Vec<u8>>,
) {
    let bytes = vault
        .read_object(ObjectKind::Tree, tree_id)
        .expect("read tree object");
    let tree = Tree::decode(&bytes).expect("decode tree");
    for entry in tree.entries() {
        let mut path = prefix.to_vec();
        if !path.is_empty() {
            path.push(b'/');
        }
        path.extend_from_slice(entry.name());
        match entry.kind() {
            EntryKind::File | EntryKind::ExecutableFile | EntryKind::Symlink => {
                let content = vault
                    .read_object(ObjectKind::Blob, entry.id())
                    .expect("read blob object");
                out.insert(path, content);
            }
            EntryKind::Directory => collect_tree(vault, entry.id(), &path, out),
        }
    }
}

#[test]
fn s1_checkpoint_captures_all_workspace_content() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join(".git")).expect("create .git");
    fs::create_dir_all(workspace.join("node_modules/pkg")).expect("create node_modules");
    fs::write(workspace.join("tracked.txt"), b"tracked").expect("write tracked");
    fs::write(workspace.join("untracked.txt"), b"untracked").expect("write untracked");
    fs::write(workspace.join(".gitignore"), b"ignored.log\n").expect("write gitignore");
    fs::write(workspace.join("ignored.log"), b"ignored").expect("write ignored");
    fs::write(workspace.join(".env"), b"secret").expect("write hidden");
    fs::write(workspace.join("node_modules/pkg/index.js"), b"pkg").expect("write ignored folder");
    fs::write(workspace.join(".git/HEAD"), b"ref: refs/heads/main\n").expect("write HEAD");
    fs::write(workspace.join(".git/config"), b"[core]\n").expect("write config");
    fs::write(workspace.join(".git/index.lock"), b"lock").expect("write lock");
    #[cfg(unix)]
    std::os::unix::fs::symlink("tracked.txt", workspace.join("link")).expect("create symlink");

    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot_id = checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Baseline,
        Some("first".to_string()),
    )
    .expect("checkpoint");

    assert_eq!(vault.read_head().expect("read HEAD"), Some(snapshot_id));
    let snapshot = vault.read_snapshot(snapshot_id).expect("read snapshot");
    assert_eq!(snapshot.parent, None);
    assert_eq!(snapshot.kind, SnapshotKind::Baseline);
    assert_eq!(snapshot.label.as_deref(), Some("first"));

    let mut captured = HashMap::new();
    collect_tree(&vault, snapshot.root, b"", &mut captured);

    assert_eq!(
        captured.get(b"tracked.txt".as_slice()),
        Some(&b"tracked".to_vec())
    );
    assert_eq!(
        captured.get(b"untracked.txt".as_slice()),
        Some(&b"untracked".to_vec())
    );
    assert_eq!(
        captured.get(b"ignored.log".as_slice()),
        Some(&b"ignored".to_vec())
    );
    assert_eq!(captured.get(b".env".as_slice()), Some(&b"secret".to_vec()));
    assert_eq!(
        captured.get(b"node_modules/pkg/index.js".as_slice()),
        Some(&b"pkg".to_vec())
    );
    assert_eq!(
        captured.get(b".git/HEAD".as_slice()),
        Some(&b"ref: refs/heads/main\n".to_vec())
    );
    assert_eq!(
        captured.get(b".git/config".as_slice()),
        Some(&b"[core]\n".to_vec())
    );
    assert!(!captured.contains_key(b".git/index.lock".as_slice()));
    #[cfg(unix)]
    assert_eq!(
        captured.get(b"link".as_slice()),
        Some(&b"tracked.txt".to_vec())
    );
}

#[test]
fn s2_uncommitted_save_leaves_the_previous_snapshot_valid() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("file.txt"), b"version one").expect("write first version");

    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let first =
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("first checkpoint");

    fs::write(workspace.join("file.txt"), b"version two").expect("write second version");
    let built = build_snapshot(&vault, &workspace, SnapshotKind::Auto, None).expect("build second");

    assert_eq!(vault.read_head().expect("read HEAD"), Some(first));
    fs::write(
        vault.root().join("objects/tree/.tmp-killed"),
        b"partial tree",
    )
    .expect("write leftover object temp");
    fs::write(vault.root().join(".tmp-killed"), b"partial head").expect("write leftover head temp");

    let reopened = Vault::open(vault.root()).expect("reopen vault");
    assert_eq!(reopened.read_head().expect("read HEAD"), Some(first));
    assert_eq!(
        reopened.read_snapshot(first).expect("read first").root,
        vault.read_snapshot(first).expect("read first").root
    );
    let second = reopened
        .read_snapshot(built.snapshot_id)
        .expect("read second");

    commit_snapshot(&reopened, built.snapshot_id).expect("commit second");
    assert_eq!(
        reopened.read_head().expect("read HEAD after commit"),
        Some(built.snapshot_id)
    );

    let mut captured = HashMap::new();
    collect_tree(&reopened, second.root, b"", &mut captured);
    assert_eq!(
        captured.get(b"file.txt".as_slice()),
        Some(&b"version two".to_vec())
    );

    let mut first_captured = HashMap::new();
    let first_snapshot = reopened.read_snapshot(first).expect("read first again");
    collect_tree(&reopened, first_snapshot.root, b"", &mut first_captured);
    assert_eq!(
        first_captured.get(b"file.txt".as_slice()),
        Some(&b"version one".to_vec())
    );
}

#[test]
fn snapshot_objects_round_trip() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot = flash_engine::Snapshot {
        root: ObjectId::from_content(b"root"),
        parent: Some(ObjectId::from_content(b"parent")),
        time_ms: 123,
        kind: SnapshotKind::PreRestore,
        label: Some("before restore".to_string()),
    };
    let id = vault.put_snapshot(&snapshot).expect("store snapshot");
    assert_eq!(vault.read_snapshot(id).expect("read snapshot"), snapshot);
}

#[test]
fn checkpoint_does_not_reuse_a_corrupted_cached_blob() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let file = workspace.join("file.txt");
    fs::write(&file, b"content").expect("write file");
    let old_time = UNIX_EPOCH + Duration::from_secs(10);
    let handle = fs::OpenOptions::new()
        .write(true)
        .open(&file)
        .expect("open file");
    handle
        .set_times(FileTimes::new().set_modified(old_time))
        .expect("set old mtime");
    drop(handle);

    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let first =
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("first checkpoint");

    let blob_id = ObjectId::from_content(b"content");
    fs::write(vault.object_path(ObjectKind::Blob, blob_id), b"corrupt").expect("corrupt blob");

    let result = checkpoint(&vault, &workspace, SnapshotKind::Guard, None);
    assert!(
        matches!(result, Err(Error::CorruptObject { .. })),
        "{result:?}"
    );
    assert_eq!(vault.read_head().expect("read HEAD"), Some(first));
}

#[cfg(unix)]
#[test]
fn checkpoint_rejects_special_files() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("a.txt"), b"a").expect("write a");
    let status = Command::new("mkfifo")
        .arg(workspace.join("pipe"))
        .status()
        .expect("run mkfifo");
    assert!(status.success(), "mkfifo failed");

    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let result = checkpoint(&vault, &workspace, SnapshotKind::Baseline, None);
    assert!(
        matches!(result, Err(Error::UnsupportedFileType { .. })),
        "{result:?}"
    );
    assert_eq!(vault.read_head().expect("read HEAD"), None);
}
