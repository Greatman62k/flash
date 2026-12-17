#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Command;

use flash_engine::checkpoint::checkpoint;
use flash_engine::history::history;
use flash_engine::restore::{
    RestoreAction, preview_restore, restore_in_place, restore_to_new_dir,
    restore_to_new_dir_filtered,
};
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
            EntryKind::Directory => {
                out.insert(path.clone(), (EntryKind::Directory, entry.id()));
                snapshot_files(vault, entry.id(), &path, out);
            }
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
        match kind {
            EntryKind::Directory => {
                assert!(path.is_dir(), "restored path is not a directory: {path:?}");
            }
            EntryKind::File | EntryKind::ExecutableFile => {
                let blob = vault.read_object(ObjectKind::Blob, *id).expect("read blob");
                assert_eq!(fs::read(&path).expect("read restored file"), blob);
            }
            EntryKind::Symlink => {
                let blob = vault.read_object(ObjectKind::Blob, *id).expect("read blob");
                #[cfg(unix)]
                {
                    use std::os::unix::ffi::OsStrExt;
                    let target = fs::read_link(&path).expect("read restored symlink");
                    assert_eq!(target.as_os_str().as_bytes(), blob.as_slice());
                }
            }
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
    files
        .values()
        .find(|(kind, _)| *kind != EntryKind::Directory)
        .expect("snapshot has a blob")
        .1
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

#[test]
fn filtered_restore_changes_only_requested_paths() {
    use flash_engine::restore::{
        preview_restore_filtered, restore_in_place_filtered, restore_to_new_dir_filtered,
    };

    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join("dir")).expect("create workspace");
    fs::write(workspace.join("a.txt"), b"a1").expect("write a1");
    fs::write(workspace.join("b.txt"), b"b1").expect("write b1");
    fs::write(workspace.join("dir/c.txt"), b"c1").expect("write c1");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let first = checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("first");

    fs::write(workspace.join("a.txt"), b"a2").expect("write a2");
    fs::write(workspace.join("b.txt"), b"b2").expect("write b2");
    fs::write(workspace.join("dir/c.txt"), b"c2").expect("write c2");
    let only_a = [std::path::PathBuf::from("a.txt")];
    let preview = preview_restore_filtered(&vault, first, &workspace, false, &only_a)
        .expect("filtered preview");
    assert_eq!(preview.changes.len(), 1);
    assert_eq!(preview.changes[0].path, Path::new("a.txt"));

    restore_in_place_filtered(&vault, first, &workspace, false, &only_a)
        .expect("filtered in-place restore");
    assert_eq!(fs::read(workspace.join("a.txt")).expect("read a"), b"a1");
    assert_eq!(fs::read(workspace.join("b.txt")).expect("read b"), b"b2");
    assert_eq!(
        fs::read(workspace.join("dir/c.txt")).expect("read c"),
        b"c2"
    );

    let only_dir = [std::path::PathBuf::from("dir")];
    let target = temp.path().join("restored-dir");
    restore_to_new_dir_filtered(&vault, first, &target, &only_dir).expect("filtered to new dir");
    assert_eq!(
        fs::read(target.join("dir/c.txt")).expect("read restored c"),
        b"c1"
    );
    assert!(!target.join("a.txt").exists());
    assert!(!target.join("b.txt").exists());
}

#[test]
fn filtered_restore_exact_does_not_remove_files_outside_the_filter() {
    use flash_engine::restore::restore_in_place_filtered;

    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join("dir")).expect("create workspace");
    fs::write(workspace.join("dir/keep.txt"), b"keep").expect("write keep");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let first = checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("first");
    fs::write(workspace.join("dir/extra.txt"), b"extra").expect("write extra");
    fs::write(workspace.join("outside.txt"), b"outside").expect("write outside");

    let only_dir = [std::path::PathBuf::from("dir")];
    restore_in_place_filtered(&vault, first, &workspace, true, &only_dir)
        .expect("exact filtered restore");
    assert!(!workspace.join("dir/extra.txt").exists());
    assert!(workspace.join("outside.txt").exists());
}

#[test]
fn filtered_restore_verifies_only_needed_objects_and_rejects_unknown_paths() {
    use flash_engine::restore::{restore_in_place_filtered, restore_to_new_dir_filtered};

    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("a.txt"), b"a").expect("write a");
    fs::write(workspace.join("b.txt"), b"b").expect("write b");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let first = checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("first");

    let b_id = {
        let snapshot = vault.read_snapshot(first).expect("read snapshot");
        let mut files = HashMap::new();
        snapshot_files(&vault, snapshot.root, b"", &mut files);
        files.get(b"b.txt".as_slice()).expect("b entry").1
    };
    fs::write(vault.object_path(ObjectKind::Blob, b_id), b"corrupt").expect("corrupt b");

    let only_a = [std::path::PathBuf::from("a.txt")];
    let target = temp.path().join("target");
    restore_to_new_dir_filtered(&vault, first, &target, &only_a).expect("filtered restore");
    assert_eq!(fs::read(target.join("a.txt")).expect("read a"), b"a");

    let missing = [std::path::PathBuf::from("missing.txt")];
    assert!(
        restore_to_new_dir_filtered(&vault, first, &temp.path().join("empty"), &missing).is_err()
    );
    assert!(restore_in_place_filtered(&vault, first, &workspace, false, &missing).is_err());
    let invalid = [std::path::PathBuf::from("../escape")];
    assert!(restore_in_place_filtered(&vault, first, &workspace, false, &invalid).is_err());
}

