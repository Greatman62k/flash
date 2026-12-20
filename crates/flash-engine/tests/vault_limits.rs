#![forbid(unsafe_code)]

//! A vault can be given a size limit (`MAX_BYTES` in the vault directory), and a
//! sparse file whose holes would be stored as gigabytes of zeros is refused. In
//! both cases the checkpoint fails before anything is deleted or overwritten, so
//! a guarded command is blocked rather than run unprotected.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use flash_engine::checkpoint::checkpoint;
use flash_engine::vault::{Vault, quota};
use flash_engine::{SnapshotKind, project_status};
use tempfile::{TempDir, tempdir};

const GIB: u64 = 1024 * 1024 * 1024;

struct Fixture {
    _temp: TempDir,
    vault: Vault,
    workspace: PathBuf,
}

fn fixture() -> Fixture {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("workspace");
    fs::write(workspace.join("a.txt"), b"first").expect("write a");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    Fixture {
        _temp: temp,
        vault,
        workspace,
    }
}

fn take(f: &Fixture) -> flash_engine::Result<flash_engine::ObjectId> {
    checkpoint(&f.vault, &f.workspace, SnapshotKind::Guard, None)
}

fn set_limit(f: &Fixture, text: &str) {
    fs::write(f.vault.root().join("MAX_BYTES"), text).expect("write limit");
}

fn sparse_file(path: &Path, len: u64) {
    fs::File::create(path)
        .expect("create")
        .set_len(len)
        .expect("set_len");
    let blocks = fs::metadata(path).expect("stat").blocks() * 512;
    assert!(
        blocks < len / 2,
        "this filesystem does not make set_len files sparse ({blocks} of {len} bytes allocated); run the test on ext4, tmpfs or APFS"
    );
}

#[test]
fn a_vault_with_no_limit_file_has_no_limit() {
    let f = fixture();
    take(&f).expect("first");
    fs::write(f.workspace.join("a.txt"), b"second").expect("edit");
    take(&f).expect("second");
}

#[test]
fn a_vault_at_its_limit_refuses_a_checkpoint_and_keeps_its_history() {
    let f = fixture();
    let first = take(&f).expect("first");
    set_limit(&f, "1");
    fs::write(f.workspace.join("a.txt"), b"second").expect("edit");

    let error = take(&f).expect_err("over the limit").to_string();

    assert!(error.contains("MAX_BYTES"), "{error}");
    assert!(error.contains("limit"), "{error}");
    assert_eq!(f.vault.read_head().expect("head"), Some(first));
    assert_eq!(
        fs::read(f.workspace.join("a.txt")).expect("read"),
        b"second"
    );
}

#[test]
fn a_limit_above_the_vault_size_allows_checkpoints() {
    let f = fixture();
    take(&f).expect("first");
    set_limit(&f, &format!("{}\n", 1024 * GIB));
    fs::write(f.workspace.join("a.txt"), b"second").expect("edit");
    take(&f).expect("second");
}

#[test]
fn a_limit_that_cannot_be_read_blocks_instead_of_being_ignored() {
    let f = fixture();
    take(&f).expect("first");
    for text in ["lots", "", "-5", "10 GB"] {
        set_limit(&f, text);
        fs::write(f.workspace.join("a.txt"), text).expect("edit");
        let error = take(&f).expect_err("unreadable limit").to_string();
        assert!(error.contains("MAX_BYTES"), "{text:?}: {error}");
    }
}

#[test]
fn removing_the_limit_file_lifts_the_block() {
    let f = fixture();
    take(&f).expect("first");
    set_limit(&f, "1");
    fs::write(f.workspace.join("a.txt"), b"second").expect("edit");
    assert!(take(&f).is_err());

    fs::remove_file(f.vault.root().join("MAX_BYTES")).expect("remove limit");

    take(&f).expect("allowed again");
}

