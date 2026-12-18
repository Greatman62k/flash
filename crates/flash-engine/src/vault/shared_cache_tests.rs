//! The watcher keeps its stat cache in memory and writes it lazily. Losing or
//! staling an entry only costs a rehash, so these tests pin down when the file
//! is written and when the held copy must be thrown away.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use tempfile::{TempDir, tempdir};

use super::cache::StatCache;
use super::shared_cache::{FLUSH_INTERVAL, checkin, checkout, flush};
use crate::types::ObjectId;

struct Fixture {
    _temp: TempDir,
    cache_path: PathBuf,
    file: PathBuf,
}

fn fixture() -> Fixture {
    let temp = tempdir().expect("temp dir");
    let file = temp.path().join("tracked.txt");
    fs::write(&file, b"content").expect("write file");
    Fixture {
        cache_path: temp.path().join("cache"),
        file,
        _temp: temp,
    }
}

fn learn(cache: &mut StatCache, file: &Path, blob: u8) {
    let metadata = fs::symlink_metadata(file).expect("stat");
    cache.insert_at(
        file.to_path_buf(),
        &metadata,
        ObjectId::from_bytes([blob; 32]),
        1,
    );
}

fn due() -> Instant {
    Instant::now() + FLUSH_INTERVAL
}

#[test]
fn a_held_cache_is_reused_without_writing_or_reading_the_file() {
    let fx = fixture();
    let mut cache = checkout(&fx.cache_path);
    learn(&mut cache, &fx.file, 1);
    checkin(&fx.cache_path, cache, Instant::now()).expect("checkin");

    assert!(
        !fx.cache_path.exists(),
        "written before the interval passed"
    );
    assert!(checkout(&fx.cache_path).contains(&fx.file));
}

#[test]
fn a_dirty_cache_is_written_once_the_interval_passes() {
    let fx = fixture();
    let mut cache = checkout(&fx.cache_path);
    learn(&mut cache, &fx.file, 1);
    checkin(&fx.cache_path, cache, Instant::now()).expect("checkin");

    flush(&fx.cache_path, due(), false).expect("flush");

    assert!(
        StatCache::load(&fx.cache_path)
            .expect("load")
            .contains(&fx.file)
    );
}

#[test]
fn a_flush_before_the_interval_writes_nothing() {
    let fx = fixture();
    let mut cache = checkout(&fx.cache_path);
    learn(&mut cache, &fx.file, 1);
    checkin(&fx.cache_path, cache, Instant::now()).expect("checkin");

    flush(&fx.cache_path, Instant::now(), false).expect("flush");

    assert!(!fx.cache_path.exists());
}

#[test]
fn a_forced_flush_writes_at_once() {
    let fx = fixture();
    let mut cache = checkout(&fx.cache_path);
    learn(&mut cache, &fx.file, 1);
    checkin(&fx.cache_path, cache, Instant::now()).expect("checkin");

    flush(&fx.cache_path, Instant::now(), true).expect("flush");

    assert!(
        StatCache::load(&fx.cache_path)
            .expect("load")
            .contains(&fx.file)
    );
}

#[test]
fn checkin_writes_when_the_interval_has_passed() {
    let fx = fixture();
    let mut cache = checkout(&fx.cache_path);
    learn(&mut cache, &fx.file, 1);

    checkin(&fx.cache_path, cache, due()).expect("checkin");

    assert!(
        StatCache::load(&fx.cache_path)
            .expect("load")
            .contains(&fx.file)
    );
}

#[test]
fn a_clean_cache_is_never_written() {
    let fx = fixture();
    let cache = checkout(&fx.cache_path);
    checkin(&fx.cache_path, cache, due()).expect("checkin");

    flush(&fx.cache_path, due(), true).expect("flush");

    assert!(!fx.cache_path.exists());
}

#[test]
fn a_file_replaced_by_another_writer_is_reloaded() {
    let fx = fixture();
    let other = fx.file.with_file_name("other.txt");
    fs::write(&other, b"other").expect("write other");
    let mut cache = checkout(&fx.cache_path);
    learn(&mut cache, &fx.file, 1);
    checkin(&fx.cache_path, cache, Instant::now()).expect("checkin");

    // Another process (a guard checkpoint) saves its own cache.
    let mut theirs = StatCache::new();
    learn(&mut theirs, &other, 2);
    theirs.save(&fx.cache_path).expect("save theirs");

    let cache = checkout(&fx.cache_path);
    assert!(
        cache.contains(&other),
        "the other writer's entry was ignored"
    );
    assert!(!cache.contains(&fx.file), "a stale held copy was used");
}

#[test]
fn a_failed_write_keeps_the_entries_for_the_next_flush() {
    let temp = tempdir().expect("temp dir");
    let file = temp.path().join("tracked.txt");
    fs::write(&file, b"content").expect("write file");
    let cache_path = temp.path().join("missing-dir/cache");
    let mut cache = checkout(&cache_path);
    learn(&mut cache, &file, 1);
    checkin(&cache_path, cache, Instant::now()).expect("checkin");

    assert!(flush(&cache_path, Instant::now(), true).is_err());

    fs::create_dir_all(cache_path.parent().expect("parent")).expect("create dir");
    flush(&cache_path, Instant::now(), true).expect("retry");
    assert!(StatCache::load(&cache_path).expect("load").contains(&file));
}