#[cfg(unix)]
#[test]
fn restore_preserves_unix_modes_and_recreates_empty_directories() {
    use std::os::unix::fs::PermissionsExt;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).expect("stat path").permissions().mode() & 0o7777
    }

    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join("private")).expect("create private dir");
    fs::create_dir_all(workspace.join("empty/a/b")).expect("create empty dirs");
    fs::write(workspace.join("private/env"), b"secret").expect("write env");
    fs::write(workspace.join("private/shared"), b"shared").expect("write shared");
    fs::write(workspace.join("private/limited"), b"limited").expect("write limited");
    fs::set_permissions(
        workspace.join("private/env"),
        fs::Permissions::from_mode(0o600),
    )
    .expect("set env mode");
    fs::set_permissions(
        workspace.join("private/shared"),
        fs::Permissions::from_mode(0o640),
    )
    .expect("set shared mode");
    fs::set_permissions(
        workspace.join("private/limited"),
        fs::Permissions::from_mode(0o750),
    )
    .expect("set limited mode");
    fs::set_permissions(workspace.join("private"), fs::Permissions::from_mode(0o700))
        .expect("set private mode");

    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot =
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");
    let restored = temp.path().join("restored");
    restore_to_new_dir(&vault, snapshot, &restored).expect("restore");

    assert_eq!(mode(&restored.join("private/env")), 0o600);
    assert_eq!(mode(&restored.join("private/shared")), 0o640);
    assert_eq!(mode(&restored.join("private/limited")), 0o750);
    assert_eq!(mode(&restored.join("private")), 0o700);
    assert!(restored.join("empty/a/b").is_dir());

    let filtered = temp.path().join("filtered");
    restore_to_new_dir_filtered(
        &vault,
        snapshot,
        &filtered,
        &[std::path::PathBuf::from("private/env")],
    )
    .expect("filtered restore");
    assert_eq!(mode(&filtered.join("private")), 0o700);
    assert_eq!(mode(&filtered.join("private/env")), 0o600);
}

#[test]
fn restore_to_rejects_symlinked_targets_and_parents() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("file.txt"), b"content").expect("write file");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot =
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");

    let external = temp.path().join("external");
    fs::create_dir_all(&external).expect("create external dir");
    let link_target = temp.path().join("link-target");
    fs::create_dir_all(&link_target).expect("create link target");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&link_target, temp.path().join("target-link"))
        .expect("create target link");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&external, temp.path().join("parent-link"))
        .expect("create parent link");

    #[cfg(unix)]
    {
        let result = restore_to_new_dir(&vault, snapshot, &temp.path().join("target-link"));
        assert!(matches!(result, Err(Error::InvalidTarget { .. })));
        assert!(
            link_target
                .read_dir()
                .expect("read target")
                .next()
                .is_none()
        );

        let result =
            restore_to_new_dir(&vault, snapshot, &temp.path().join("parent-link/restored"));
        assert!(matches!(result, Err(Error::InvalidTarget { .. })));
        assert!(external.read_dir().expect("read external").next().is_none());

        let tricky = temp.path().join("missing-parent/../parent-link/restored");
        let result = restore_to_new_dir(&vault, snapshot, &tricky);
        assert!(matches!(result, Err(Error::InvalidTarget { .. })));
        assert!(external.read_dir().expect("read external").next().is_none());
    }
}

#[test]
fn restore_failure_surfaces_the_pre_restore_snapshot() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("a.txt"), b"a").expect("write a");
    fs::write(workspace.join("b.txt"), b"b").expect("write b");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot =
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");

    fs::remove_file(workspace.join("a.txt")).expect("remove a");
    fs::remove_file(workspace.join("b.txt")).expect("remove b");
    fs::create_dir_all(workspace.join("b.txt")).expect("create blocking directory");
    let result = restore_in_place(&vault, snapshot, &workspace, false);
    let message = result.expect_err("restore must fail").to_string();
    assert!(message.contains("pre-restore snapshot"), "{message}");
    assert!(message.contains("partially modified"), "{message}");
}

#[cfg(unix)]
#[test]
fn preview_reports_mode_only_changes() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("file.txt"), b"same").expect("write file");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot =
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");
    fs::set_permissions(
        workspace.join("file.txt"),
        fs::Permissions::from_mode(0o600),
    )
    .expect("set mode");

    let preview = preview_restore(&vault, snapshot, &workspace, false).expect("preview");
    assert!(
        preview
            .changes
            .iter()
            .any(|change| change.path.as_path() == Path::new("file.txt")
                && change.action == RestoreAction::Modify),
        "{:?}",
        preview.changes
    );
}

#[test]
fn preview_does_not_report_unchanged_directories() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join("dir")).expect("create dir");
    fs::write(workspace.join("dir/file.txt"), b"same").expect("write file");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot =
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");

    let preview = preview_restore(&vault, snapshot, &workspace, false).expect("preview");
    assert!(preview.changes.is_empty(), "{:?}", preview.changes);
}
