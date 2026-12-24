#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

use flash_engine::vault::{ObjectKind, Vault};
use flash_engine::{EntryKind, Error, ObjectId, Tree, TreeEntry};
use tempfile::TempDir;

fn test_home() -> (TempDir, PathBuf) {
    let temp = tempfile::tempdir().expect("create temp dir");
    let home = temp.path().join("flash-home");
    (temp, home)
}

fn new_vault() -> (TempDir, Vault) {
    let (temp, home) = test_home();
    let root = home.join("projects/p1");
    let vault = Vault::create(&root).expect("create vault");
    (temp, vault)
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).expect("stat path").permissions().mode() & 0o777
}

#[test]
fn creates_private_vault_layout() {
    let (temp, home) = test_home();
    let root = home.join("projects/p1");
    let vault = Vault::create(&root).expect("create vault");

    for dir in [
        root.clone(),
        root.join("objects"),
        root.join("objects/blob"),
        root.join("objects/tree"),
        root.join("objects/snap"),
    ] {
        assert!(dir.is_dir(), "{} should be a directory", dir.display());
    }
    for file in [root.join("FORMAT"), root.join("HEAD"), root.join("lock")] {
        assert!(file.is_file(), "{} should be a file", file.display());
    }

    let format = fs::read_to_string(root.join("FORMAT")).expect("read FORMAT");
    assert!(format.contains("version=1"));
    assert!(format.contains("hash="));
    assert_eq!(vault.read_head().expect("read HEAD"), None);

    #[cfg(unix)]
    {
        for dir in [
            root.clone(),
            root.join("objects"),
            root.join("objects/blob"),
            root.join("objects/tree"),
            root.join("objects/snap"),
        ] {
            assert_eq!(mode(&dir), 0o700, "{} must be private", dir.display());
        }
        for file in [root.join("FORMAT"), root.join("HEAD"), root.join("lock")] {
            assert_eq!(mode(&file), 0o600, "{} must be private", file.display());
        }
    }

    let reopened = Vault::open(&root).expect("reopen vault");
    assert_eq!(reopened.root(), root.as_path());
    drop(temp);
}

#[test]
fn stores_identical_blobs_once() {
    let (temp, vault) = new_vault();
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    fs::write(&first, b"same").expect("write first");
    fs::write(&second, b"same").expect("write second");

    let first_id = vault.put_blob_from_file(&first).expect("store first");
    let second_id = vault.put_blob_from_file(&second).expect("store second");

    assert_eq!(first_id, second_id);
    assert_eq!(first_id, ObjectId::from_content(b"same"));
    assert_eq!(
        vault
            .read_object(ObjectKind::Blob, first_id)
            .expect("read blob"),
        b"same"
    );

    let object_path = vault.object_path(ObjectKind::Blob, first_id);
    assert!(object_path.is_file());
    assert_eq!(mode(&object_path), 0o600);

    let object_count = fs::read_dir(vault.root().join("objects/blob"))
        .expect("read blob dir")
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .chars()
                .all(|character| character.is_ascii_hexdigit())
        })
        .count();
    assert_eq!(object_count, 1);
}

#[test]
fn stores_and_reads_tree_objects() {
    let (_temp, vault) = new_vault();
    let tree = Tree::new(vec![
        TreeEntry::new(
            b"a.txt".to_vec(),
            EntryKind::File,
            ObjectId::from_content(b"a"),
        ),
        TreeEntry::new(
            b"bin".to_vec(),
            EntryKind::ExecutableFile,
            ObjectId::from_content(b"bin"),
        ),
    ])
    .expect("valid tree");

    let id = vault.put_tree(&tree).expect("store tree");
    assert_eq!(id, tree.id());

    let bytes = vault.read_object(ObjectKind::Tree, id).expect("read tree");
    let decoded = Tree::decode(&bytes).expect("decode tree");
    assert_eq!(decoded, tree);
}

#[test]
fn head_is_replaced_atomically() {
    let (_temp, vault) = new_vault();
    let first = ObjectId::from_content(b"first");
    let second = ObjectId::from_content(b"second");

    assert_eq!(vault.read_head().expect("empty HEAD"), None);
    vault.write_head(first).expect("write first HEAD");
    assert_eq!(vault.read_head().expect("read first HEAD"), Some(first));
    vault.write_head(second).expect("write second HEAD");
    assert_eq!(vault.read_head().expect("read second HEAD"), Some(second));

    let head = fs::read_to_string(vault.root().join("HEAD")).expect("read HEAD file");
    assert_eq!(head, format!("{}\n", second.to_hex()));
}

