use std::collections::{BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::ops::Bound;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{Error, Result};
use crate::types::ObjectId;
use crate::vault::fs::write_atomic_path_unsynced;

const RACY_WINDOW_MS: i128 = 1_000;

/// A rebuildable path-to-blob stat cache.
#[derive(Debug, Default)]
pub struct StatCache {
    /// Keyed by the path's bytes, which hash in one pass; `Path` hashes and
    /// compares one component at a time.
    entries: HashMap<Arc<OsStr>, CacheEntry>,
    /// The same paths in byte order, so that those under a directory can be
    /// found without looking at the rest. Built when first needed: only the
    /// watcher asks.
    ordered: Option<BTreeSet<Arc<OsStr>>>,
    /// Set when the in-memory entries differ from what is on disk.
    dirty: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct CacheEntry {
    fingerprint: FileFingerprint,
    blob: ObjectId,
    hashed_at_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileFingerprint {
    pub(crate) len: u64,
    pub(crate) mtime_ns: i128,
    pub(crate) ctime_ns: i128,
    pub(crate) inode: u64,
}

impl FileFingerprint {
    pub(crate) fn from_metadata(metadata: &fs::Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;

            Self {
                len: metadata.len(),
                mtime_ns: metadata.mtime() as i128 * 1_000_000_000 + metadata.mtime_nsec() as i128,
                ctime_ns: metadata.ctime() as i128 * 1_000_000_000 + metadata.ctime_nsec() as i128,
                inode: metadata.ino(),
            }
        }
        #[cfg(not(unix))]
        {
            let mtime_ns = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_nanos() as i128)
                .unwrap_or(0);
            Self {
                len: metadata.len(),
                mtime_ns,
                ctime_ns: 0,
                inode: 0,
            }
        }
    }

    /// Whether metadata timestamps are too close to `now_ms` to trust alone.
    pub(crate) fn is_racy(self, now_ms: u64) -> bool {
        let newest_ms = self.mtime_ns.max(self.ctime_ns).div_euclid(1_000_000);
        newest_ms.saturating_add(RACY_WINDOW_MS) > now_ms as i128
    }

    #[cfg(test)]
    pub(crate) fn new_for_test(len: u64, mtime_ns: i128, ctime_ns: i128, inode: u64) -> Self {
        Self {
            len,
            mtime_ns,
            ctime_ns,
            inode,
        }
    }
}

impl StatCache {
    /// Create an empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Return a cached blob only when the stat matches and is not racy.
    pub fn lookup(&self, path: &Path, metadata: &fs::Metadata) -> Option<ObjectId> {
        self.lookup_fingerprint(path, FileFingerprint::from_metadata(metadata))
    }

    /// Like `lookup`, for a caller that already holds the file's fingerprint.
    pub(crate) fn lookup_fingerprint(
        &self,
        path: &Path,
        fingerprint: FileFingerprint,
    ) -> Option<ObjectId> {
        let entry = self.entries.get(path.as_os_str())?;
        if entry.fingerprint != fingerprint {
            return None;
        }
        // ctime too: unlike mtime, it cannot be set backwards.
        if entry.fingerprint.is_racy(entry.hashed_at_ms) {
            return None;
        }
        Some(entry.blob)
    }

    /// Insert an entry using the current wall clock as the hash time.
    pub fn insert(&mut self, path: PathBuf, metadata: &fs::Metadata, blob: ObjectId) {
        self.insert_at(path, metadata, blob, now_ms());
    }

    /// Insert an entry with an explicit hash time.
    pub fn insert_at(
        &mut self,
        path: PathBuf,
        metadata: &fs::Metadata,
        blob: ObjectId,
        hashed_at_ms: u64,
    ) {
        self.dirty = true;
        self.put(
            &path,
            CacheEntry {
                fingerprint: FileFingerprint::from_metadata(metadata),
                blob,
                hashed_at_ms,
            },
        );
    }

    /// `flushed_ms` is from `flush_mapped_writes`, or 0 to never trust the entry.
    pub(crate) fn insert_verified(
        &mut self,
        path: PathBuf,
        fingerprint: FileFingerprint,
        blob: ObjectId,
        flushed_ms: u64,
    ) {
        let entry = CacheEntry {
            fingerprint,
            blob,
            hashed_at_ms: flushed_ms,
        };
        // An identical entry, as on tmpfs, is no reason to rewrite the file.
        self.dirty |= self.put(&path, entry) != Some(entry);
    }

    #[cfg(test)]
    pub(crate) fn contains(&self, path: &Path) -> bool {
        self.entries.contains_key(path.as_os_str())
    }

    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    fn put(&mut self, path: &Path, entry: CacheEntry) -> Option<CacheEntry> {
        let key: Arc<OsStr> = Arc::from(path.as_os_str());
        if let Some(ordered) = &mut self.ordered {
            ordered.insert(Arc::clone(&key));
        }
        self.entries.insert(key, entry)
    }

    /// Keep only the entries whose path `keep` accepts, so deleted files do
    /// not pile up in the cache.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&Path) -> bool) {
        let before = self.entries.len();
        let ordered = &mut self.ordered;
        self.entries.retain(|path, _| {
            let kept = keep(Path::new(path));
            if !kept && let Some(ordered) = ordered {
                ordered.remove(path);
            }
            kept
        });
        if self.entries.len() != before {
            self.dirty = true;
        }
    }

    /// Like `retain`, for the entries at or below `root` only.
    pub(crate) fn retain_under(&mut self, root: &Path, mut keep: impl FnMut(&Path) -> bool) {
        let ordered = self
            .ordered
            .get_or_insert_with(|| self.entries.keys().cloned().collect());
        let mut below = root.as_os_str().to_os_string();
        below.push(std::path::MAIN_SEPARATOR_STR);
        // `a-b` sorts between `a` and `a/`, so the entry itself and what is
        // under it are two separate look-ups.
        let gone: Vec<Arc<OsStr>> = ordered
            .get(root.as_os_str())
            .into_iter()
            .chain(
                ordered
                    .range::<OsStr, _>((Bound::Included(below.as_os_str()), Bound::Unbounded))
                    .take_while(|path| {
                        path.as_encoded_bytes()
                            .starts_with(below.as_encoded_bytes())
                    }),
            )
            .filter(|path| !keep(Path::new(path)))
            .cloned()
            .collect();
        for path in gone {
            ordered.remove(&*path);
            self.entries.remove(&*path);
            self.dirty = true;
        }
    }

    /// Save the cache atomically.
    ///
    /// The cache is rebuildable, so the write is not synced. The trailing
    /// checksum lets `load` reject a file a crash left torn.
    pub fn save(&self, path: &Path) -> Result<()> {
        let encoded = self.encode();
        write_atomic_path_unsynced(path, &encoded)
    }

    /// Save only when entries changed since the load or the last save.
    /// Returns whether a file was written.
    pub(crate) fn save_if_dirty(&mut self, path: &Path) -> Result<bool> {
        if !self.dirty {
            return Ok(false);
        }
        self.save(path)?;
        self.dirty = false;
        Ok(true)
    }

    /// Load a cache, or start empty when it is unreadable. An unreadable cache
    /// counts as changed, so the next save replaces the bad file.
    pub(crate) fn load_or_new(path: &Path) -> Self {
        Self::load(path).unwrap_or_else(|_| Self {
            dirty: true,
            ..Self::new()
        })
    }

    /// Load a cache; a missing cache is empty.
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Self::new()),
            Err(error) => {
                return Err(Error::Io {
                    action: "read",
                    path: path.to_path_buf(),
                    source: error,
                });
            }
        };
        if bytes.len() < CACHE_MAGIC.len() + 4 + CHECKSUM_LEN {
            return Err(invalid_cache(path, "missing or truncated header"));
        }
        let (body, checksum) = bytes.split_at(bytes.len() - CHECKSUM_LEN);
        if blake3::hash(body).as_bytes() != checksum {
            return Err(invalid_cache(path, "checksum mismatch"));
        }
        let mut reader = Reader::new(body);
        if reader.take(CACHE_MAGIC.len()) != Some(CACHE_MAGIC) {
            return Err(invalid_cache(path, "missing or unsupported header"));
        }
        let count = reader
            .u32()
            .ok_or_else(|| invalid_cache(path, "missing entry count"))?
            as usize;
        if count > body.len() / MIN_ENTRY_BYTES {
            return Err(invalid_cache(path, "entry count exceeds input size"));
        }
        let mut entries = HashMap::with_capacity(count);
        for _ in 0..count {
            let (entry_path, entry) = decode_entry(path, &mut reader)?;
            entries.insert(Arc::from(entry_path), entry);
        }
        if !reader.is_empty() {
            return Err(invalid_cache(path, "trailing bytes"));
        }
        Ok(Self {
            entries,
            ordered: None,
            dirty: false,
        })
    }

    fn encode(&self) -> Vec<u8> {
        let mut out =
            Vec::with_capacity(CACHE_MAGIC.len() + 4 + self.entries.len() * 160 + CHECKSUM_LEN);
        out.extend_from_slice(CACHE_MAGIC);
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for (path, entry) in &self.entries {
            let path_bytes = path_bytes(path);
            out.extend_from_slice(&(path_bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(&path_bytes);
            out.extend_from_slice(&entry.fingerprint.len.to_le_bytes());
            out.extend_from_slice(&entry.fingerprint.mtime_ns.to_le_bytes());
            out.extend_from_slice(&entry.fingerprint.ctime_ns.to_le_bytes());
            out.extend_from_slice(&entry.fingerprint.inode.to_le_bytes());
            out.extend_from_slice(entry.blob.as_bytes());
            out.extend_from_slice(&entry.hashed_at_ms.to_le_bytes());
        }
        let checksum = blake3::hash(&out);
        out.extend_from_slice(checksum.as_bytes());
        out
    }
}

const CACHE_MAGIC: &[u8] = b"flash-cache 5\0";
const CHECKSUM_LEN: usize = 32;
const MIN_ENTRY_BYTES: usize = 4 + 8 + 16 + 16 + 8 + 32 + 8;

fn decode_entry(cache_path: &Path, reader: &mut Reader<'_>) -> Result<(OsString, CacheEntry)> {
    let path_len = reader
        .u32()
        .ok_or_else(|| invalid_cache(cache_path, "missing path length"))?
        as usize;
    let path_bytes = reader
        .take(path_len)
        .ok_or_else(|| invalid_cache(cache_path, "truncated path"))?;
    let path = path_from_bytes(path_bytes)
        .ok_or_else(|| invalid_cache(cache_path, "invalid path bytes"))?;
    let len = reader
        .u64()
        .ok_or_else(|| invalid_cache(cache_path, "missing size"))?;
    let mtime_ns = reader
        .i128()
        .ok_or_else(|| invalid_cache(cache_path, "missing mtime"))?;
    let ctime_ns = reader
        .i128()
        .ok_or_else(|| invalid_cache(cache_path, "missing ctime"))?;
    let inode = reader
        .u64()
        .ok_or_else(|| invalid_cache(cache_path, "missing inode"))?;
    let blob_bytes = reader
        .take(32)
        .ok_or_else(|| invalid_cache(cache_path, "missing blob id"))?;
    let mut blob_array = [0u8; 32];
    blob_array.copy_from_slice(blob_bytes);
    let blob = ObjectId::from_bytes(blob_array);
    let hashed_at_ms = reader
        .u64()
        .ok_or_else(|| invalid_cache(cache_path, "missing hash time"))?;
    Ok((
        path.into_os_string(),
        CacheEntry {
            fingerprint: FileFingerprint {
                len,
                mtime_ns,
                ctime_ns,
                inode,
            },
            blob,
            hashed_at_ms,
        },
    ))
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

fn invalid_cache(path: &Path, reason: &'static str) -> Error {
    Error::InvalidCache {
        path: path.to_path_buf(),
        reason,
    }
}

#[cfg(unix)]
fn path_bytes(path: &OsStr) -> std::borrow::Cow<'_, [u8]> {
    use std::os::unix::ffi::OsStrExt;
    std::borrow::Cow::Borrowed(path.as_bytes())
}

#[cfg(not(unix))]
fn path_bytes(path: &OsStr) -> std::borrow::Cow<'_, [u8]> {
    std::borrow::Cow::Owned(path.to_string_lossy().as_bytes().to_vec())
}

pub(crate) fn now_ms() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        Err(_) => 0,
    }
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;

    Some(PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    String::from_utf8(bytes.to_vec()).ok().map(PathBuf::from)
}
