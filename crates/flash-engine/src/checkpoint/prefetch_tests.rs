//! `look_up_cached` decides what `prefetch_blobs` reads from the fingerprint
//! the scan already holds. It does not stat each file again, and anything it
//! gets wrong is caught by the consistency check.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use tempfile::{TempDir, tempdir};

use super::{look_up_cached, prefetch_blobs};
use crate::types::ObjectId;
use crate::vault::objects::{BlobBatch, CapturedBlob};
use crate::vault::{StatCache, Vault};
use crate::workspace::{ScanPolicy, ScanReport, scan_workspace_report};

struct Fixture {
    _temp: TempDir,
    workspace: PathBuf,
    vault: Vault,
}

fn fixture() -> Fixture {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    Fixture {
        _temp: temp,
        workspace,
        vault,
    }
}

/// Write a file whose timestamps are old enough for the cache to trust.
fn write_aged(path: &Path, contents: &[u8]) {
    fs::write(path, contents).expect("write file");
    let old = SystemTime::now() - Duration::from_secs(3_600);
    fs::File::options()
        .write(true)
        .open(path)
        .expect("open file")
        .set_modified(old)
        .expect("age file");
}

fn scan(fx: &Fixture) -> ScanReport {
    scan_workspace_report(&fx.workspace, &ScanPolicy::checkpoint()).expect("scan")
}

fn prefetch(
    fx: &Fixture,
    report: &ScanReport,
    cache: &StatCache,
) -> std::collections::HashMap<PathBuf, CapturedBlob> {
    let (_, misses) = look_up_cached(report, cache);
    prefetch_blobs(&fx.vault, &misses, &BlobBatch::new())
}

/// A cache that already knows every file in `scan` as `blob`.
fn cache_knowing(scan: &ScanReport, blob: ObjectId) -> StatCache {
    let mut cache = StatCache::new();
    for entry in &scan.entries {
        cache.insert_verified(
            entry.absolute_path().to_path_buf(),
            entry.fingerprint(),
            blob,
            // Flushed well after the writes: ctime cannot be aged like mtime.
            crate::vault::cache::now_ms() + 3_600_000,
        );
    }
    cache
}

#[test]
fn an_uncached_file_is_prefetched() {
    let fx = fixture();
    let path = fx.workspace.join("a.txt");
    write_aged(&path, b"alpha");

    let prefetched = prefetch(&fx, &scan(&fx), &StatCache::new());

    let blob = prefetched.get(&path).expect("file was prefetched");
    assert_eq!(blob.id, ObjectId::from_content(b"alpha"));
}

#[test]
fn a_cached_file_is_left_to_the_sequential_pass() {
    let fx = fixture();
    write_aged(&fx.workspace.join("a.txt"), b"alpha");
    let report = scan(&fx);
    let cache = cache_knowing(&report, ObjectId::from_content(b"alpha"));

    assert!(prefetch(&fx, &report, &cache).is_empty());
}

#[test]
fn a_file_changed_since_it_was_cached_is_prefetched() {
    let fx = fixture();
    let path = fx.workspace.join("a.txt");
    write_aged(&path, b"alpha");
    let cache = cache_knowing(&scan(&fx), ObjectId::from_content(b"alpha"));
    write_aged(&path, b"alpha, edited");

    let prefetched = prefetch(&fx, &scan(&fx), &cache);

    let blob = prefetched.get(&path).expect("file was prefetched");
    assert_eq!(blob.id, ObjectId::from_content(b"alpha, edited"));
}

#[test]
fn the_scan_fingerprint_decides_without_a_second_stat() {
    let fx = fixture();
    let path = fx.workspace.join("a.txt");
    write_aged(&path, b"alpha");
    let report = scan(&fx);
    let cache = cache_knowing(&report, ObjectId::from_content(b"alpha"));
    // The file changes after the scan. The scan's view is what counts here:
    // the consistency check rejects the change, so reading the file now would
    // only be wasted work.
    write_aged(&path, b"alpha, edited after the scan");

    assert!(prefetch(&fx, &report, &cache).is_empty());
}

#[test]
fn a_deleted_file_leaves_the_cache_when_there_are_folders_too() {
    let fx = fixture();
    fs::create_dir_all(fx.workspace.join("dir")).expect("folder");
    let gone = fx.workspace.join("dir/gone.txt");
    write_aged(&gone, b"gone");
    write_aged(&fx.workspace.join("kept.txt"), b"kept");
    // As many cached paths as the next scan has entries (one file, one folder),
    // which the old shortcut took to mean nothing had been deleted.
    let mut cache = cache_knowing(&scan(&fx), ObjectId::from_bytes([7; 32]));
    let folder = fx.workspace.join("dir");
    cache.retain(|path| path != folder);
    fs::remove_file(&gone).expect("delete");

    super::forget_vanished_files(
        &mut cache,
        &fx.workspace,
        &scan(&fx),
        &crate::workspace::ScanPolicy::checkpoint(),
    );

    assert_eq!(cache.len(), 1);
}
