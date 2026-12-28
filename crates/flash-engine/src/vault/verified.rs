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

/// Entries kept per vault before a tenth is dropped. An object outside the record
/// is read and hashed again by every checkpoint, so this is above the number of
/// files in any project meant to be protected. An entry takes about 100 bytes,
/// and only objects in use get one.
const MAX_VERIFIED_OBJECTS: usize = 1_000_000;
const VERIFIED_MAGIC: &[u8] = b"flash-verified 2\0";
const VERIFIED_CHECKSUM_LEN: usize = 32;
const MIN_VERIFIED_ENTRY_BYTES: usize = 1 + 32 + 8 + 16 + 16 + 8;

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

    /// Copy the recorded fingerprints for a batch of objects in one lookup.
    pub(super) fn fingerprints(
        &mut self,
        root: &Path,
        kind: ObjectKind,
        ids: &[ObjectId],
    ) -> Vec<Option<FileFingerprint>> {
        let vault = self.vault(root);
        ids.iter()
            .map(|id| vault.entries.get(&(kind, *id)).copied())
            .collect()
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
    ) -> Option<Vec<u8>> {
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
        let mut out = Vec::with_capacity(
            VERIFIED_MAGIC.len() + 4 + vault.entries.len() * 160 + VERIFIED_CHECKSUM_LEN,
        );
        out.extend_from_slice(VERIFIED_MAGIC);
        out.extend_from_slice(&(vault.entries.len() as u32).to_le_bytes());
        for ((kind, id), fingerprint) in &vault.entries {
            out.push(kind_byte(*kind));
            out.extend_from_slice(id.as_bytes());
            out.extend_from_slice(&fingerprint.len.to_le_bytes());
            out.extend_from_slice(&fingerprint.mtime_ns.to_le_bytes());
            out.extend_from_slice(&fingerprint.ctime_ns.to_le_bytes());
            out.extend_from_slice(&fingerprint.inode.to_le_bytes());
        }
        let checksum = blake3::hash(&out);
        out.extend_from_slice(checksum.as_bytes());
        Some(out)
    }

    pub(super) fn mark_unsaved(&mut self, root: &Path) {
        self.vault(root).dirty = true;
    }
}

fn kind_byte(kind: ObjectKind) -> u8 {
    match kind {
        ObjectKind::Blob => 0,
        ObjectKind::Tree => 1,
        ObjectKind::Snapshot => 2,
    }
}

fn kind_from_byte(byte: u8) -> Option<ObjectKind> {
    match byte {
        0 => Some(ObjectKind::Blob),
        1 => Some(ObjectKind::Tree),
        2 => Some(ObjectKind::Snapshot),
        _ => None,
    }
}

fn load(root: &Path) -> VaultEntries {
    let mut vault = VaultEntries {
        entries: HashMap::new(),
        dirty: false,
        last_write: Instant::now(),
    };
    let Ok(bytes) = fs::read(root.join("VERIFIED")) else {
        return vault;
    };
    if bytes.len() < VERIFIED_MAGIC.len() + 4 + VERIFIED_CHECKSUM_LEN {
        return vault;
    }
    let (body, checksum) = bytes.split_at(bytes.len() - VERIFIED_CHECKSUM_LEN);
    if blake3::hash(body).as_bytes() != checksum {
        return vault;
    }
    let mut reader = Reader::new(body);
    if reader.take(VERIFIED_MAGIC.len()) != Some(VERIFIED_MAGIC) {
        return vault;
    }
    let Some(count) = reader.u32() else {
        return vault;
    };
    let count = count as usize;
    if count > body.len() / MIN_VERIFIED_ENTRY_BYTES {
        return vault;
    }
    vault.entries.reserve(count);
    for _ in 0..count {
        let Some(byte) = reader.u8() else {
            vault.entries.clear();
            return vault;
        };
        let Some(kind) = kind_from_byte(byte) else {
            vault.entries.clear();
            return vault;
        };
        let Some(id_bytes) = reader.take(32) else {
            vault.entries.clear();
            return vault;
        };
        let mut id_array = [0u8; 32];
        id_array.copy_from_slice(id_bytes);
        let id = ObjectId::from_bytes(id_array);
        let Some(len) = reader.u64() else {
            vault.entries.clear();
            return vault;
        };
        let Some(mtime_ns) = reader.i128() else {
            vault.entries.clear();
            return vault;
        };
        let Some(ctime_ns) = reader.i128() else {
            vault.entries.clear();
            return vault;
        };
        let Some(inode) = reader.u64() else {
            vault.entries.clear();
            return vault;
        };
        vault.entries.insert(
            (kind, id),
            FileFingerprint {
                len,
                mtime_ns,
                ctime_ns,
                inode,
            },
        );
    }
    if !reader.is_empty() {
        vault.entries.clear();
    }
    vault
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.offset.checked_add(len)?;
        let slice = self.bytes.get(self.offset..end)?;
        self.offset = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|bytes| bytes[0])
    }

    fn u32(&mut self) -> Option<u32> {
        let bytes = self.take(4)?;
        Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn u64(&mut self) -> Option<u64> {
        let bytes = self.take(8)?;
        let mut array = [0u8; 8];
        array.copy_from_slice(bytes);
        Some(u64::from_le_bytes(array))
    }

    fn i128(&mut self) -> Option<i128> {
        let bytes = self.take(16)?;
        let mut array = [0u8; 16];
        array.copy_from_slice(bytes);
        Some(i128::from_le_bytes(array))
    }

    fn is_empty(&self) -> bool {
        self.offset == self.bytes.len()
    }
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
