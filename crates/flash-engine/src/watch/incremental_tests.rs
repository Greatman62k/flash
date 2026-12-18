//! Behaviour tests for event-path reconciliation: every incremental result must
//! equal a full rebuild, and unrelated subtrees must not be walked.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use tempfile::{TempDir, tempdir};

use super::incremental::{ensure_unchanged, incremental_tree};
use crate::checkpoint::build_tree_report;
use crate::types::ObjectId;
use crate::vault::cache::{FileFingerprint, now_ms};
use crate::vault::shared_cache::flush;
use crate::vault::{EntryKind, StatCache, Vault};
use crate::workspace::scan::set_before_stat_hook;
use crate::workspace::{ScanPolicy, ScanReport, ScannedEntry};

struct Fixture {
    _temp: TempDir,
    workspace: PathBuf,
    vault: Vault,
    policy: ScanPolicy,
}

fn write(workspace: &Path, relative: &str, contents: &str) {
    let path = workspace.join(relative);
    fs::create_dir_all(path.parent().expect("parent")).expect("create parent");
    fs::write(path, contents).expect("write file");
}

fn fixture() -> Fixture {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("workspace");
    fs::create_dir_all(&workspace).expect("create workspace");
    write(&workspace, "src/a/b/f.rs", "fn f() {}\n");
    write(&workspace, "src/a/b/sibling.rs", "fn sibling() {}\n");
    write(&workspace, "src/a/b/deep/g.rs", "fn g() {}\n");
    write(&workspace, "src/a/other.rs", "fn other() {}\n");
    write(&workspace, "src/x", "a file that becomes a directory\n");
    write(&workspace, "top.txt", "top\n");
    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    Fixture {
        _temp: temp,
        workspace,
        vault,
        policy: ScanPolicy::checkpoint(),
    }
}

fn full_root(fx: &Fixture) -> ObjectId {
    build_tree_report(&fx.vault, &fx.workspace, &fx.policy)
        .expect("full build")
        .root_tree
}

fn incremental_root(fx: &Fixture, previous: ObjectId, events: &[&str]) -> ObjectId {
    let events: Vec<PathBuf> = events.iter().map(PathBuf::from).collect();
    incremental_tree(&fx.vault, &fx.workspace, previous, &events, &fx.policy)
        .expect("incremental build")
        .0
}

/// Run `action` while recording how often the scanner stats each child path.
fn stat_counts(action: impl FnOnce()) -> HashMap<PathBuf, usize> {
    let seen = Rc::new(RefCell::new(HashMap::new()));
    let sink = Rc::clone(&seen);
    set_before_stat_hook(Some(Box::new(move |path| {
        *sink.borrow_mut().entry(path.to_path_buf()).or_insert(0) += 1;
    })));
    action();
    set_before_stat_hook(None);
    seen.take()
}

fn assert_matches_full_build(fx: &Fixture, previous: ObjectId, events: &[&str]) {
    let incremental = incremental_root(fx, previous, events);
    assert_eq!(incremental, full_root(fx), "events: {events:?}");
}

#[test]
fn file_edit_does_not_rescan_the_parent_subtree() {
    let fx = fixture();
    let previous = full_root(&fx);
    write(&fx.workspace, "src/a/b/f.rs", "fn f() { changed(); }\n");

    let mut root = None;
    let counts = stat_counts(|| root = Some(incremental_root(&fx, previous, &["src/a/b/f.rs"])));

    assert!(counts.is_empty(), "walked unrelated paths: {counts:?}");
    assert_eq!(root, Some(full_root(&fx)));
}

#[test]
fn nested_event_paths_are_walked_once_per_scan() {
    let fx = fixture();
    let previous = full_root(&fx);
    write(
        &fx.workspace,
        "src/a/b/deep/g.rs",
        "fn g() { changed(); }\n",
    );

    let counts = stat_counts(|| {
        incremental_root(
            &fx,
            previous,
            &["src/a/b", "src/a/b/deep", "src/a/b/deep/g.rs"],
        );
    });

    // Two passes run (scan and consistency check); a deduplicated target set
    // visits each path exactly twice.
    let worst = counts.iter().max_by_key(|(_, count)| **count);
    assert!(counts.values().all(|count| *count == 2), "{worst:?}");
}

#[test]
fn deleted_file_matches_a_full_build() {
    let fx = fixture();
    let previous = full_root(&fx);
    fs::remove_file(fx.workspace.join("src/a/b/f.rs")).expect("remove file");
    assert_matches_full_build(&fx, previous, &["src/a/b/f.rs"]);
}

