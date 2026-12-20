#![forbid(unsafe_code)]

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Command;

use flash_engine::checkpoint::{build_snapshot_report, checkpoint, commit_snapshot};
use flash_engine::history::history;
use flash_engine::restore::{
    RestoreAction, preview_restore, restore_in_place, restore_to_new_dir,
    restore_to_new_dir_filtered,
};
use flash_engine::vault::{ObjectKind, Vault};
use flash_engine::workspace::{ScanPolicy, scan_workspace};
use flash_engine::{EntryKind, Error, ObjectId, SnapshotKind, Tree};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tempfile::tempdir;

fn real_git() -> PathBuf {
    let mut candidates = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            candidates.push(dir.join("git"));
        }
    }
    for fallback in [
        "/usr/bin/git",
        "/usr/local/bin/git",
        "/bin/git",
        "/opt/homebrew/bin/git",
    ] {
        candidates.push(PathBuf::from(fallback));
    }
    for candidate in candidates {
        if is_flash_wrapper(&candidate) || !is_executable(&candidate) {
            continue;
        }
        return candidate;
    }
    panic!("could not find a real git executable");
}

fn is_flash_wrapper(path: &Path) -> bool {
    let text = path.to_string_lossy();
    if text.ends_with("/flash/bin/git") {
        return true;
    }
    match fs::canonicalize(path) {
        Ok(canonical) => canonical
            .file_name()
            .is_some_and(|name| name == std::ffi::OsStr::new("flash")),
        Err(_) => false,
    }
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn git(dir: &Path, args: &[&str]) {
    let flash_home = tempdir().expect("temp flash home");
    let output = Command::new(real_git())
        .env("FLASH_HOME", flash_home.path())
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
    let flash_home = tempdir().expect("temp flash home");
    let fsck = Command::new(real_git())
        .env("FLASH_HOME", flash_home.path())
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
fn restore_replaces_blocking_directory_and_pre_restore_recovers_it() {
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
    fs::write(workspace.join("b.txt/inside.txt"), b"inside").expect("write inside");

    let report = restore_in_place(&vault, snapshot, &workspace, false)
        .expect("restore replaces the blocking directory");
    assert_eq!(fs::read(workspace.join("a.txt")).expect("read a"), b"a");
    assert!(workspace.join("b.txt").is_file());
    assert_eq!(fs::read(workspace.join("b.txt")).expect("read b"), b"b");

    restore_in_place(&vault, report.pre_restore_snapshot, &workspace, false)
        .expect("recover pre-restore state");
    assert!(workspace.join("b.txt").is_dir());
    assert_eq!(
        fs::read(workspace.join("b.txt/inside.txt")).expect("read inside"),
        b"inside"
    );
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

#[test]
fn in_place_restore_of_snapshot_without_git_preserves_git_metadata() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    git(&workspace, &["init"]);
    git(&workspace, &["config", "user.email", "flash@example.com"]);
    git(&workspace, &["config", "user.name", "Flash Test"]);
    fs::write(workspace.join("file.txt"), b"v1").expect("write v1");
    git(&workspace, &["add", "file.txt"]);
    git(&workspace, &["commit", "-m", "initial"]);

    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let policy = ScanPolicy {
        skip_directories: vec![std::ffi::OsString::from(".git")],
        ..ScanPolicy::checkpoint()
    };
    let report = build_snapshot_report(&vault, &workspace, SnapshotKind::Auto, None, &policy)
        .expect("timeline snapshot");
    commit_snapshot(&vault, report.built.snapshot_id).expect("commit timeline");
    fs::write(workspace.join("file.txt"), b"v2").expect("write v2");

    let head_before = fs::read(workspace.join(".git/HEAD")).expect("read HEAD");
    let config_before = fs::read(workspace.join(".git/config")).expect("read config");

    restore_in_place(&vault, report.built.snapshot_id, &workspace, true)
        .expect("restore timeline snapshot");

    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read file"),
        b"v1"
    );
    assert_eq!(
        fs::read(workspace.join(".git/HEAD")).expect("read HEAD after"),
        head_before
    );
    assert_eq!(
        fs::read(workspace.join(".git/config")).expect("read config after"),
        config_before
    );
    assert!(workspace.join(".git/objects").is_dir());
}

#[test]
fn non_exact_restore_removes_only_documented_git_metadata() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join(".git")).expect("create .git");
    fs::write(workspace.join(".git/HEAD"), b"ref: refs/heads/main\n").expect("write HEAD");
    fs::write(workspace.join("file.txt"), b"content").expect("write file");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot = checkpoint(&vault, &workspace, SnapshotKind::Guard, None).expect("checkpoint");

    fs::write(workspace.join(".git/HEAD"), b"ref: refs/heads/other\n").expect("change HEAD");
    fs::write(workspace.join(".git/config"), b"[core]\n").expect("add config");
    fs::create_dir_all(workspace.join(".git/hooks")).expect("create hooks");
    fs::write(workspace.join(".git/hooks/pre-commit"), b"#!/bin/sh\n").expect("add hook");
    fs::create_dir_all(workspace.join(".git/refs/heads")).expect("create refs");
    fs::write(
        workspace.join(".git/refs/heads/extra"),
        b"0123456789012345678901234567890123456789\n",
    )
    .expect("add extra ref");

    restore_in_place(&vault, snapshot, &workspace, false).expect("restore");

    assert_eq!(
        fs::read(workspace.join(".git/HEAD")).expect("read HEAD"),
        b"ref: refs/heads/main\n"
    );
    assert!(workspace.join(".git/config").is_file());
    assert!(workspace.join(".git/hooks/pre-commit").is_file());
    assert!(!workspace.join(".git/refs/heads/extra").exists());
}