#[test]
fn lock_prevents_a_second_writer_until_released() {
    let (_temp, vault) = new_vault();
    let lock = vault.try_lock().expect("try lock").expect("acquire lock");
    assert!(vault.try_lock().expect("try second lock").is_none());
    drop(lock);
    assert!(vault.try_lock().expect("try after release").is_some());
}

#[test]
fn a_leftover_temp_file_does_not_corrupt_the_vault() {
    let (temp, vault) = new_vault();
    let killed_temp = vault.root().join("objects/blob/.tmp-killed");
    fs::write(&killed_temp, b"partial write").expect("write leftover temp");

    let reopened = Vault::open(vault.root()).expect("open after killed save");
    let source = temp.path().join("source");
    fs::write(&source, b"ok").expect("write source");
    let id = reopened.put_blob_from_file(&source).expect("store source");

    assert_eq!(
        reopened
            .read_object(ObjectKind::Blob, id)
            .expect("read blob"),
        b"ok"
    );
    assert_eq!(reopened.read_head().expect("read HEAD"), None);
}

#[test]
fn corrupted_object_is_detected() {
    let (temp, vault) = new_vault();
    let source = temp.path().join("source");
    fs::write(&source, b"good").expect("write source");
    let id = vault.put_blob_from_file(&source).expect("store source");

    let path = vault.object_path(ObjectKind::Blob, id);
    fs::write(&path, b"bad").expect("corrupt object");

    assert!(matches!(
        vault.read_object(ObjectKind::Blob, id),
        Err(Error::CorruptObject { .. })
    ));
}

#[test]
fn open_repairs_private_permissions_on_existing_layout_and_files() {
    let (temp, vault) = new_vault();
    let source = temp.path().join("source");
    fs::write(&source, b"data").expect("write source");
    let id = vault.put_blob_from_file(&source).expect("store blob");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        for dir in [
            vault.root().to_path_buf(),
            vault.root().join("objects"),
            vault.root().join("objects/blob"),
            vault.root().join("objects/tree"),
            vault.root().join("objects/snap"),
        ] {
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))
                .expect("loosen directory permissions");
        }
        for file in [
            vault.root().join("FORMAT"),
            vault.root().join("HEAD"),
            vault.root().join("lock"),
            vault.object_path(ObjectKind::Blob, id),
        ] {
            fs::set_permissions(&file, fs::Permissions::from_mode(0o644))
                .expect("loosen file permissions");
        }
    }

    let reopened = Vault::open(vault.root()).expect("open vault");

    #[cfg(unix)]
    {
        for dir in [
            reopened.root().to_path_buf(),
            reopened.root().join("objects"),
            reopened.root().join("objects/blob"),
            reopened.root().join("objects/tree"),
            reopened.root().join("objects/snap"),
        ] {
            assert_eq!(mode(&dir), 0o700, "{} must be private", dir.display());
        }
        for file in [
            reopened.root().join("FORMAT"),
            reopened.root().join("HEAD"),
            reopened.root().join("lock"),
        ] {
            assert_eq!(mode(&file), 0o600, "{} must be private", file.display());
        }
        // Stored objects are repaired by hardening, not by opening.
        reopened.harden().expect("harden vault");
        assert_eq!(mode(&reopened.object_path(ObjectKind::Blob, id)), 0o600);
    }
}

#[cfg(unix)]
#[test]
fn open_rejects_symlinked_vault_layout_components() {
    use std::os::unix::fs::symlink;

    let (temp, vault) = new_vault();
    let external = temp.path().join("external");
    fs::create_dir_all(&external).expect("create external dir");
    let blob_dir = vault.root().join("objects/blob");
    fs::remove_dir(&blob_dir).expect("remove blob dir");
    symlink(&external, &blob_dir).expect("replace blob dir with symlink");

    assert!(matches!(
        Vault::open(vault.root()),
        Err(Error::InvalidVaultLayout { .. })
    ));

    let (temp2, vault2) = new_vault();
    let external_file = temp2.path().join("external-format");
    fs::write(&external_file, b"not a vault").expect("write external file");
    fs::remove_file(vault2.root().join("FORMAT")).expect("remove FORMAT");
    symlink(&external_file, vault2.root().join("FORMAT")).expect("replace FORMAT with symlink");

    assert!(matches!(
        Vault::open(vault2.root()),
        Err(Error::InvalidVaultLayout { .. })
    ));
}

