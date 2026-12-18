//! Save policy and on-disk integrity of the stat cache.

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::tempdir;

use super::cache::StatCache;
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
