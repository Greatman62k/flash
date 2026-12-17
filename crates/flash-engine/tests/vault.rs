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
