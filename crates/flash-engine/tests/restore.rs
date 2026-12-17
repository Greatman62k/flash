#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Command;

use flash_engine::checkpoint::checkpoint;
use flash_engine::history::history;
use flash_engine::restore::{RestoreAction, preview_restore, restore_in_place, restore_to_new_dir};
use flash_engine::vault::{ObjectKind, Vault};
use flash_engine::workspace::{ScanPolicy, scan_workspace};
use flash_engine::{EntryKind, Error, ObjectId, SnapshotKind, Tree};
use tempfile::tempdir;

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn snapshot_files(
    vault: &Vault,
    tree_id: ObjectId,
    prefix: &[u8],
    out: &mut HashMap<Vec<u8>, (EntryKind, ObjectId)>,
) {
    let tree = Tree::decode(
        &vault
            .read_object(ObjectKind::Tree, tree_id)
            .expect("read tree"),
    )
    .expect("decode tree");
    for entry in tree.entries() {
        let mut path = prefix.to_vec();
        if !path.is_empty() {
            path.push(b'/');
        }
        path.extend_from_slice(entry.name());
        match entry.kind() {
            EntryKind::Directory => snapshot_files(vault, entry.id(), &path, out),
            kind => {
                out.insert(path, (kind, entry.id()));
            }
        }
    }
}

fn assert_restored_matches_snapshot(vault: &Vault, snapshot_id: ObjectId, restored: &Path) {
    let snapshot = vault.read_snapshot(snapshot_id).expect("read snapshot");
    let mut files = HashMap::new();
    snapshot_files(vault, snapshot.root, b"", &mut files);

    for (path_bytes, (kind, id)) in &files {
        let path = restored.join(
            std::str::from_utf8(path_bytes)
                .expect("test paths are utf-8")
                .replace('/', std::path::MAIN_SEPARATOR_STR),
        );
        let blob = vault.read_object(ObjectKind::Blob, *id).expect("read blob");
        match kind {
            EntryKind::File | EntryKind::ExecutableFile => {
                assert_eq!(fs::read(&path).expect("read restored file"), blob);
            }
            EntryKind::Symlink => {
                #[cfg(unix)]
                {
                    use std::os::unix::ffi::OsStrExt;
                    let target = fs::read_link(&path).expect("read restored symlink");
                    assert_eq!(target.as_os_str().as_bytes(), blob.as_slice());
                }
            }
            EntryKind::Directory => {}
        }
    }

    let restored_entries =
        scan_workspace(restored, &ScanPolicy::checkpoint()).expect("scan restored");
    let restored_paths: HashSet<Vec<u8>> = restored_entries
        .iter()
        .map(|entry| entry.relative_path().to_string_lossy().as_bytes().to_vec())
        .collect();
    let snapshot_paths: HashSet<Vec<u8>> = files.keys().cloned().collect();
    assert_eq!(restored_paths, snapshot_paths);
}

fn first_blob(vault: &Vault, snapshot_id: ObjectId) -> ObjectId {
    let snapshot = vault.read_snapshot(snapshot_id).expect("read snapshot");
    let mut files = HashMap::new();
    snapshot_files(vault, snapshot.root, b"", &mut files);
    files.values().next().expect("snapshot has a blob").1
}