#[test]
fn status_is_not_protected_when_the_vault_is_over_its_limit() {
    let f = fixture();
    take(&f).expect("first");
    set_limit(&f, "1");

    let status = project_status(&f.vault, 0, u64::MAX).expect("status");

    assert!(!status.protected);
    let reason = status.reason.unwrap_or_default();
    assert!(reason.contains("size limit"), "{reason}");
}

#[test]
fn a_sparse_file_that_would_store_gigabytes_of_zeros_is_refused() {
    let f = fixture();
    let first = take(&f).expect("first");
    let image = f.workspace.join("disk.img");
    sparse_file(&image, 2 * GIB);

    let error = take(&f).expect_err("sparse").to_string();

    assert!(error.contains("sparse"), "{error}");
    assert!(error.contains("disk.img"), "{error}");
    assert_eq!(f.vault.read_head().expect("head"), Some(first));
    assert!(image.exists(), "nothing is deleted or changed");

    fs::remove_file(&image).expect("remove");
    take(&f).expect("allowed once the file is gone");
}

#[test]
fn a_small_sparse_file_is_stored_as_before() {
    let f = fixture();
    sparse_file(&f.workspace.join("small.img"), 32 * 1024 * 1024);
    take(&f).expect("a 32 MiB sparse file is not refused");
}

#[test]
fn a_limit_set_through_the_api_is_enforced_by_the_next_checkpoint() {
    let f = fixture();
    let first = take(&f).expect("first");

    quota::set_limit(&f.vault, 1).expect("set limit");

    assert_eq!(quota::limit(&f.vault).expect("read"), Some(1));
    fs::write(f.workspace.join("a.txt"), b"second").expect("edit");
    let error = take(&f).expect_err("over the limit").to_string();
    assert!(error.contains("MAX_BYTES"), "{error}");
    assert_eq!(f.vault.read_head().expect("head"), Some(first));
}

#[test]
fn setting_a_limit_replaces_the_old_one_and_repairs_an_unreadable_one() {
    let f = fixture();
    take(&f).expect("first");

    set_limit(&f, "not a number");
    quota::set_limit(&f.vault, 5 * GIB).expect("replaces an unreadable limit");
    assert_eq!(quota::limit(&f.vault).expect("read"), Some(5 * GIB));

    quota::set_limit(&f.vault, 7 * GIB).expect("replaces a good limit");
    assert_eq!(quota::limit(&f.vault).expect("read"), Some(7 * GIB));
    take(&f).expect("a high limit lets checkpoints through");
}

#[test]
fn a_limit_of_zero_is_refused_and_changes_nothing() {
    let f = fixture();
    quota::set_limit(&f.vault, 9 * GIB).expect("set");

    let error = quota::set_limit(&f.vault, 0).expect_err("zero").to_string();

    assert!(error.contains("greater than zero"), "{error}");
    assert_eq!(quota::limit(&f.vault).expect("read"), Some(9 * GIB));
}

#[test]
fn removing_a_limit_reports_whether_there_was_one() {
    let f = fixture();
    assert!(!quota::remove_limit(&f.vault).expect("none to remove"));

    quota::set_limit(&f.vault, 1).expect("set");
    assert!(quota::remove_limit(&f.vault).expect("remove"));

    assert_eq!(quota::limit(&f.vault).expect("read"), None);
    take(&f).expect("no limit, no block");
}

#[test]
fn the_limit_file_is_private_and_leaves_no_temporary_files() {
    let f = fixture();
    quota::set_limit(&f.vault, 12345).expect("set");

    let path = f.vault.root().join("MAX_BYTES");
    let mode = fs::metadata(&path).expect("stat").mode() & 0o777;
    assert_eq!(mode, 0o600);
    assert_eq!(fs::read_to_string(&path).expect("read"), "12345\n");
    let stray: Vec<_> = fs::read_dir(f.vault.root())
        .expect("list vault")
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(".tmp"))
        .collect();
    assert!(stray.is_empty(), "{stray:?}");
}