#[test]
fn new_file_in_new_directory_keeps_the_directory_mode() {
    let fx = fixture();
    let previous = full_root(&fx);
    write(&fx.workspace, "src/a/b/fresh/n.rs", "fn n() {}\n");
    fs::set_permissions(
        fx.workspace.join("src/a/b/fresh"),
        fs::Permissions::from_mode(0o700),
    )
    .expect("chmod new directory");
    assert_matches_full_build(&fx, previous, &["src/a/b/fresh/n.rs"]);
}

#[test]
fn parent_mode_change_is_picked_up() {
    let fx = fixture();
    let previous = full_root(&fx);
    fs::set_permissions(
        fx.workspace.join("src/a/b"),
        fs::Permissions::from_mode(0o750),
    )
    .expect("chmod parent");
    assert_matches_full_build(&fx, previous, &["src/a/b/f.rs"]);
}

#[test]
fn parent_replaced_by_a_file_matches_a_full_build() {
    let fx = fixture();
    let previous = full_root(&fx);
    fs::remove_dir_all(fx.workspace.join("src/a/b")).expect("remove directory");
    write(&fx.workspace, "src/a/b", "now a file\n");
    assert_matches_full_build(&fx, previous, &["src/a/b/f.rs"]);
}

#[test]
fn parent_that_was_a_file_becomes_a_directory() {
    let fx = fixture();
    let previous = full_root(&fx);
    fs::remove_file(fx.workspace.join("src/x")).expect("remove file");
    write(&fx.workspace, "src/x/n.rs", "fn n() {}\n");
    assert_matches_full_build(&fx, previous, &["src/x/n.rs"]);
}

#[test]
fn file_replaced_by_a_directory_matches_a_full_build() {
    let fx = fixture();
    let previous = full_root(&fx);
    fs::remove_file(fx.workspace.join("top.txt")).expect("remove file");
    write(&fx.workspace, "top.txt/inner.txt", "inner\n");
    assert_matches_full_build(&fx, previous, &["top.txt"]);
}

#[test]
fn directory_deleted_with_its_children_matches_a_full_build() {
    let fx = fixture();
    let previous = full_root(&fx);
    fs::remove_dir_all(fx.workspace.join("src/a/b")).expect("remove directory");
    assert_matches_full_build(&fx, previous, &["src/a/b", "src/a/b/f.rs"]);
}

/// Move every file's mtime an hour back so the stat cache trusts its entries.
fn age_files(dir: &Path) {
    let old = SystemTime::now() - Duration::from_secs(3600);
    for entry in fs::read_dir(dir).expect("read dir") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            age_files(&path);
        } else {
            fs::File::options()
                .write(true)
                .open(&path)
                .expect("open")
                .set_modified(old)
                .expect("set mtime");
        }
    }
}

/// Write the cache the watcher is holding, as an idle tick or a full scan does.
fn flush_cache(fx: &Fixture) {
    flush(&fx.vault.root().join("cache"), Instant::now(), true).expect("flush cache");
}

fn load_cache(fx: &Fixture) -> StatCache {
    StatCache::load(&fx.vault.root().join("cache")).expect("load cache")
}

#[test]
fn an_incremental_pass_that_changes_nothing_leaves_the_cache_file_alone() {
    let fx = fixture();
    age_files(&fx.workspace);
    let previous = full_root(&fx);
    let cache_file = fx.vault.root().join("cache");
    let before = fs::metadata(&cache_file).expect("cache exists").ino();

    incremental_root(&fx, previous, &["src/a/b/f.rs"]);

    let after = fs::metadata(&cache_file).expect("cache exists").ino();
    assert_eq!(before, after, "cache was rewritten without a change");
}

#[test]
fn incremental_save_forgets_deleted_files() {
    let fx = fixture();
    age_files(&fx.workspace);
    let previous = full_root(&fx);
    let gone = fx.workspace.join("src/a/b/f.rs");
    let kept = fx.workspace.join("src/a/b/sibling.rs");
    assert!(load_cache(&fx).contains(&gone));

    fs::remove_file(&gone).expect("remove file");
    incremental_root(&fx, previous, &["src/a/b/f.rs"]);
    flush_cache(&fx);

    let cache = load_cache(&fx);
    assert!(!cache.contains(&gone));
    assert!(cache.contains(&kept), "unrelated entry was dropped");
}