#[test]
fn s3_restored_copy_is_byte_identical_and_git_fsck_passes() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    git(&workspace, &["init"]);
    git(&workspace, &["config", "user.email", "flash@example.com"]);
    git(&workspace, &["config", "user.name", "Flash Test"]);
    fs::write(workspace.join("tracked.txt"), b"tracked").expect("write tracked");
    fs::write(workspace.join(".gitignore"), b"ignored.log\n").expect("write gitignore");
    fs::write(workspace.join("ignored.log"), b"ignored").expect("write ignored");
    git(&workspace, &["add", "tracked.txt", ".gitignore"]);
    git(&workspace, &["commit", "-m", "initial"]);
    fs::write(workspace.join("untracked.txt"), b"untracked").expect("write untracked");
    fs::write(workspace.join(".env"), b"secret").expect("write hidden");
    #[cfg(unix)]
    std::os::unix::fs::symlink("tracked.txt", workspace.join("link")).expect("create symlink");

    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot_id =
        checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("checkpoint");
    let restored = temp.path().join("restored");
    restore_to_new_dir(&vault, snapshot_id, &restored).expect("restore to new dir");

    assert_restored_matches_snapshot(&vault, snapshot_id, &restored);
    let fsck = Command::new("git")
        .arg("-C")
        .arg(&restored)
        .args(["fsck", "--full"])
        .output()
        .expect("run git fsck");
    assert!(
        fsck.status.success(),
        "git fsck failed: {}",
        String::from_utf8_lossy(&fsck.stderr)
    );
}

#[test]
fn s4_corrupted_object_stops_restore_before_writing() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("file.txt"), b"good").expect("write file");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot_id =
        checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("checkpoint");

    let blob_id = first_blob(&vault, snapshot_id);
    fs::write(vault.object_path(ObjectKind::Blob, blob_id), b"corrupt").expect("corrupt blob");

    let restored = temp.path().join("restored");
    let result = restore_to_new_dir(&vault, snapshot_id, &restored);
    assert!(matches!(result, Err(Error::CorruptObject { .. })));
    assert!(!restored.exists());

    let before = fs::read(workspace.join("file.txt")).expect("read before");
    let result = restore_in_place(&vault, snapshot_id, &workspace, false);
    assert!(matches!(result, Err(Error::CorruptObject { .. })));
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read after"),
        before
    );
    assert_eq!(vault.read_head().expect("read HEAD"), Some(snapshot_id));
}

#[test]
fn s5_pre_restore_state_can_be_restored() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("file.txt"), b"version one").expect("write v1");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let first = checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("first");

    fs::write(workspace.join("file.txt"), b"version two").expect("write v2");
    let report = restore_in_place(&vault, first, &workspace, false).expect("restore first");
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read restored v1"),
        b"version one"
    );
    assert_eq!(
        vault.read_head().expect("read HEAD"),
        Some(report.pre_restore_snapshot)
    );

    restore_in_place(&vault, report.pre_restore_snapshot, &workspace, false)
        .expect("restore pre-restore");
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read restored v2"),
        b"version two"
    );
}

#[test]
fn history_and_preview_describe_restore_changes() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("a.txt"), b"a1").expect("write a1");
    fs::write(workspace.join("b.txt"), b"b1").expect("write b1");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let first = checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("first");

    fs::write(workspace.join("a.txt"), b"a2").expect("write a2");
    fs::remove_file(workspace.join("b.txt")).expect("remove b");
    fs::write(workspace.join("c.txt"), b"c1").expect("write c");
    let second = checkpoint(&vault, &workspace, SnapshotKind::Auto, None).expect("second");

    let entries = history(&vault).expect("history");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].id, second);
    assert_eq!(entries[1].id, first);

    let preview = preview_restore(&vault, first, &workspace, false).expect("preview");
    assert!(preview.changes.iter().any(|change| {
        change.path.as_path() == Path::new("a.txt") && change.action == RestoreAction::Modify
    }));
    assert!(preview.changes.iter().any(|change| {
        change.path.as_path() == Path::new("b.txt") && change.action == RestoreAction::Add
    }));
    assert!(
        !preview
            .changes
            .iter()
            .any(|change| change.path.as_path() == Path::new("c.txt"))
    );

    let exact = preview_restore(&vault, first, &workspace, true).expect("exact preview");
    assert!(exact.changes.iter().any(|change| {
        change.path.as_path() == Path::new("c.txt") && change.action == RestoreAction::Remove
    }));
    assert_eq!(fs::read(workspace.join("a.txt")).expect("read a2"), b"a2");
}