#[test]
fn restore_replaces_file_with_directory_and_directory_with_file() {
    let temp = tempdir_or_temp();
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join("y")).expect("create y");
    fs::write(workspace.join("x"), b"file x").expect("write x");
    fs::write(workspace.join("y/inner.txt"), b"inner").expect("write inner");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot =
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");

    fs::remove_file(workspace.join("x")).expect("remove x");
    fs::create_dir_all(workspace.join("x")).expect("create x dir");
    fs::write(workspace.join("x/child.txt"), b"child").expect("write child");
    fs::remove_dir_all(workspace.join("y")).expect("remove y dir");
    fs::write(workspace.join("y"), b"file y").expect("write y file");

    let preview = preview_restore(&vault, snapshot, &workspace, false).expect("preview");
    assert!(
        preview
            .changes
            .iter()
            .any(|change| change.path == Path::new("x") && change.action == RestoreAction::Modify),
        "{:?}",
        preview.changes
    );
    assert!(
        preview.changes.iter().any(|change| {
            change.path == Path::new("x/child.txt") && change.action == RestoreAction::Remove
        }),
        "{:?}",
        preview.changes
    );
    assert!(
        preview
            .changes
            .iter()
            .any(|change| change.path == Path::new("y") && change.action == RestoreAction::Modify),
        "{:?}",
        preview.changes
    );

    restore_in_place(&vault, snapshot, &workspace, false).expect("restore");

    assert!(workspace.join("x").is_file());
    assert_eq!(fs::read(workspace.join("x")).expect("read x"), b"file x");
    assert!(workspace.join("y").is_dir());
    assert_eq!(
        fs::read(workspace.join("y/inner.txt")).expect("read inner"),
        b"inner"
    );
}

#[test]
fn exact_restore_removes_extra_directories_and_preview_lists_them() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join("present/empty")).expect("create present");
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot =
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");

    fs::create_dir_all(workspace.join("extra/empty")).expect("create extra");
    fs::create_dir_all(workspace.join("extra2")).expect("create extra2");

    let preview = preview_restore(&vault, snapshot, &workspace, true).expect("exact preview");
    assert!(
        preview.changes.iter().any(|change| {
            change.path == Path::new("extra2") && change.action == RestoreAction::Remove
        }),
        "{:?}",
        preview.changes
    );
    assert!(
        preview.changes.iter().any(|change| {
            change.path == Path::new("extra") && change.action == RestoreAction::Remove
        }),
        "{:?}",
        preview.changes
    );

    restore_in_place(&vault, snapshot, &workspace, true).expect("exact restore");

    assert!(!workspace.join("extra").exists());
    assert!(!workspace.join("extra2").exists());
    assert!(workspace.join("present/empty").is_dir());
}

fn tempdir_or_temp() -> tempfile::TempDir {
    tempdir().expect("temp dir")
}