#[cfg(unix)]
#[test]
fn put_blob_from_file_does_not_follow_a_symlink_source() {
    use std::os::unix::fs::symlink;

    let (temp, vault) = new_vault();
    let external = temp.path().join("external");
    fs::write(&external, b"secret outside workspace").expect("write external");
    let link = temp.path().join("link");
    symlink(&external, &link).expect("create symlink");

    assert!(matches!(
        vault.put_blob_from_file(&link),
        Err(Error::WorkspaceChanged { .. })
    ));
    let external_id = ObjectId::from_content(b"secret outside workspace");
    assert!(!vault.object_path(ObjectKind::Blob, external_id).exists());
}

#[test]
fn put_blob_from_file_rejects_a_directory_source() {
    let (temp, vault) = new_vault();
    let directory = temp.path().join("directory");
    fs::create_dir_all(&directory).expect("create directory");

    assert!(matches!(
        vault.put_blob_from_file(&directory),
        Err(Error::WorkspaceChanged { .. })
    ));
}

#[test]
fn hardening_cleans_old_vault_temp_files_but_keeps_fresh_ones() {
    use std::fs::FileTimes;
    use std::time::{Duration, SystemTime};

    let (_temp, vault) = new_vault();
    let object_dir = vault.root().join("objects/blob");
    let stale = object_dir.join(".tmp-stale-1");
    let stale_link = object_dir.join(".flash-link-stale-1");
    let fresh = object_dir.join(".tmp-fresh-1");
    fs::write(&stale, b"stale").expect("write stale temp");
    fs::write(&stale_link, b"stale").expect("write stale link temp");
    fs::write(&fresh, b"fresh").expect("write fresh temp");

    let old = SystemTime::now() - Duration::from_secs(2 * 60 * 60);
    for path in [&stale, &stale_link] {
        let file = fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open stale temp");
        file.set_times(FileTimes::new().set_modified(old))
            .expect("age temp file");
    }

    Vault::open(vault.root())
        .expect("reopen vault")
        .harden()
        .expect("harden vault");

    assert!(!stale.exists(), "stale temp file should be removed");
    assert!(
        !stale_link.exists(),
        "stale symlink temp file should be removed"
    );
    assert!(fresh.exists(), "fresh temp file must be preserved");
}

#[cfg(unix)]
#[test]
fn open_leaves_stored_objects_to_hardening() {
    use std::os::unix::fs::PermissionsExt;

    let (_temp, vault) = new_vault();
    let id = vault.put_bytes(ObjectKind::Blob, b"stored").expect("put");
    let object = vault.object_path(ObjectKind::Blob, id);
    let head = vault.root().join("HEAD");
    for path in [&object, &head] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o644)).expect("loosen");
    }
    let mode =
        |path: &std::path::Path| fs::metadata(path).expect("stat").permissions().mode() & 0o777;

    let reopened = Vault::open(vault.root()).expect("reopen");
    assert_eq!(
        mode(&head),
        0o600,
        "the vault's own files are still repaired"
    );
    assert_eq!(mode(&object), 0o644, "open must not walk stored objects");

    reopened.harden().expect("harden");
    assert_eq!(mode(&object), 0o600);
}

#[cfg(unix)]
#[test]
fn a_symlinked_object_is_still_refused_when_it_is_needed() {
    use std::os::unix::fs::symlink;

    let (temp, vault) = new_vault();
    let id = vault.put_bytes(ObjectKind::Blob, b"stored").expect("put");
    let object = vault.object_path(ObjectKind::Blob, id);
    let outside = temp.path().join("outside");
    fs::write(&outside, b"stored").expect("write");
    fs::remove_file(&object).expect("remove");
    symlink(&outside, &object).expect("link");

    let reopened = Vault::open(vault.root()).expect("reopen");

    assert!(matches!(
        reopened.put_bytes(ObjectKind::Blob, b"stored"),
        Err(Error::InvalidVaultLayout { .. })
    ));
}
