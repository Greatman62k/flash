//! Save policy and on-disk integrity of the stat cache.

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::tempdir;

use super::cache::{FileFingerprint, StatCache, now_ms};
use crate::types::ObjectId;

fn blob() -> ObjectId {
    ObjectId::from_bytes([7; 32])
}

fn cache_with(paths: &[&Path]) -> StatCache {
    let mut cache = StatCache::new();
    for path in paths {
        let metadata = fs::symlink_metadata(path).expect("stat");
        cache.insert_at(path.to_path_buf(), &metadata, blob(), 1);
    }
    cache
}

fn files(dir: &Path, names: &[&str]) -> Vec<PathBuf> {
    names
        .iter()
        .map(|name| {
            let path = dir.join(name);
            fs::write(&path, name.as_bytes()).expect("write");
            path
        })
        .collect()
}

#[test]
fn a_clean_cache_is_not_written() {
    let temp = tempdir().expect("temp dir");
    let target = temp.path().join("cache");
    let mut cache = StatCache::load_or_new(&target);
    assert!(!cache.save_if_dirty(&target).expect("save"));
    assert!(!target.exists());
}

#[test]
fn an_insert_makes_the_cache_dirty_until_saved() {
    let temp = tempdir().expect("temp dir");
    let target = temp.path().join("cache");
    let paths = files(temp.path(), &["a"]);
    let mut cache = cache_with(&[&paths[0]]);
    assert!(cache.save_if_dirty(&target).expect("first save"));
    assert!(!cache.save_if_dirty(&target).expect("second save"));
    let mut loaded = StatCache::load_or_new(&target);
    assert!(loaded.contains(&paths[0]));
    assert!(!loaded.save_if_dirty(&target).expect("loaded save"));
}

#[test]
fn retain_drops_entries_and_marks_dirty_only_when_something_went() {
    let temp = tempdir().expect("temp dir");
    let target = temp.path().join("cache");
    let paths = files(temp.path(), &["a", "b"]);
    let mut cache = cache_with(&[&paths[0], &paths[1]]);
    cache.save_if_dirty(&target).expect("save");

    cache.retain(|_| true);
    assert!(!cache.save_if_dirty(&target).expect("nothing removed"));

    cache.retain(|path| path != paths[1]);
    assert!(!cache.contains(&paths[1]));
    assert!(cache.contains(&paths[0]));
    assert!(cache.save_if_dirty(&target).expect("removed"));
    assert!(!StatCache::load(&target).expect("load").contains(&paths[1]));
}

#[test]
fn an_unreadable_cache_is_replaced_on_the_next_save() {
    let temp = tempdir().expect("temp dir");
    let target = temp.path().join("cache");
    fs::write(&target, b"garbage").expect("write garbage");
    let mut cache = StatCache::load_or_new(&target);
    assert!(cache.save_if_dirty(&target).expect("save"));
    assert!(StatCache::load(&target).is_ok());
}

#[test]
fn a_torn_or_edited_cache_is_rejected() {
    let temp = tempdir().expect("temp dir");
    let target = temp.path().join("cache");
    let paths = files(temp.path(), &["a", "b"]);
    cache_with(&[&paths[0], &paths[1]])
        .save(&target)
        .expect("save");
    let good = fs::read(&target).expect("read");
    assert!(StatCache::load(&target).is_ok());

    for cut in [good.len() - 5, good.len() / 2] {
        fs::write(&target, &good[..cut]).expect("truncate");
        assert!(StatCache::load(&target).is_err(), "cut at {cut}");
    }

    let mut edited = good.clone();
    let middle = good.len() / 2;
    edited[middle] ^= 0xff;
    assert_ne!(edited, good);
    fs::write(&target, edited).expect("edit");
    assert!(StatCache::load(&target).is_err());
}

#[test]
fn a_capture_made_without_a_flush_is_never_trusted() {
    let path = PathBuf::from("/nonexistent/file");
    let an_hour_ago = (i128::from(now_ms()) - 3_600_000) * 1_000_000;
    let fingerprint = FileFingerprint::new_for_test(1, an_hour_ago, an_hour_ago, 1);
    let blob = ObjectId::from_bytes([1; 32]);
    let mut cache = StatCache::new();

    cache.insert_verified(path.clone(), fingerprint, blob, 0);
    assert_eq!(cache.lookup_fingerprint(&path, fingerprint), None);

    cache.insert_verified(path.clone(), fingerprint, blob, now_ms());
    assert_eq!(cache.lookup_fingerprint(&path, fingerprint), Some(blob));
}

#[test]
fn a_back_dated_mtime_does_not_make_an_entry_trusted() {
    let path = PathBuf::from("/nonexistent/file");
    let now = i128::from(now_ms()) * 1_000_000;
    let blob = ObjectId::from_bytes([1; 32]);
    let mut cache = StatCache::new();

    // Never flushed, and dated before 1970.
    let before_epoch = FileFingerprint::new_for_test(1, -5_000_000_000, now, 1);
    cache.insert_verified(path.clone(), before_epoch, blob, 0);
    assert_eq!(cache.lookup_fingerprint(&path, before_epoch), None);

    // Changed at the time of the flush, then given an old mtime.
    let reset = FileFingerprint::new_for_test(1, now - 3_600_000_000_000, now, 1);
    cache.insert_verified(path.clone(), reset, blob, now_ms());
    assert_eq!(cache.lookup_fingerprint(&path, reset), None);
}

#[test]
fn retain_under_drops_what_a_full_walk_would_and_looks_nowhere_else() {
    let names = [
        "/w/a", "/w/a-b", "/w/a.txt", "/w/a/x", "/w/a/y/z", "/w/a0", "/w/b",
    ];
    let meta = std::fs::metadata(".").expect("stat");
    let mut cache = StatCache::new();
    for name in names {
        cache.insert(PathBuf::from(name), &meta, ObjectId::from_bytes([1; 32]));
    }

    let mut asked = Vec::new();
    cache.retain_under(Path::new("/w/a"), |path| {
        asked.push(path.to_path_buf());
        path == Path::new("/w/a/x")
    });

    let under = ["/w/a", "/w/a/x", "/w/a/y/z"].map(PathBuf::from);
    assert_eq!(asked, under);
    for name in names {
        let kept = !["/w/a", "/w/a/y/z"].contains(&name);
        assert_eq!(cache.contains(Path::new(name)), kept, "{name}");
    }
}

#[test]
fn the_ordered_paths_follow_later_changes() {
    let meta = std::fs::metadata(".").expect("stat");
    let blob = ObjectId::from_bytes([1; 32]);
    let mut cache = StatCache::new();
    cache.insert(PathBuf::from("/w/a/old"), &meta, blob);
    cache.retain_under(Path::new("/w/none"), |_| false);

    cache.insert(PathBuf::from("/w/a/new"), &meta, blob);
    cache.retain(|path| path != Path::new("/w/a/old"));

    let mut asked = Vec::new();
    cache.retain_under(Path::new("/w/a"), |path| {
        asked.push(path.to_path_buf());
        true
    });
    assert_eq!(asked, [PathBuf::from("/w/a/new")]);
}
