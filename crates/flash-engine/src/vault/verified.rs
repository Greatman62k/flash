//! Process-wide record of vault objects already hashed, keyed by file metadata.
//!
//! An entry is only a hint: `verify_object_cached` compares the object's
//! current fingerprint with the stored one on every use, so a stale entry costs
//! a rehash and never hides damage. That is why saving never stats objects.
//!
//! For the same reason the file need not reach the disk at once. Rewriting it
//! whole cost most of an incremental save, so the watcher writes it on an
//! interval (see `Vault::flush_verified_cache`); an entry lost to a crash costs
//! one rehash. Checkpoints and garbage collection still write immediately.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use super::cache::FileFingerprint;
use super::objects::ObjectKind;
use super::shared_cache::FLUSH_INTERVAL;
use crate::error::{Error, Result};
use crate::types::ObjectId;

/// Entries kept per vault before the oldest-by-hash-order tenth is dropped.
const MAX_VERIFIED_OBJECTS: usize = 100_000;
const VERIFIED_CACHE_HEADER: &str = "flash-verified 1";

static VERIFIED_OBJECTS: OnceLock<Mutex<VerifiedCache>> = OnceLock::new();

type ObjectKey = (ObjectKind, ObjectId);

#[derive(Default)]
pub(super) struct VerifiedCache {
    vaults: HashMap<PathBuf, VaultEntries>,
}

struct VaultEntries {
    entries: HashMap<ObjectKey, FileFingerprint>,
    /// Set when the entries differ from the vault's `VERIFIED` file.
    dirty: bool,
    /// When the file was last written or attempted, or when it was loaded.
    last_write: Instant,
}

/// Lock the shared cache. The guard is held only for map work, never for I/O
/// on vault objects.
pub(super) fn lock(root: &Path) -> Result<MutexGuard<'static, VerifiedCache>> {
    VERIFIED_OBJECTS
        .get_or_init(|| Mutex::new(VerifiedCache::default()))
        .lock()
        .map_err(|_| Error::InvalidVaultLayout {
            path: root.to_path_buf(),
            reason: "verified object cache lock poisoned",
        })
}

impl VerifiedCache {
    fn vault(&mut self, root: &Path) -> &mut VaultEntries {
        self.vaults
            .entry(root.to_path_buf())
            .or_insert_with(|| load(root))
    }

    /// Whether `fingerprint` is the one recorded when the object was verified.
    pub(super) fn is_verified(
        &mut self,
        root: &Path,
        kind: ObjectKind,
        id: ObjectId,
        fingerprint: FileFingerprint,
    ) -> bool {
        self.vault(root).entries.get(&(kind, id)).copied() == Some(fingerprint)
    }

    pub(super) fn record(
        &mut self,
        root: &Path,
        kind: ObjectKind,
        id: ObjectId,
        fingerprint: FileFingerprint,
    ) {
        let vault = self.vault(root);
        if vault.entries.len() >= MAX_VERIFIED_OBJECTS {
            // Drop a tenth, not everything: one full vault must not make the
            // next checkpoint rehash every object.
            let evict: Vec<ObjectKey> = vault
                .entries
                .keys()
                .take(MAX_VERIFIED_OBJECTS / 10)
                .copied()
                .collect();
            for key in evict {
                vault.entries.remove(&key);
            }
            vault.dirty = true;
        }
        if vault.entries.insert((kind, id), fingerprint) != Some(fingerprint) {
            vault.dirty = true;
        }
    }

    /// Forget an object that was deleted from the vault.
    pub(super) fn forget(&mut self, root: &Path, kind: ObjectKind, id: ObjectId) {
        let vault = self.vault(root);
        if vault.entries.remove(&(kind, id)).is_some() {
            vault.dirty = true;
        }
    }

    /// Text for the vault's `VERIFIED` file, or `None` when it is up to date or,
    /// unless `force` is set, written less than `FLUSH_INTERVAL` ago. A changed
    /// record that is not yet due stays unsaved. The vault counts as saved;
    /// call `mark_unsaved` if the write fails.
    pub(super) fn take_unsaved_if_due(
        &mut self,
        root: &Path,
        now: Instant,
        force: bool,
    ) -> Option<String> {
        let vault = self.vault(root);
        if !vault.dirty {
            return None;
        }
        if !force && now.saturating_duration_since(vault.last_write) < FLUSH_INTERVAL {
            return None;
        }
        vault.dirty = false;
        // A failed write restarts the interval, so it is retried later and not
        // on every tick.
        vault.last_write = now;
        let mut entries: Vec<_> = vault.entries.iter().collect();
        entries.sort_by_key(|(key, _)| **key);
        let mut text = String::from(VERIFIED_CACHE_HEADER);
        text.push('\n');
        for ((kind, id), fingerprint) in entries {
            text.push_str(&format!(
                "{} {} {} {} {} {}\n",
                kind.directory(),
                id.to_hex(),
                fingerprint.len,
                fingerprint.mtime_ns,
                fingerprint.ctime_ns,
                fingerprint.inode
            ));
        }
        Some(text)
    }

    pub(super) fn mark_unsaved(&mut self, root: &Path) {
        self.vault(root).dirty = true;
    }
}

fn load(root: &Path) -> VaultEntries {
    let mut vault = VaultEntries {
        entries: HashMap::new(),
        dirty: false,
        last_write: Instant::now(),
    };
    if let Ok(contents) = fs::read_to_string(root.join("VERIFIED")) {
        let mut lines = contents.lines();
        if lines.next() == Some(VERIFIED_CACHE_HEADER) {
            for line in lines {
                if let Some((key, fingerprint)) = parse_line(line) {
                    vault.entries.insert(key, fingerprint);
                }
            }
        }
    }
    vault
}

fn parse_line(line: &str) -> Option<(ObjectKey, FileFingerprint)> {
    let mut parts = line.split_whitespace();
    let kind = match parts.next()? {
        "blob" => ObjectKind::Blob,
        "tree" => ObjectKind::Tree,
        "snap" => ObjectKind::Snapshot,
        _ => return None,
    };
    let id = ObjectId::from_hex(parts.next()?).ok()?;
    let len = parts.next()?.parse::<u64>().ok()?;
    let mtime_ns = parts.next()?.parse::<i128>().ok()?;
    let ctime_ns = parts.next()?.parse::<i128>().ok()?;
    let inode = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((
        (kind, id),
        FileFingerprint {
            len,
            mtime_ns,
            ctime_ns,
            inode,
        },
    ))
}

#[cfg(test)]
pub(crate) fn clear_verified_object_cache_for_test() {
    if let Some(cache) = VERIFIED_OBJECTS.get()
        && let Ok(mut state) = cache.lock()
    {
        state.vaults.clear();
    }
}

#[cfg(test)]
impl VerifiedCache {
    /// Forget one vault's in-memory state, as a restart would.
    pub(super) fn drop_vault(&mut self, root: &Path) {
        self.vaults.remove(root);
    }

    pub(super) fn len(&mut self, root: &Path) -> usize {
        self.vault(root).entries.len()
    }
}

#[cfg(test)]
pub(super) const CAP_FOR_TEST: usize = MAX_VERIFIED_OBJECTS;
