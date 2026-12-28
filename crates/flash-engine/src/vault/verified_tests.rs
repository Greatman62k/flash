//! Save policy, eviction and persistence of the verified-object record.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Instant;

use tempfile::tempdir;

use super::cache::FileFingerprint;
use super::objects::{ObjectKind, Vault};
use super::shared_cache::FLUSH_INTERVAL;
use super::verified::{CAP_FOR_TEST, VerifiedCache, lock};
use crate::types::ObjectId;

fn id(n: u32) -> ObjectId {
    let mut bytes = [0u8; 32];
    bytes[..4].copy_from_slice(&n.to_le_bytes());
    ObjectId::from_bytes(bytes)
}

fn fingerprint() -> FileFingerprint {
    FileFingerprint::new_for_test(1, 2, 3, 4)
}

fn take_unsaved(cache: &mut VerifiedCache, root: &Path) -> Option<Vec<u8>> {
    cache.take_unsaved_if_due(root, Instant::now(), true)
}

#[test]
fn a_full_vault_drops_a_tenth_not_everything() {
    let root = Path::new("/nonexistent/vault-a");
    let other = Path::new("/nonexistent/vault-b");
    let mut cache = VerifiedCache::default();
    cache.record(other, ObjectKind::Blob, id(u32::MAX), fingerprint());
    for n in 0..=CAP_FOR_TEST as u32 {
        cache.record(root, ObjectKind::Blob, id(n), fingerprint());
    }
    let kept = cache.len(root);
    assert!(kept <= CAP_FOR_TEST, "{kept}");
    assert!(kept > CAP_FOR_TEST / 2, "cache was emptied: {kept}");
    assert_eq!(cache.len(other), 1, "another vault lost entries");
}

#[test]
fn every_object_of_a_large_project_stays_recorded() {
    let root = Path::new("/nonexistent/vault-large");
    let mut cache = VerifiedCache::default();
    let files: u32 = 250_000;
    for n in 0..files {
        cache.record(root, ObjectKind::Blob, id(n), fingerprint());
    }
    // An object that drops out is read and hashed again by every command.
    let lost = (0..files)
        .filter(|n| !cache.is_verified(root, ObjectKind::Blob, id(*n), fingerprint()))
        .count();
    assert_eq!(lost, 0, "objects that would be hashed again");
}

#[test]
fn only_changes_make_the_record_unsaved() {
    let root = Path::new("/nonexistent/vault-c");
    let mut cache = VerifiedCache::default();
    assert!(take_unsaved(&mut cache, root).is_none());

    cache.record(root, ObjectKind::Blob, id(1), fingerprint());
    assert!(take_unsaved(&mut cache, root).is_some());
    assert!(take_unsaved(&mut cache, root).is_none());

    cache.record(root, ObjectKind::Blob, id(1), fingerprint());
    assert!(
        take_unsaved(&mut cache, root).is_none(),
        "same value, no change"
    );

    cache.forget(root, ObjectKind::Blob, id(1));
    assert!(take_unsaved(&mut cache, root).is_some());
    cache.mark_unsaved(root);
    assert!(take_unsaved(&mut cache, root).is_some());
}

#[test]
fn saving_an_unchanged_record_leaves_the_file_alone() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    vault.put_bytes(ObjectKind::Blob, b"data").expect("put");
    let file = vault.root().join("VERIFIED");

    vault.save_verified_cache().expect("first save");
    let first = fs::metadata(&file).expect("saved").ino();
    vault.save_verified_cache().expect("second save");
    assert_eq!(first, fs::metadata(&file).expect("still there").ino());
}

#[test]
fn saved_entries_survive_a_restart_and_still_skip_rehashing() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let blob = vault.put_bytes(ObjectKind::Blob, b"data").expect("put");
    vault.save_verified_cache().expect("save");

    lock(vault.root()).expect("lock").drop_vault(vault.root());
    let metadata = fs::symlink_metadata(vault.object_path(ObjectKind::Blob, blob)).expect("stat");
    let fingerprint = FileFingerprint::from_metadata(&metadata);
    let mut cache = lock(vault.root()).expect("lock");
    assert!(cache.is_verified(vault.root(), ObjectKind::Blob, blob, fingerprint));
}

