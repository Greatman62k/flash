//! The watcher's stat cache, held in memory between saves and written lazily.
//!
//! Loading and rewriting the whole cache file cost about half of every
//! incremental save. The cache is rebuildable, so nothing here needs to reach
//! the disk at once: an entry that is lost or out of date costs one rehash
//! and never changes what a save stores. A file written a moment ago is racy
//! and cannot be a cache hit for about a second anyway, so writing its entry
//! immediately would buy nothing.
//!
//! A held copy is used only while the file on disk is still the one it was
//! loaded from or last written to. Any other writer (a guard checkpoint, a
//! full scan) replaces the file, which makes the copy stale, and the next
//! checkout reads the file again.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use super::cache::{FileFingerprint, StatCache};
use crate::error::Result;

/// How long a changed cache may stay unwritten.
pub(crate) const FLUSH_INTERVAL: Duration = Duration::from_secs(5);

static HELD: OnceLock<Mutex<HashMap<PathBuf, Held>>> = OnceLock::new();

struct Held {
    /// `None` while a save has the cache checked out.
    cache: Option<StatCache>,
    /// The cache file as it was when this copy was loaded or last written.
    on_disk: Option<FileFingerprint>,
    last_write: Instant,
}

/// Held entries are plain data, so a poisoned lock is still safe to use.
fn lock() -> MutexGuard<'static, HashMap<PathBuf, Held>> {
    HELD.get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn file_fingerprint(path: &Path) -> Option<FileFingerprint> {
    fs::metadata(path)
        .ok()
        .map(|metadata| FileFingerprint::from_metadata(&metadata))
}

/// Take the cache for `path`: the held copy while the file is unchanged,
/// otherwise a fresh read. Give it back with [`checkin`].
pub(crate) fn checkout(path: &Path) -> StatCache {
    let on_disk = file_fingerprint(path);
    if let Some(held) = lock().get_mut(path)
        && held.on_disk == on_disk
        && let Some(cache) = held.cache.take()
    {
        return cache;
    }
    let cache = StatCache::load_or_new(path);
    lock().insert(
        path.to_path_buf(),
        Held {
            cache: None,
            on_disk,
            last_write: Instant::now(),
        },
    );
    cache
}

/// Hold `cache` again, and write it if it changed and `FLUSH_INTERVAL` has
/// passed since the last write.
pub(crate) fn checkin(path: &Path, cache: StatCache, now: Instant) -> Result<()> {
    lock()
        .entry(path.to_path_buf())
        .or_insert_with(|| Held {
            cache: None,
            on_disk: file_fingerprint(path),
            last_write: now,
        })
        .cache = Some(cache);
    flush(path, now, false)
}

/// Write the held cache if it changed and is due, or at once when `force`.
/// A failed write keeps the entries for the next attempt.
pub(crate) fn flush(path: &Path, now: Instant, force: bool) -> Result<()> {
    let mut cache = {
        let mut held = lock();
        let Some(entry) = held.get_mut(path) else {
            return Ok(());
        };
        if !force && now.saturating_duration_since(entry.last_write) < FLUSH_INTERVAL {
            return Ok(());
        }
        let Some(cache) = entry.cache.take() else {
            return Ok(());
        };
        cache
    };
    // The write happens outside the lock so one project's flush never holds up
    // another's save.
    let result = cache.save_if_dirty(path);
    if let Some(entry) = lock().get_mut(path) {
        if matches!(result, Ok(true)) {
            entry.on_disk = file_fingerprint(path);
        }
        entry.last_write = now;
        entry.cache = Some(cache);
    }
    result.map(|_| ())
}