#[test]
fn full_checkpoint_forgets_deleted_files_but_not_other_workspaces() {
    let fx = fixture();
    age_files(&fx.workspace);
    full_root(&fx);
    let gone = fx.workspace.join("top.txt");
    let other = fx
        .workspace
        .parent()
        .expect("parent")
        .join("other-ws/f.txt");
    fs::create_dir_all(other.parent().expect("parent")).expect("create other workspace");
    fs::write(&other, b"other").expect("write other");
    let cache_file = fx.vault.root().join("cache");
    let mut cache = load_cache(&fx);
    cache.insert(
        other.clone(),
        &fs::symlink_metadata(&other).expect("stat"),
        ObjectId::from_bytes([9; 32]),
    );
    cache.save(&cache_file).expect("save cache");

    fs::remove_file(&gone).expect("remove file");
    full_root(&fx);

    let cache = load_cache(&fx);
    assert!(!cache.contains(&gone));
    assert!(
        cache.contains(&other),
        "another workspace's entry was dropped"
    );
}

/// A file whose timestamps look current, so `ensure_unchanged` must hash it.
fn racy_entry(dir: &Path, name: &str, contents: &[u8]) -> ScannedEntry {
    let path = dir.join(name);
    fs::write(&path, contents).expect("write file");
    let mtime_ns = i128::from(now_ms()) * 1_000_000;
    ScannedEntry::new_for_test(
        PathBuf::from(name),
        path,
        EntryKind::File,
        0o644,
        FileFingerprint::new_for_test(contents.len() as u64, mtime_ns, 0, 1),
        None,
    )
}

fn racy_report(dir: &Path) -> (ScanReport, ScannedEntry, ScannedEntry) {
    let a = racy_entry(dir, "a.txt", b"alpha");
    let b = racy_entry(dir, "b.txt", b"bravo");
    let report = ScanReport {
        entries: vec![a.clone(), b.clone()],
        skipped_large_files: Vec::new(),
    };
    (report, a, b)
}

#[test]
fn racy_files_are_checked_against_the_capture_at_the_same_position() {
    let temp = tempdir().expect("temp dir");
    let (report, a, b) = racy_report(temp.path());
    let captured = vec![
        (a, ObjectId::from_content(b"alpha")),
        (b, ObjectId::from_content(b"bravo")),
    ];
    assert!(ensure_unchanged(&report, &report, &captured).is_ok());
}

#[test]
fn a_racy_file_that_changed_after_capture_is_rejected() {
    let temp = tempdir().expect("temp dir");
    let (report, a, b) = racy_report(temp.path());
    let captured = vec![
        (a, ObjectId::from_content(b"alpha")),
        (b, ObjectId::from_content(b"not bravo")),
    ];
    assert!(ensure_unchanged(&report, &report, &captured).is_err());
}

#[test]
fn captures_out_of_scan_order_are_rejected_not_searched_for() {
    let temp = tempdir().expect("temp dir");
    let (report, a, b) = racy_report(temp.path());
    let captured = vec![
        (b, ObjectId::from_content(b"bravo")),
        (a, ObjectId::from_content(b"alpha")),
    ];
    assert!(ensure_unchanged(&report, &report, &captured).is_err());
}

#[test]
fn a_missing_capture_is_rejected() {
    let temp = tempdir().expect("temp dir");
    let (report, a, _) = racy_report(temp.path());
    let captured = vec![(a, ObjectId::from_content(b"alpha"))];
    assert!(ensure_unchanged(&report, &report, &captured).is_err());
}

#[test]
fn an_incremental_save_leaves_its_cache_entries_for_a_later_flush() {
    let fx = fixture();
    age_files(&fx.workspace);
    let previous = full_root(&fx);
    let cache_file = fx.vault.root().join("cache");
    let before = fs::metadata(&cache_file).expect("cache exists").ino();
    let changed = fx.workspace.join("src/a/b/f.rs");
    write(&fx.workspace, "src/a/b/f.rs", "fn changed() {}\n");

    incremental_root(&fx, previous, &["src/a/b/f.rs"]);

    let during = fs::metadata(&cache_file).expect("cache exists").ino();
    assert_eq!(before, during, "the cache file was rewritten by the save");
    flush_cache(&fx);
    assert!(load_cache(&fx).contains(&changed), "the entry was lost");
}

#[test]
fn an_incremental_save_after_a_full_scan_sees_the_full_scans_entries() {
    let fx = fixture();
    age_files(&fx.workspace);
    let previous = full_root(&fx);
    write(&fx.workspace, "src/a/b/f.rs", "fn one() {}\n");
    incremental_root(&fx, previous, &["src/a/b/f.rs"]);
    // A full scan (the periodic rescan, or a guard checkpoint) replaces the file.
    write(&fx.workspace, "top.txt", "new top\n");
    let rescanned = full_root(&fx);
    let scanned = fx.workspace.join("top.txt");

    write(&fx.workspace, "src/a/b/f.rs", "fn two() {}\n");
    incremental_root(&fx, rescanned, &["src/a/b/f.rs"]);
    flush_cache(&fx);

    assert!(
        load_cache(&fx).contains(&scanned),
        "the full scan's entry was dropped"
    );
}