#[cfg(unix)]
#[test]
fn in_place_restore_into_read_only_and_zero_mode_directories() {
    use std::os::unix::fs::PermissionsExt;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).expect("stat path").permissions().mode() & 0o7777
    }

    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join("dir")).expect("create dir");
    fs::write(workspace.join("dir/file.txt"), b"v1").expect("write v1");
    fs::set_permissions(workspace.join("dir"), fs::Permissions::from_mode(0o755))
        .expect("set dir mode");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot =
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");

    fs::write(workspace.join("dir/file.txt"), b"v2").expect("write v2");
    fs::set_permissions(workspace.join("dir"), fs::Permissions::from_mode(0o500))
        .expect("make dir read-only");
    restore_in_place(&vault, snapshot, &workspace, false).expect("restore read-only dir");
    assert_eq!(
        fs::read(workspace.join("dir/file.txt")).expect("read file"),
        b"v1"
    );
    assert_eq!(mode(&workspace.join("dir")), 0o755);

    fs::write(workspace.join("dir/file.txt"), b"v3").expect("write v3");
    fs::set_permissions(workspace.join("dir"), fs::Permissions::from_mode(0o000))
        .expect("make dir zero mode");
    restore_in_place(&vault, snapshot, &workspace, false).expect("restore zero-mode dir");
    assert_eq!(
        fs::read(workspace.join("dir/file.txt")).expect("read file"),
        b"v1"
    );
    assert_eq!(mode(&workspace.join("dir")), 0o755);
}

#[test]
fn in_place_restore_waits_for_git_locks() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join(".git")).expect("create .git");
    fs::write(workspace.join(".git/HEAD"), b"ref: refs/heads/main\n").expect("write HEAD");
    fs::write(workspace.join("file.txt"), b"v1").expect("write v1");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot =
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");

    fs::write(workspace.join("file.txt"), b"v2").expect("write v2");
    let lock = workspace.join(".git/index.lock");
    fs::write(&lock, b"lock").expect("write lock");
    let lock_path = lock.clone();
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(250));
        let _ = fs::remove_file(&lock_path);
    });
    let started = Instant::now();
    restore_in_place(&vault, snapshot, &workspace, false).expect("restore waits for lock");
    let elapsed = started.elapsed();
    handle.join().expect("join lock remover");
    assert!(
        elapsed >= Duration::from_millis(200),
        "restore did not wait for git lock: {elapsed:?}"
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read file"),
        b"v1"
    );
    assert!(!lock.exists());
}

#[test]
fn in_place_restore_blocks_on_persistent_git_lock() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join(".git")).expect("create .git");
    fs::write(workspace.join(".git/HEAD"), b"ref: refs/heads/main\n").expect("write HEAD");
    fs::write(workspace.join("file.txt"), b"v1").expect("write v1");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot =
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");

    fs::write(workspace.join("file.txt"), b"v2").expect("write v2");
    fs::write(workspace.join(".git/index.lock"), b"lock").expect("write lock");

    let result = restore_in_place(&vault, snapshot, &workspace, false);
    assert!(matches!(result, Err(Error::GitLocked { .. })), "{result:?}");
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read file"),
        b"v2"
    );
}

#[test]
fn restore_round_trips_a_file_larger_than_the_stream_buffer() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let data: Vec<u8> = (0..(1024 * 1024))
        .map(|index| (index % 251) as u8)
        .collect();
    fs::write(workspace.join("large.bin"), &data).expect("write large file");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot =
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");

    fs::remove_file(workspace.join("large.bin")).expect("remove large file");
    let restored = temp.path().join("restored");
    restore_to_new_dir(&vault, snapshot, &restored).expect("restore to new dir");
    assert_eq!(
        fs::read(restored.join("large.bin")).expect("read restored"),
        data
    );

    restore_in_place(&vault, snapshot, &workspace, false).expect("restore in place");
    assert_eq!(
        fs::read(workspace.join("large.bin")).expect("read in place"),
        data
    );
}

#[cfg(unix)]
#[test]
fn in_place_restore_into_zero_mode_workspace_root() {
    use std::os::unix::fs::PermissionsExt;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).expect("stat path").permissions().mode() & 0o7777
    }

    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("file.txt"), b"v1").expect("write v1");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot =
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");

    fs::write(workspace.join("file.txt"), b"v2").expect("write v2");
    fs::set_permissions(&workspace, fs::Permissions::from_mode(0o000))
        .expect("make workspace root zero mode");
    restore_in_place(&vault, snapshot, &workspace, false).expect("restore zero-mode root");
    assert_eq!(mode(&workspace), 0o000);
    fs::set_permissions(&workspace, fs::Permissions::from_mode(0o700))
        .expect("make workspace readable for assertion");
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read file"),
        b"v1"
    );
}

