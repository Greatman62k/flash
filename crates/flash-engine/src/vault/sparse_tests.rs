//! The hole walker runs against a map the test writes, so multi-extent files,
//! a filesystem with no hole map and a map that misbehaves are all covered
//! without needing a filesystem that can make them. The last group covers a
//! sparse file whose content the vault already holds.

use std::fs::{self, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::Path;

use tempfile::tempdir;

use crate::checkpoint::checkpoint;
use crate::error::Error;
use crate::types::SnapshotKind;
use crate::vault::Vault;
use crate::vault::sparse::{HoleMap, Probe, hole_bytes_in, set_threshold_for_test};

const MIB: u64 = 1024 * 1024;

/// A file of `len` bytes whose data is in `data` (start, end) ranges and
/// whose holes are everything else, answering like `SEEK_DATA`/`SEEK_HOLE`.
struct FakeMap {
    len: u64,
    data: Vec<(u64, u64)>,
    data_unsupported: bool,
    hole_unsupported: bool,
    hole_stuck: bool,
    data_fails: bool,
    probes: usize,
}

impl FakeMap {
    fn new(len: u64, data: &[(u64, u64)]) -> Self {
        Self {
            len,
            data: data.to_vec(),
            data_unsupported: false,
            hole_unsupported: false,
            hole_stuck: false,
            data_fails: false,
            probes: 0,
        }
    }
}

impl HoleMap for FakeMap {
    fn next_data(&mut self, from: u64) -> io::Result<Probe> {
        self.probes += 1;
        if self.data_unsupported {
            return Ok(Probe::Unsupported);
        }
        if self.data_fails {
            return Err(io::Error::other("map failed"));
        }
        Ok(self
            .data
            .iter()
            .find(|(_, end)| *end > from)
            .map_or(Probe::End, |(start, _)| Probe::At(from.max(*start))))
    }

    fn next_hole(&mut self, from: u64) -> io::Result<Probe> {
        self.probes += 1;
        if self.hole_unsupported {
            return Ok(Probe::Unsupported);
        }
        if self.hole_stuck {
            return Ok(Probe::At(from));
        }
        if from >= self.len {
            return Ok(Probe::End);
        }
        Ok(Probe::At(
            self.data
                .iter()
                .find(|(start, end)| *start <= from && from < *end)
                .map_or(from, |(_, end)| *end),
        ))
    }
}

fn holes(map: &mut FakeMap, stop_at: u64) -> io::Result<u64> {
    let len = map.len;
    hole_bytes_in(map, len, stop_at)
}

#[test]
fn holes_between_several_extents_are_added_up() {
    // data 0..10, hole 10..110, data 110..120, hole 120..520, data 520..530,
    // hole 530..1000: 100 + 400 + 470 bytes of hole.
    let mut map = FakeMap::new(1000, &[(0, 10), (110, 120), (520, 530)]);
    assert_eq!(holes(&mut map, u64::MAX).expect("walk"), 970);
}

#[test]
fn a_file_that_starts_with_a_hole_counts_it() {
    let mut map = FakeMap::new(100, &[(60, 100)]);
    assert_eq!(holes(&mut map, u64::MAX).expect("walk"), 60);
}

#[test]
fn a_file_that_is_all_data_has_no_holes() {
    let mut map = FakeMap::new(100, &[(0, 100)]);
    assert_eq!(holes(&mut map, u64::MAX).expect("walk"), 0);
}

#[test]
fn a_file_that_is_all_hole_is_all_holes() {
    let mut map = FakeMap::new(4096, &[]);
    assert_eq!(holes(&mut map, u64::MAX).expect("walk"), 4096);
}

#[test]
fn a_trailing_hole_is_counted_up_to_the_file_length() {
    let mut map = FakeMap::new(100, &[(0, 20)]);
    assert_eq!(holes(&mut map, u64::MAX).expect("walk"), 80);
}

#[test]
fn walking_stops_once_the_threshold_is_reached() {
    // Many small holes: the walk must not visit all of them once enough are found.
    let extents: Vec<(u64, u64)> = (0..1000).map(|i| (i * 20 + 10, i * 20 + 20)).collect();
    let mut map = FakeMap::new(20_000, &extents);

    let found = holes(&mut map, 100).expect("walk");

    assert!(found >= 100, "{found}");
    assert!(
        map.probes < 100,
        "{} probes for a threshold met early",
        map.probes
    );
}

#[test]
fn a_data_extent_that_runs_past_the_length_is_clamped() {
    let mut map = FakeMap::new(100, &[(50, 500)]);
    assert_eq!(holes(&mut map, u64::MAX).expect("walk"), 50);
}

#[test]
fn a_filesystem_with_no_hole_map_means_not_sparse() {
    let mut map = FakeMap::new(10 * MIB, &[(0, 1)]);
    map.data_unsupported = true;
    assert_eq!(
        holes(&mut map, MIB).expect("unsupported is not an error"),
        0
    );
}

#[test]
fn a_hole_probe_that_is_unsupported_after_data_worked_is_an_error() {
    let mut map = FakeMap::new(10 * MIB, &[(0, 1)]);
    map.hole_unsupported = true;
    let error = hole_bytes_in(&mut map, 10 * MIB, MIB).expect_err("inconsistent map");
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
}

#[test]
fn a_map_that_stops_making_progress_ends_the_walk() {
    let mut map = FakeMap::new(1000, &[(0, 10), (500, 510)]);
    map.hole_stuck = true;
    // No endless loop; what was seen before the map stalled is what counts.
    let found = holes(&mut map, u64::MAX).expect("walk ends");
    assert!(found <= 1000, "{found}");
    assert!(map.probes < 10, "{} probes", map.probes);
}

#[test]
fn a_failing_map_is_an_error_not_a_pass() {
    let mut map = FakeMap::new(1000, &[(0, 10)]);
    map.data_fails = true;
    assert!(holes(&mut map, u64::MAX).is_err());
}

// A sparse file whose content the vault already holds takes no new space, so
// it is not refused when the stat cache no longer knows it. The threshold is
// lowered for the test so that small files stand in for gigabytes.

fn sparse_image(path: &Path, hole: u64, head: u8) {
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(path)
        .expect("create");
    file.write_all(&[head; 8192]).expect("head");
    file.seek(SeekFrom::Start(8192 + hole)).expect("seek");
    file.write_all(&[9u8; 8192]).expect("tail");
    file.sync_all().expect("sync");
}

fn filesystem_reports_holes() -> bool {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("probe.img");
    sparse_image(&path, 8 * MIB, 7);
    let mut file = fs::File::open(&path).expect("open probe");
    let len = fs::metadata(&path).expect("stat probe").len();
    matches!(
        crate::vault::sparse::real_hole_bytes(&mut file, len),
        Ok(bytes) if bytes > 0
    )
}

struct Project {
    _temp: tempfile::TempDir,
    vault: Vault,
    workspace: std::path::PathBuf,
}

fn project() -> Project {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("workspace");
    fs::write(workspace.join("a.txt"), b"first").expect("write a");
    let vault = Vault::create(&temp.path().join("vault")).expect("vault");
    Project {
        _temp: temp,
        vault,
        workspace,
    }
}

fn take(p: &Project) -> crate::error::Result<crate::types::ObjectId> {
    checkpoint(&p.vault, &p.workspace, SnapshotKind::Guard, None)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_sparse_file_the_vault_already_holds_is_accepted_when_the_cache_is_lost() {
    let p = project();
    let image = p.workspace.join("disk.img");
    sparse_image(&image, 8 * MIB, 7);
    {
        let _off = set_threshold_for_test(u64::MAX);
        take(&p).expect("stored before the check applied");
    }
    let stored = p.vault.read_head().expect("head");
    assert!(stored.is_some());

    let _on = set_threshold_for_test(4 * MIB);
    fs::remove_file(p.vault.root().join("cache")).expect("lose the stat cache");
    fs::write(p.workspace.join("a.txt"), b"second").expect("edit another file");

    let head = take(&p).expect("content already stored takes no new space");

    assert_ne!(Some(head), stored, "a new snapshot was made");
    assert!(image.exists());
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_sparse_file_with_content_the_vault_lacks_is_still_refused() {
    if !filesystem_reports_holes() {
        eprintln!("skipping: this filesystem does not report holes");
        return;
    }
    let p = project();
    sparse_image(&p.workspace.join("old.img"), 8 * MIB, 7);
    {
        let _off = set_threshold_for_test(u64::MAX);
        take(&p).expect("stored before the check applied");
    }
    let before = p.vault.read_head().expect("head");

    // Same length, different bytes: the stored blob is not this file's content.
    let _on = set_threshold_for_test(4 * MIB);
    sparse_image(&p.workspace.join("new.img"), 8 * MIB, 5);
    fs::remove_file(p.vault.root().join("cache")).expect("lose the stat cache");
    let error = take(&p).expect_err("new sparse content");

    assert!(matches!(error, Error::SparseFile { .. }), "{error}");
    assert!(error.to_string().contains("new.img"), "{error}");
    assert_eq!(p.vault.read_head().expect("head"), before);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn capturing_stored_sparse_content_directly_returns_the_stored_blob() {
    let dir = tempdir().expect("temp dir");
    let vault = Vault::create(&dir.path().join("vault")).expect("vault");
    let path = dir.path().join("f");
    sparse_image(&path, 8 * MIB, 7);
    let stored = {
        let _off = set_threshold_for_test(u64::MAX);
        vault.put_blob_from_file(&path).expect("store")
    };

    let _on = set_threshold_for_test(4 * MIB);
    let again = vault.put_blob_from_file(&path).expect("already stored");

    assert_eq!(stored, again);
    vault
        .verify_object(crate::vault::ObjectKind::Blob, again)
        .expect("blob is intact");
}

#[test]
fn no_stored_blob_of_the_files_length_means_no_hashing_is_needed() {
    let dir = tempdir().expect("temp dir");
    let vault = Vault::create(&dir.path().join("vault")).expect("vault");
    let path = dir.path().join("f");
    fs::write(&path, vec![3u8; 5000]).expect("write");
    vault.put_blob_from_file(&path).expect("store");

    assert!(vault.has_blob_of_len(5000).expect("scan"));
    assert!(!vault.has_blob_of_len(5001).expect("scan"));
    assert!(!vault.has_blob_of_len(0).expect("scan"));
}
