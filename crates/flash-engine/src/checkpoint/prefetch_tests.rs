//! `prefetch_blobs` decides from the fingerprint the scan already holds. It
//! does not stat each file again, and anything it gets wrong is retried by the
//! sequential pass.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use tempfile::{TempDir, tempdir};

use super::prefetch_blobs;
use crate::types::ObjectId;
use crate::vault::objects::BlobBatch;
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

/// A cache that already knows every file in `scan` as `blob`.
fn cache_knowing(scan: &ScanReport, blob: ObjectId) -> StatCache {
    let mut cache = StatCache::new();
    for entry in &scan.entries {
        cache.insert_verified(
            entry.absolute_path().to_path_buf(),
            entry.fingerprint(),
            blob,
        );
    }
    cache
}

#[test]
fn an_uncached_file_is_prefetched() {
    let fx = fixture();
    let path = fx.workspace.join("a.txt");
    write_aged(&path, b"alpha");

    let prefetched = prefetch_blobs(&fx.vault, &scan(&fx), &StatCache::new(), &BlobBatch::new());

    let blob = prefetched.get(&path).expect("file was prefetched");
    assert_eq!(blob.id, ObjectId::from_content(b"alpha"));
}

#[test]
fn a_cached_file_is_left_to_the_sequential_pass() {
    let fx = fixture();
    write_aged(&fx.workspace.join("a.txt"), b"alpha");
    let report = scan(&fx);
    let cache = cache_knowing(&report, ObjectId::from_content(b"alpha"));

    assert!(prefetch_blobs(&fx.vault, &report, &cache, &BlobBatch::new()).is_empty());
}

#[test]
fn a_file_changed_since_it_was_cached_is_prefetched() {
    let fx = fixture();
    let path = fx.workspace.join("a.txt");
    write_aged(&path, b"alpha");
    let cache = cache_knowing(&scan(&fx), ObjectId::from_content(b"alpha"));
    write_aged(&path, b"alpha, edited");

    let prefetched = prefetch_blobs(&fx.vault, &scan(&fx), &cache, &BlobBatch::new());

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
    // the sequential pass stats the file itself and the consistency check
    // rejects the change, so prefetching it now would only be wasted work.
    write_aged(&path, b"alpha, edited after the scan");

    assert!(prefetch_blobs(&fx.vault, &report, &cache, &BlobBatch::new()).is_empty());
}