#[test]
fn a_deleted_object_cannot_pass_as_verified() {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let blob = vault.put_bytes(ObjectKind::Blob, b"data").expect("put");
    vault.save_verified_cache().expect("save");

    fs::remove_file(vault.object_path(ObjectKind::Blob, blob)).expect("remove object");
    vault.save_verified_cache().expect("save after delete");

    assert!(vault.verify_object_cached(ObjectKind::Blob, blob).is_err());
}

fn vault_with_one_unsaved_object() -> (tempfile::TempDir, Vault, ObjectId) {
    let temp = tempdir().expect("temp dir");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    let blob = vault.put_bytes(ObjectKind::Blob, b"data").expect("put");
    (temp, vault, blob)
}

#[test]
fn a_flush_before_the_interval_leaves_the_file_alone_and_a_due_one_writes_it() {
    let (_temp, vault, blob) = vault_with_one_unsaved_object();
    let file = vault.root().join("VERIFIED");

    vault
        .flush_verified_cache(Instant::now(), false)
        .expect("early flush");
    assert!(!file.exists(), "written before the interval passed");

    vault
        .flush_verified_cache(Instant::now() + FLUSH_INTERVAL, false)
        .expect("due flush");
    let bytes = fs::read(&file).expect("written once due");
    assert!(bytes.windows(32).any(|window| window == blob.as_bytes()));
}

#[test]
fn a_forced_flush_writes_before_the_interval() {
    let (_temp, vault, blob) = vault_with_one_unsaved_object();

    vault
        .flush_verified_cache(Instant::now(), true)
        .expect("forced flush");

    let bytes = fs::read(vault.root().join("VERIFIED")).expect("written");
    assert!(bytes.windows(32).any(|window| window == blob.as_bytes()));
}

#[test]
fn a_due_flush_with_nothing_new_leaves_the_file_alone() {
    let (_temp, vault, _blob) = vault_with_one_unsaved_object();
    let file = vault.root().join("VERIFIED");
    vault
        .flush_verified_cache(Instant::now(), true)
        .expect("first flush");
    let first = fs::metadata(&file).expect("saved").ino();

    vault
        .flush_verified_cache(Instant::now() + FLUSH_INTERVAL, false)
        .expect("second flush");

    assert_eq!(first, fs::metadata(&file).expect("still there").ino());
}

#[test]
fn a_failed_flush_keeps_the_entries_and_waits_for_the_next_interval() {
    let (_temp, vault, blob) = vault_with_one_unsaved_object();
    let file = vault.root().join("VERIFIED");
    // A non-empty directory in the way makes the rename fail.
    fs::create_dir_all(file.join("in-the-way")).expect("block the file");

    assert!(vault.flush_verified_cache(Instant::now(), true).is_err());

    fs::remove_dir_all(&file).expect("unblock");
    vault
        .flush_verified_cache(Instant::now(), false)
        .expect("early retry");
    assert!(!file.exists(), "retried before the interval passed");
    vault
        .flush_verified_cache(Instant::now() + FLUSH_INTERVAL, false)
        .expect("due retry");
    let bytes = fs::read(&file).expect("written on retry");
    assert!(bytes.windows(32).any(|window| window == blob.as_bytes()));
}

#[test]
fn entries_lost_before_a_flush_cost_a_rehash_and_nothing_else() {
    let (_temp, vault, blob) = vault_with_one_unsaved_object();

    // A crash or kill before the flush: the next process starts from the file.
    lock(vault.root()).expect("lock").drop_vault(vault.root());

    vault
        .verify_object_cached(ObjectKind::Blob, blob)
        .expect("the object is rehashed and passes");
    assert_eq!(lock(vault.root()).expect("lock").len(vault.root()), 1);
}

#[test]
fn a_held_unsaved_entry_does_not_hide_damage() {
    let (_temp, vault, blob) = vault_with_one_unsaved_object();
    vault
        .verify_object_cached(ObjectKind::Blob, blob)
        .expect("intact object passes");

    fs::write(vault.object_path(ObjectKind::Blob, blob), b"damaged").expect("damage object");

    assert!(vault.verify_object_cached(ObjectKind::Blob, blob).is_err());
}
