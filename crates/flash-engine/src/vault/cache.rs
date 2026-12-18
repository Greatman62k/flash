use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{Error, Result};
use crate::types::ObjectId;
use crate::vault::fs::write_atomic_path_unsynced;

const CACHE_HEADER: &str = "flash-cache 3";
const CHECKSUM_PREFIX: &str = "checksum ";
const RACY_WINDOW_MS: i128 = 1_000;

/// A rebuildable path-to-blob stat cache.
#[derive(Debug, Default)]
pub struct StatCache {
    entries: HashMap<PathBuf, CacheEntry>,
    /// Set when the in-memory entries differ from what is on disk.
    dirty: bool,
}

#[derive(Debug)]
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

    fn mtime_ms(self) -> i128 {
        self.mtime_ns.div_euclid(1_000_000)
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
        let entry = self.entries.get(path)?;
        if entry.fingerprint != fingerprint {
            return None;
        }
        if entry.fingerprint.mtime_ms().saturating_add(RACY_WINDOW_MS) > entry.hashed_at_ms as i128
        {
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
        self.entries.insert(
            path,
            CacheEntry {
                fingerprint: FileFingerprint::from_metadata(metadata),
                blob,
                hashed_at_ms,
            },
        );
    }

    /// Insert an entry using the exact fingerprint returned by a stable capture.
    pub(crate) fn insert_verified(
        &mut self,
        path: PathBuf,
        fingerprint: FileFingerprint,
        blob: ObjectId,
    ) {
        self.dirty = true;
        self.entries.insert(
            path,
            CacheEntry {
                fingerprint,
                blob,
                hashed_at_ms: now_ms(),
            },
        );
    }

    #[cfg(test)]
    pub(crate) fn contains(&self, path: &Path) -> bool {
        self.entries.contains_key(path)
    }

    /// Keep only the entries whose path `keep` accepts, so deleted files do
    /// not pile up in the cache.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&Path) -> bool) {
        let before = self.entries.len();
        self.entries.retain(|path, _| keep(path));
        if self.entries.len() != before {
            self.dirty = true;
        }
    }

    /// Save the cache atomically.
    ///
    /// The cache is rebuildable, so the write is not synced. The trailing
    /// checksum lets `load` reject a file a crash left torn.
    pub fn save(&self, path: &Path) -> Result<()> {
        write_atomic_path_unsynced(path, self.encode().as_bytes())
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
        let contents = match fs::read_to_string(path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Self::new()),
            Err(error) => {
                return Err(Error::Io {
                    action: "read",
                    path: path.to_path_buf(),
                    source: error,
                });
            }
        };

        let body = verified_body(path, &contents)?;
        let mut lines = body.lines();
        if lines.next() != Some(CACHE_HEADER) {
            return Err(invalid_cache(path, "missing or unsupported header"));
        }

        let mut entries = HashMap::new();
        for line in lines {
            if line.is_empty() {
                continue;
            }
            let (entry_path, entry) = parse_line(path, line)?;
            entries.insert(entry_path, entry);
        }
        Ok(Self {
            entries,
            dirty: false,
        })
    }

    fn encode(&self) -> String {
        let mut entries: Vec<_> = self.entries.iter().collect();
        entries.sort_by(|left, right| left.0.cmp(right.0));

        let mut out = String::from(CACHE_HEADER);
        out.push('\n');
        for (path, entry) in entries {
            let path_bytes = path_to_bytes(path);
            let _ = writeln!(
                &mut out,
                "{} {} {} {} {} {} {}",
                hex_encode(&path_bytes),
                entry.fingerprint.len,
                entry.fingerprint.mtime_ns,
                entry.fingerprint.ctime_ns,
                entry.fingerprint.inode,
                entry.blob.to_hex(),
                entry.hashed_at_ms
            );
        }
        let checksum = blake3::hash(out.as_bytes()).to_hex();
        let _ = writeln!(&mut out, "{CHECKSUM_PREFIX}{checksum}");
        out
    }
}

/// Split off the checksum line and return the body it covers.
fn verified_body<'a>(path: &Path, contents: &'a str) -> Result<&'a str> {
    let without_newline = contents
        .strip_suffix('\n')
        .ok_or_else(|| invalid_cache(path, "missing checksum"))?;
    let start = without_newline.rfind('\n').map_or(0, |index| index + 1);
    let (body, last) = contents.split_at(start);
    let expected = last
        .trim_end()
        .strip_prefix(CHECKSUM_PREFIX)
        .ok_or_else(|| invalid_cache(path, "missing checksum"))?;
    if blake3::hash(body.as_bytes()).to_hex().as_str() != expected {
        return Err(invalid_cache(path, "checksum mismatch"));
    }
    Ok(body)
}

fn parse_line(cache_path: &Path, line: &str) -> Result<(PathBuf, CacheEntry)> {
    let mut parts = line.split_whitespace();
    let path_hex = parts
        .next()
        .ok_or_else(|| invalid_cache(cache_path, "missing path"))?;
    let len = parse_u64(parts.next(), cache_path, "invalid size")?;
    let mtime_ns = parse_i128(parts.next(), cache_path, "invalid mtime")?;
    let ctime_ns = parse_i128(parts.next(), cache_path, "invalid ctime")?;
    let inode = parse_u64(parts.next(), cache_path, "invalid inode")?;
    let blob_hex = parts
        .next()
        .ok_or_else(|| invalid_cache(cache_path, "missing blob id"))?;
    let hashed_at_ms = parse_u64(parts.next(), cache_path, "invalid hash time")?;
    if parts.next().is_some() {
        return Err(invalid_cache(cache_path, "extra fields"));
    }

    let path_bytes =
        hex_decode(path_hex).ok_or_else(|| invalid_cache(cache_path, "invalid path encoding"))?;
    let path = path_from_bytes(&path_bytes)
        .ok_or_else(|| invalid_cache(cache_path, "invalid path bytes"))?;
    let blob =
        ObjectId::from_hex(blob_hex).map_err(|_| invalid_cache(cache_path, "invalid blob id"))?;

    Ok((
        path,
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

fn parse_u64(value: Option<&str>, path: &Path, reason: &'static str) -> Result<u64> {
    value
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| invalid_cache(path, reason))
}

fn parse_i128(value: Option<&str>, path: &Path, reason: &'static str) -> Result<i128> {
    value
        .and_then(|value| value.parse::<i128>().ok())
        .ok_or_else(|| invalid_cache(path, reason))
}

fn invalid_cache(path: &Path, reason: &'static str) -> Error {
    Error::InvalidCache {
        path: path.to_path_buf(),
        reason,
    }
}

pub(crate) fn now_ms() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        Err(_) => 0,
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn hex_decode(value: &str) -> Option<Vec<u8>> {
    if !value.len().is_multiple_of(2) {
        return None;
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let high = hex_nibble(pair[0])?;
        let low = hex_nibble(pair[1])?;
        out.push((high << 4) | low);
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(unix)]
fn path_to_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;

    path.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn path_to_bytes(path: &Path) -> Vec<u8> {
    path.to_string_lossy().as_bytes().to_vec()
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    Some(PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    String::from_utf8(bytes.to_vec()).ok().map(PathBuf::from)
}