#[cfg(unix)]
#[test]
fn restore_dir_to_file_does_not_apply_old_directory_mode_to_the_file() {
    use std::os::unix::fs::PermissionsExt;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).expect("stat path").permissions().mode() & 0o7777
    }

    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("x"), b"file").expect("write file");
    fs::set_permissions(workspace.join("x"), fs::Permissions::from_mode(0o644))
        .expect("set file mode");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot =
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");

    fs::remove_file(workspace.join("x")).expect("remove file");
    fs::create_dir_all(workspace.join("x")).expect("create dir");
    fs::write(workspace.join("x/child.txt"), b"child").expect("write child");
    fs::set_permissions(workspace.join("x"), fs::Permissions::from_mode(0o500))
        .expect("make dir read-only");

    restore_in_place(&vault, snapshot, &workspace, false).expect("restore");

    assert!(workspace.join("x").is_file());
    assert_eq!(fs::read(workspace.join("x")).expect("read x"), b"file");
    assert_eq!(mode(&workspace.join("x")), 0o644);
}

fn blob_id_of(vault: &Vault, snapshot_id: ObjectId, name: &[u8]) -> ObjectId {
    let snapshot = vault.read_snapshot(snapshot_id).expect("read snapshot");
    let mut files = HashMap::new();
    snapshot_files(vault, snapshot.root, b"", &mut files);
    files.get(name).expect("entry").1
}

#[test]
fn restore_verifies_the_blobs_it_will_write_before_changing_anything() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("a.txt"), b"a").expect("write a");
    fs::write(workspace.join("b.txt"), b"b").expect("write b");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let first = checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("first");

    let b_id = blob_id_of(&vault, first, b"b.txt");
    fs::write(vault.object_path(ObjectKind::Blob, b_id), b"corrupt").expect("corrupt b");
    fs::write(workspace.join("a.txt"), b"edited").expect("edit a");
    fs::write(workspace.join("c.txt"), b"extra").expect("add c");

    let result = restore_in_place(&vault, first, &workspace, true);
    assert!(matches!(result, Err(Error::CorruptObject { .. })));
    // Nothing was deleted or rewritten, not even the extra file or `a.txt`.
    assert_eq!(
        fs::read(workspace.join("a.txt")).expect("read a"),
        b"edited"
    );
    assert_eq!(fs::read(workspace.join("c.txt")).expect("read c"), b"extra");
}

#[test]
fn a_preview_does_not_hash_blobs_and_says_so() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("a.txt"), b"a").expect("write a");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let first = checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("first");
    let a_id = blob_id_of(&vault, first, b"a.txt");
    fs::write(vault.object_path(ObjectKind::Blob, a_id), b"corrupt").expect("corrupt a");
    fs::write(workspace.join("a.txt"), b"edited").expect("edit a");

    let preview = preview_restore(&vault, first, &workspace, false).expect("preview");
    assert!(!preview.blobs_verified);
    assert_eq!(preview.changes.len(), 1);
    assert!(restore_in_place(&vault, first, &workspace, false).is_err());
}

#[test]
fn in_place_restore_cleans_stale_restore_temp_files() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(workspace.join("dir")).expect("create dir");
    fs::write(workspace.join("file.txt"), b"good").expect("write file");
    fs::write(workspace.join("dir/other.txt"), b"other").expect("write other");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot_id =
        checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("checkpoint");

    let stale_root = workspace.join(".flash-restore-999999-123456789-0");
    let stale_dir = workspace.join("dir/.flash-restore-999999-123456789-1");
    let keep = workspace.join(".flash-restore-not-a-temp");
    fs::write(&stale_root, b"partial").expect("write stale root temp");
    fs::write(&stale_dir, b"partial").expect("write stale dir temp");
    fs::write(&keep, b"user file").expect("write user file");

    restore_in_place(&vault, snapshot_id, &workspace, false).expect("restore in place");

    assert!(!stale_root.exists(), "stale root temp was not removed");
    assert!(
        !stale_dir.exists(),
        "stale subdirectory temp was not removed"
    );
    assert!(keep.exists(), "a non-matching user file must be kept");
    assert_eq!(fs::read(workspace.join("file.txt")).expect("read"), b"good");
}

#[test]
fn restore_to_new_dir_cleans_stale_restore_temp_files_before_emptiness_check() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    fs::write(workspace.join("file.txt"), b"good").expect("write file");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let snapshot_id =
        checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("checkpoint");

    let target = temp.path().join("restored");
    fs::create_dir_all(&target).expect("create target");
    let stale = target.join(".flash-restore-999999-123456789-0");
    fs::write(&stale, b"partial").expect("write stale temp");

    restore_to_new_dir(&vault, snapshot_id, &target).expect("restore to new dir");

    assert!(!stale.exists(), "stale temp in the target was not removed");
    assert_eq!(fs::read(target.join("file.txt")).expect("read"), b"good");
}
