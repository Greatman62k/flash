use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reflink_copy::reflink_file_to_path;

use crate::error::{Error, Result};
use crate::platform;
use crate::types::{ObjectId, Snapshot};
use crate::vault::cache::FileFingerprint;
use crate::vault::fs::{
    TempPath, create_unique_temp_file, hash_file, io_error, rename_temp, unique_temp_path,
    write_atomic, write_atomic_path_unsynced,
};
use crate::vault::snapshot::{decode_snapshot, encode_snapshot};
use crate::vault::tree::Tree;

const FORMAT_BODY: &str = "flash-vault\nversion=1\n";
const FORMAT_VERSION: u8 = 1;
const MAX_CAPTURE_ATTEMPTS: usize = 4;
const MAX_TEMP_COLLISION_ATTEMPTS: usize = 32;
const MAX_PIN_NAME_ATTEMPTS: usize = 32;
const STALE_TEMP_AGE: Duration = Duration::from_secs(60 * 60);

static NEXT_PIN: AtomicU64 = AtomicU64::new(0);
static ACTIVE_PINS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
const MAX_VERIFIED_OBJECTS: usize = 100_000;
const VERIFIED_CACHE_HEADER: &str = "flash-verified 1";
static VERIFIED_OBJECTS: OnceLock<Mutex<VerifiedCacheState>> = OnceLock::new();

#[derive(Default)]
struct VerifiedCacheState {
    entries: HashMap<VerifiedObjectKey, FileFingerprint>,
    loaded: HashSet<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct VerifiedObjectKey {
    vault: PathBuf,
    kind: ObjectKind,
    id: ObjectId,
}

/// The kind of object stored in the vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ObjectKind {
    Blob,
    Tree,
    Snapshot,
}

impl ObjectKind {
    pub(crate) fn directory(self) -> &'static str {
        match self {
            Self::Blob => "blob",
            Self::Tree => "tree",
            Self::Snapshot => "snap",
        }
    }
}

/// A project vault rooted outside the workspace.
#[derive(Debug, Clone)]
pub struct Vault {
    root: PathBuf,
    objects: PathBuf,
}

/// An exclusive project lock held until this value is dropped.
pub struct VaultLock {
    _file: File,
}

/// A captured blob plus the source fingerprint verified during capture.
pub(crate) struct CapturedBlob {
    pub(crate) id: ObjectId,
    pub(crate) fingerprint: FileFingerprint,
}

/// A temporary GC pin for one snapshot.
pub struct SnapshotPin {
    vault: Vault,
    path: PathBuf,
    file: Option<File>,
}

impl Drop for SnapshotPin {
    fn drop(&mut self) {
        unregister_pin(&self.path);
        // Release the lock before removing the file so this also works on
        // platforms that do not allow removing an open file.
        let _ = self.file.take();
        let _ = self.vault.unpin_snapshot(&self.path);
    }
}

impl Vault {
    /// Create a vault or open an existing one at `root`.
    pub fn create(root: &Path) -> Result<Self> {
        ensure_or_create_private_dir(root, "vault root")?;
        let objects = root.join("objects");
        ensure_or_create_private_dir(&objects, "objects directory")?;

        for kind in [ObjectKind::Blob, ObjectKind::Tree, ObjectKind::Snapshot] {
            let dir = objects.join(kind.directory());
            ensure_or_create_private_dir(&dir, "object directory")?;
        }
        let pins = root.join("pins");
        ensure_or_create_private_dir(&pins, "pins directory")?;

        for name in ["HEAD", "lock"] {
            ensure_or_create_private_file(&root.join(name), "vault file")?;
        }

        let format_path = root.join("FORMAT");
        match fs::symlink_metadata(&format_path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(Error::InvalidVaultLayout {
                    path: format_path,
                    reason: "FORMAT is a symlink",
                });
            }
            Ok(metadata) if metadata.is_file() => {
                validate_format(&format_path)?;
                platform::set_private_file(&format_path)
                    .map_err(|error| io_error("secure vault file", &format_path, error))?;
            }
            Ok(_) => {
                return Err(Error::InvalidVaultLayout {
                    path: format_path,
                    reason: "FORMAT is not a regular file",
                });
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                write_atomic(root, "FORMAT", format_contents().as_bytes())?;
            }
            Err(error) => return Err(io_error("stat", &format_path, error)),
        }

        harden_vault_tree(root)?;
        Ok(Self {
            root: root.to_path_buf(),
            objects,
        })
    }

    /// Open an existing vault and validate its layout and format marker.
    pub fn open(root: &Path) -> Result<Self> {
        require_dir(root, "vault root")?;
        let objects = root.join("objects");
        require_dir(&objects, "objects directory")?;

        for kind in [ObjectKind::Blob, ObjectKind::Tree, ObjectKind::Snapshot] {
            require_dir(&objects.join(kind.directory()), "object directory")?;
        }
        for name in ["FORMAT", "HEAD", "lock"] {
            require_file(&root.join(name), "vault file")?;
        }
        let pins = root.join("pins");
        match fs::symlink_metadata(&pins) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(Error::InvalidVaultLayout {
                    path: pins,
                    reason: "pins directory",
                });
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error("stat", &pins, error)),
        }

        harden_vault_tree(root)?;
        validate_format(&root.join("FORMAT"))?;

        Ok(Self {
            root: root.to_path_buf(),
            objects,
        })
    }

    /// Vault root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Path of a stored object.
    pub fn object_path(&self, kind: ObjectKind, id: ObjectId) -> PathBuf {
        self.object_dir(kind).join(id.to_hex())
    }

    /// Store a file's bytes as a blob, cloning when the filesystem allows it.
    pub fn put_blob_from_file(&self, source: &Path) -> Result<ObjectId> {
        Ok(self.put_blob_from_file_verified(source)?.id)
    }

    pub(crate) fn put_blob_from_file_verified(&self, source: &Path) -> Result<CapturedBlob> {
        for attempt in 0..MAX_CAPTURE_ATTEMPTS {
            let (mut source_file, before) = open_source_nofollow(source)?;
            let temp =
                copy_source_to_temp(&mut source_file, &self.object_dir(ObjectKind::Blob), source)?;
            platform::set_private_file(temp.path())
                .map_err(|error| io_error("secure temporary file", temp.path(), error))?;

            let id = hash_file(temp.path())?;

            // Check both the opened descriptor and the path after hashing so
            // writes, replacements and symlink swaps are treated as unstable.
            let after_fd = source_file
                .metadata()
                .map_err(|error| capture_source_error("stat", source, error))?;
            let after_fd = FileFingerprint::from_metadata(&after_fd);
            let after_path = match fs::symlink_metadata(source) {
                Ok(metadata) if metadata.file_type().is_symlink() || metadata.is_dir() => {
                    return Err(Error::WorkspaceChanged {
                        path: source.to_path_buf(),
                    });
                }
                Ok(metadata) if metadata.is_file() => FileFingerprint::from_metadata(&metadata),
                Ok(_) => {
                    return Err(Error::NotRegularFile {
                        path: source.to_path_buf(),
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Err(Error::WorkspaceChanged {
                        path: source.to_path_buf(),
                    });
                }
                Err(error) => return Err(io_error("stat", source, error)),
            };

            if before != after_fd || before != after_path {
                if attempt + 1 == MAX_CAPTURE_ATTEMPTS {
                    return Err(Error::UnstableFile {
                        path: source.to_path_buf(),
                    });
                }
                continue;
            }
            let target = self.object_path(ObjectKind::Blob, id);
            if self.object_exists(&target)? {
                self.verify_object_cached(ObjectKind::Blob, id)?;
                return Ok(CapturedBlob {
                    id,
                    fingerprint: before,
                });
            }

            let file = File::open(temp.path())
                .map_err(|error| io_error("open temporary file", temp.path(), error))?;
            platform::sync_file(&file)
                .map_err(|error| io_error("sync temporary file", temp.path(), error))?;
            drop(file);
            rename_temp(temp, &target, &self.object_dir(ObjectKind::Blob))?;
            self.remember_verified_object(ObjectKind::Blob, id)?;
            return Ok(CapturedBlob {
                id,
                fingerprint: before,
            });
        }

        Err(Error::UnstableFile {
            path: source.to_path_buf(),
        })
    }

    /// Store raw object bytes under a content address.
    pub fn put_bytes(&self, kind: ObjectKind, bytes: &[u8]) -> Result<ObjectId> {
        let id = ObjectId::from_content(bytes);
        let target = self.object_path(kind, id);
        if self.object_exists(&target)? {
            self.verify_object_cached(kind, id)?;
            return Ok(id);
        }

        let (temp, mut file) = create_unique_temp_file(&self.object_dir(kind))?;
        file.write_all(bytes)
            .map_err(|error| io_error("write temporary file", temp.path(), error))?;
        platform::sync_file(&file)
            .map_err(|error| io_error("sync temporary file", temp.path(), error))?;
        drop(file);
        rename_temp(temp, &target, &self.object_dir(kind))?;
        self.remember_verified_object(kind, id)?;
        Ok(id)
    }

    /// Store a canonical tree object.
    pub fn put_tree(&self, tree: &Tree) -> Result<ObjectId> {
        self.put_bytes(ObjectKind::Tree, &tree.encode())
    }

    /// Store a snapshot object.
    pub fn put_snapshot(&self, snapshot: &Snapshot) -> Result<ObjectId> {
        self.put_bytes(ObjectKind::Snapshot, &encode_snapshot(snapshot))
    }

    /// Read and decode a snapshot object.
    pub fn read_snapshot(&self, id: ObjectId) -> Result<Snapshot> {
        let bytes = self.read_object(ObjectKind::Snapshot, id)?;
        decode_snapshot(&bytes)
    }

    /// Read an object and verify that its bytes match its id.
    pub fn read_object(&self, kind: ObjectKind, id: ObjectId) -> Result<Vec<u8>> {
        let path = self.object_path(kind, id);
        require_regular_object(&path, "read")?;
        let bytes = fs::read(&path).map_err(|error| io_error("read", &path, error))?;
        let actual = ObjectId::from_content(&bytes);
        if actual != id {
            return Err(Error::CorruptObject {
                path,
                expected: id,
                actual,
            });
        }
        Ok(bytes)
    }

    /// Verify an object without loading it all into memory.
    pub fn verify_object(&self, kind: ObjectKind, id: ObjectId) -> Result<()> {
        let path = self.object_path(kind, id);
        require_regular_object(&path, "read")?;
        let actual = hash_file(&path)?;
        if actual != id {
            return Err(Error::CorruptObject {
                path,
                expected: id,
                actual,
            });
        }
        Ok(())
    }

    /// Verify an object once per unchanged metadata fingerprint.
    ///
    /// Object files are private and content-addressed. This cache avoids
    /// re-reading every unchanged blob on each checkpoint; restore still hashes
    /// every byte it hands back to a workspace. Entries are persisted in the
    /// vault keyed by object metadata and invalidated when that metadata changes.
    pub(crate) fn verify_object_cached(&self, kind: ObjectKind, id: ObjectId) -> Result<()> {
        let path = self.object_path(kind, id);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(Error::CorruptObject {
                    path,
                    expected: id,
                    actual: ObjectId::from_bytes([0; 32]),
                });
            }
            Err(error) => return Err(io_error("read", &path, error)),
        };
        if !metadata.is_file() {
            return Err(Error::InvalidVaultLayout {
                path,
                reason: "object is not a regular file",
            });
        }
        let fingerprint = FileFingerprint::from_metadata(&metadata);
        let key = VerifiedObjectKey {
            vault: self.root.clone(),
            kind,
            id,
        };
        {
            let cache = verified_cache();
            let mut state = cache.lock().map_err(|_| Error::InvalidVaultLayout {
                path: self.root.clone(),
                reason: "verified object cache lock poisoned",
            })?;
            ensure_verified_cache_loaded(&mut state, &self.root);
            if state.entries.get(&key).copied() == Some(fingerprint) {
                return Ok(());
            }
        }
        self.verify_object(kind, id)?;
        let cache = verified_cache();
        if let Ok(mut state) = cache.lock() {
            if state.entries.len() >= MAX_VERIFIED_OBJECTS {
                state.entries.clear();
            }
            state.entries.insert(key, fingerprint);
        }
        Ok(())
    }

    fn remember_verified_object(&self, kind: ObjectKind, id: ObjectId) -> Result<()> {
        let path = self.object_path(kind, id);
        let metadata =
            fs::symlink_metadata(&path).map_err(|error| io_error("stat", &path, error))?;
        if !metadata.is_file() {
            return Err(Error::InvalidVaultLayout {
                path,
                reason: "object is not a regular file",
            });
        }
        let key = VerifiedObjectKey {
            vault: self.root.clone(),
            kind,
            id,
        };
        let cache = verified_cache();
        if let Ok(mut state) = cache.lock() {
            ensure_verified_cache_loaded(&mut state, &self.root);
            if state.entries.len() >= MAX_VERIFIED_OBJECTS {
                state.entries.clear();
            }
            state
                .entries
                .insert(key, FileFingerprint::from_metadata(&metadata));
        }
        Ok(())
    }

    /// Persist verified object fingerprints for this vault.
    pub(crate) fn save_verified_cache(&self) -> Result<()> {
        let cache = verified_cache();
        let mut entries = {
            let mut state = cache.lock().map_err(|_| Error::InvalidVaultLayout {
                path: self.root.clone(),
                reason: "verified object cache lock poisoned",
            })?;
            ensure_verified_cache_loaded(&mut state, &self.root);
            let mut entries = Vec::new();
            for (key, fingerprint) in &state.entries {
                if key.vault != self.root {
                    continue;
                }
                let path = self.object_path(key.kind, key.id);
                if fs::symlink_metadata(&path).is_ok_and(|metadata| {
                    metadata.is_file() && FileFingerprint::from_metadata(&metadata) == *fingerprint
                }) {
                    entries.push((key.kind, key.id, *fingerprint));
                }
            }
            entries
        };
        entries.sort_by_key(|left| (left.0, left.1));
        let mut text = String::from(VERIFIED_CACHE_HEADER);
        text.push('\n');
        for (kind, id, fingerprint) in entries {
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
        write_atomic_path_unsynced(&self.root.join("VERIFIED"), text.as_bytes())
    }

    /// Read the latest snapshot id, if HEAD is empty.
    pub fn read_head(&self) -> Result<Option<ObjectId>> {
        let path = self.root.join("HEAD");
        let contents = fs::read_to_string(&path).map_err(|error| io_error("read", &path, error))?;
        let value = contents.trim();
        if value.is_empty() {
            return Ok(None);
        }
        ObjectId::from_hex(value)
            .map(Some)
            .map_err(|_| Error::InvalidHead {
                path,
                reason: "expected one 64-character hexadecimal object id",
            })
    }

    /// Replace HEAD atomically.
    pub fn write_head(&self, id: ObjectId) -> Result<()> {
        let contents = format!("{}\n", id.to_hex());
        write_atomic(&self.root, "HEAD", contents.as_bytes())
    }

    /// Pin a snapshot and its reachable objects against garbage collection.
    pub fn pin_snapshot(&self, id: ObjectId) -> Result<SnapshotPin> {
        let _lock = self.lock()?;
        let pins = self.root.join("pins");
        ensure_or_create_private_dir(&pins, "pins directory")?;

        let (mut temp, mut file) = create_unique_temp_file(&pins)?;
        file.write_all(b"pin\n")
            .map_err(|error| io_error("write pin", temp.path(), error))?;
        platform::sync_file(&file).map_err(|error| io_error("sync pin", temp.path(), error))?;
        file.lock()
            .map_err(|error| io_error("lock pin", temp.path(), error))?;

        let mut final_path = None;
        for _ in 0..MAX_PIN_NAME_ATTEMPTS {
            let candidate = unique_pin_path(&pins, id);
            match fs::symlink_metadata(&candidate) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    final_path = Some(candidate);
                    break;
                }
                Ok(_) => continue,
                Err(error) => return Err(io_error("stat", &candidate, error)),
            }
        }
        let Some(final_path) = final_path else {
            return Err(io_error(
                "create pin",
                &pins,
                io::Error::new(io::ErrorKind::AlreadyExists, "pin name collided repeatedly"),
            ));
        };

        fs::rename(temp.path(), &final_path)
            .map_err(|error| io_error("rename pin", &final_path, error))?;
        temp.disarm();
        platform::sync_dir(&pins).map_err(|error| io_error("sync directory", &pins, error))?;
        register_pin(&final_path);
        Ok(SnapshotPin {
            vault: self.clone(),
            path: final_path,
            file: Some(file),
        })
    }

    fn unpin_snapshot(&self, path: &Path) -> Result<()> {
        let _lock = self.lock()?;
        match fs::remove_file(path) {
            Ok(()) => {
                if let Some(parent) = path.parent() {
                    let _ = platform::sync_dir(parent);
                }
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_error("remove pin", path, error)),
        }
    }

    /// Snapshot ids currently pinned against garbage collection.
    pub fn pinned_snapshots(&self) -> Result<HashSet<ObjectId>> {
        Ok(self.pin_entries()?.into_iter().map(|(id, _)| id).collect())
    }

    pub(crate) fn pin_entries(&self) -> Result<Vec<(ObjectId, PathBuf)>> {
        let dir = self.root.join("pins");
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(io_error("read", &dir, error)),
        };
        let mut pins = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| io_error("read directory entry", &dir, error))?;
            let path = entry.path();
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(io_error("stat", &path, error)),
            };
            if metadata.file_type().is_symlink() || !metadata.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let id_part = name.split('.').next().unwrap_or(name);
            if let Ok(id) = ObjectId::from_hex(id_part) {
                pins.push((id, path));
            }
        }
        pins.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
        Ok(pins)
    }

    pub(crate) fn remove_pin_file(&self, path: &Path) -> Result<bool> {
        match fs::remove_file(path) {
            Ok(()) => {
                if let Some(parent) = path.parent() {
                    let _ = platform::sync_dir(parent);
                }
                Ok(true)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(io_error("remove pin", path, error)),
        }
    }

    /// Try to take the project lock without waiting.
    pub fn try_lock(&self) -> Result<Option<VaultLock>> {
        let path = self.root.join("lock");
        let file = platform::open_private_file(&path)
            .map_err(|error| io_error("open lock", &path, error))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(VaultLock { _file: file })),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(fs::TryLockError::Error(error)) => Err(io_error("lock", &path, error)),
        }
    }

    /// Take the project lock, waiting for another writer.
    pub fn lock(&self) -> Result<VaultLock> {
        let path = self.root.join("lock");
        let file = platform::open_private_file(&path)
            .map_err(|error| io_error("open lock", &path, error))?;
        file.lock()
            .map_err(|error| io_error("lock", &path, error))?;
        Ok(VaultLock { _file: file })
    }

    fn object_dir(&self, kind: ObjectKind) -> PathBuf {
        self.objects.join(kind.directory())
    }

    fn object_exists(&self, path: &Path) -> Result<bool> {
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_symlink() => Err(Error::InvalidVaultLayout {
                path: path.to_path_buf(),
                reason: "object is a symlink",
            }),
            Ok(metadata) => Ok(metadata.is_file()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(io_error("stat", path, error)),
        }
    }
}

fn verified_cache() -> &'static Mutex<VerifiedCacheState> {
    VERIFIED_OBJECTS.get_or_init(|| Mutex::new(VerifiedCacheState::default()))
}

fn ensure_verified_cache_loaded(state: &mut VerifiedCacheState, root: &Path) {
    if state.loaded.contains(root) {
        return;
    }
    if let Ok(contents) = fs::read_to_string(root.join("VERIFIED")) {
        let mut lines = contents.lines();
        if lines.next() == Some(VERIFIED_CACHE_HEADER) {
            for line in lines {
                if let Some((key, fingerprint)) = parse_verified_line(root, line) {
                    state.entries.insert(key, fingerprint);
                }
            }
        }
    }
    state.loaded.insert(root.to_path_buf());
}

fn parse_verified_line(root: &Path, line: &str) -> Option<(VerifiedObjectKey, FileFingerprint)> {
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
        VerifiedObjectKey {
            vault: root.to_path_buf(),
            kind,
            id,
        },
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
        state.entries.clear();
        state.loaded.clear();
    }
}

fn active_pins() -> &'static Mutex<HashSet<PathBuf>> {
    ACTIVE_PINS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn register_pin(path: &Path) {
    if let Ok(mut pins) = active_pins().lock() {
        pins.insert(path.to_path_buf());
    }
}

fn unregister_pin(path: &Path) {
    if let Ok(mut pins) = active_pins().lock() {
        pins.remove(path);
    }
}

pub(crate) fn pin_is_active_in_process(path: &Path) -> bool {
    match active_pins().lock() {
        Ok(pins) => pins.contains(path),
        Err(_) => true,
    }
}

fn open_source_nofollow(source: &Path) -> Result<(File, FileFingerprint)> {
    let before = fs::symlink_metadata(source)
        .map_err(|error| capture_source_error("stat", source, error))?;
    if before.file_type().is_symlink() || before.is_dir() {
        return Err(Error::WorkspaceChanged {
            path: source.to_path_buf(),
        });
    }
    if !before.is_file() {
        return Err(Error::NotRegularFile {
            path: source.to_path_buf(),
        });
    }

    #[cfg(unix)]
    {
        let fd = rustix::fs::openat(
            rustix::fs::CWD,
            source,
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::NOFOLLOW
                | rustix::fs::OFlags::NONBLOCK
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        );
        let file = match fd {
            Ok(fd) => File::from(fd),
            Err(errno) => {
                let error = io::Error::from(errno);
                if error.kind() == io::ErrorKind::NotFound {
                    return Err(Error::WorkspaceChanged {
                        path: source.to_path_buf(),
                    });
                }
                if fs::symlink_metadata(source).is_ok_and(|m| m.file_type().is_symlink()) {
                    return Err(Error::WorkspaceChanged {
                        path: source.to_path_buf(),
                    });
                }
                return Err(capture_source_error("open", source, error));
            }
        };
        let metadata = file
            .metadata()
            .map_err(|error| capture_source_error("stat", source, error))?;
        if metadata.is_file() {
            return Ok((file, FileFingerprint::from_metadata(&metadata)));
        }
        Err(non_regular_source_error(source))
    }
    #[cfg(not(unix))]
    {
        let file =
            File::open(source).map_err(|error| capture_source_error("open", source, error))?;
        let metadata = file
            .metadata()
            .map_err(|error| capture_source_error("stat", source, error))?;
        if !metadata.is_file() {
            return Err(Error::WorkspaceChanged {
                path: source.to_path_buf(),
            });
        }
        Ok((file, FileFingerprint::from_metadata(&metadata)))
    }
}

fn non_regular_source_error(source: &Path) -> Error {
    match fs::symlink_metadata(source) {
        Ok(metadata) if metadata.file_type().is_symlink() || metadata.is_dir() => {
            Error::WorkspaceChanged {
                path: source.to_path_buf(),
            }
        }
        _ => Error::NotRegularFile {
            path: source.to_path_buf(),
        },
    }
}

fn copy_source_to_temp(source: &mut File, dir: &Path, source_path: &Path) -> Result<TempPath> {
    for _ in 0..MAX_TEMP_COLLISION_ATTEMPTS {
        let candidate = unique_temp_path(dir);
        match reflink_file_to_path(&*source, &candidate) {
            Ok(()) => return Ok(TempPath::created(candidate)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(Error::WorkspaceChanged {
                    path: source_path.to_path_buf(),
                });
            }
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                return Err(io_error("copy", source_path, error));
            }
            Err(_) => {
                source
                    .seek(SeekFrom::Start(0))
                    .map_err(|error| capture_source_error("seek", source_path, error))?;
                match platform::create_temp_file(&candidate) {
                    Ok(mut destination) => {
                        let temp = TempPath::created(candidate);
                        io::copy(source, &mut destination)
                            .map_err(|error| capture_source_error("copy", source_path, error))?;
                        return Ok(temp);
                    }
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(error) => {
                        return Err(io_error("create temporary file", &candidate, error));
                    }
                }
            }
        }
    }
    Err(io_error(
        "create temporary file",
        dir,
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "temporary file name collided repeatedly",
        ),
    ))
}

fn capture_source_error(action: &'static str, path: &Path, source: io::Error) -> Error {
    if source.kind() == io::ErrorKind::NotFound {
        Error::WorkspaceChanged {
            path: path.to_path_buf(),
        }
    } else {
        io_error(action, path, source)
    }
}

fn unique_pin_path(pins: &Path, id: ObjectId) -> PathBuf {
    let sequence = NEXT_PIN.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    pins.join(format!(
        "{}.{}.{}.{}",
        id.to_hex(),
        std::process::id(),
        nanos,
        sequence
    ))
}

fn validate_format(path: &Path) -> Result<()> {
    let contents = fs::read_to_string(path).map_err(|error| io_error("read", path, error))?;
    if let Some(version) = contents
        .lines()
        .find_map(|line| line.strip_prefix("version="))
        .and_then(|value| value.parse::<u8>().ok())
        && version != FORMAT_VERSION
    {
        return Err(Error::UnsupportedVaultVersion {
            path: path.to_path_buf(),
            version,
        });
    }
    if contents != format_contents() {
        return Err(Error::InvalidVaultFormat {
            path: path.to_path_buf(),
            reason: "format version or hash does not match",
        });
    }
    Ok(())
}

fn format_contents() -> String {
    let hash = ObjectId::from_content(FORMAT_BODY.as_bytes());
    format!("{FORMAT_BODY}hash={}\n", hash.to_hex())
}

fn require_dir(path: &Path, what: &'static str) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => Ok(()),
        _ => Err(Error::InvalidVaultLayout {
            path: path.to_path_buf(),
            reason: what,
        }),
    }
}

fn require_file(path: &Path, what: &'static str) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => Ok(()),
        _ => Err(Error::InvalidVaultLayout {
            path: path.to_path_buf(),
            reason: what,
        }),
    }
}

fn require_regular_object(path: &Path, action: &'static str) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(Error::InvalidVaultLayout {
            path: path.to_path_buf(),
            reason: "object is a symlink",
        }),
        Ok(metadata) if metadata.is_file() => Ok(()),
        Ok(_) => Err(Error::InvalidVaultLayout {
            path: path.to_path_buf(),
            reason: "object is not a regular file",
        }),
        Err(error) => Err(io_error(action, path, error)),
    }
}

fn ensure_or_create_private_dir(path: &Path, what: &'static str) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(Error::InvalidVaultLayout {
            path: path.to_path_buf(),
            reason: what,
        }),
        Ok(metadata) if metadata.is_dir() => platform::set_private_dir(path)
            .map_err(|error| io_error("secure vault directory", path, error)),
        Ok(_) => Err(Error::InvalidVaultLayout {
            path: path.to_path_buf(),
            reason: what,
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            platform::create_private_dir_all(path)
                .map_err(|error| io_error("create vault directory", path, error))
        }
        Err(error) => Err(io_error("stat", path, error)),
    }
}

fn ensure_or_create_private_file(path: &Path, what: &'static str) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(Error::InvalidVaultLayout {
            path: path.to_path_buf(),
            reason: what,
        }),
        Ok(metadata) if metadata.is_file() => platform::set_private_file(path)
            .map_err(|error| io_error("secure vault file", path, error)),
        Ok(_) => Err(Error::InvalidVaultLayout {
            path: path.to_path_buf(),
            reason: what,
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            platform::open_private_file(path)
                .map_err(|error| io_error("create vault file", path, error))?;
            Ok(())
        }
        Err(error) => Err(io_error("stat", path, error)),
    }
}

fn harden_vault_tree(root: &Path) -> Result<()> {
    harden_dir(root, SystemTime::now())
}

fn harden_dir(dir: &Path, now: SystemTime) -> Result<()> {
    platform::set_private_dir(dir)
        .map_err(|error| io_error("secure vault directory", dir, error))?;
    let entries = fs::read_dir(dir).map_err(|error| io_error("read", dir, error))?;
    for entry in entries {
        let entry = entry.map_err(|error| io_error("read directory entry", dir, error))?;
        let path = entry.path();
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(io_error("stat", &path, error)),
        };
        if metadata.file_type().is_symlink() {
            return Err(Error::InvalidVaultLayout {
                path,
                reason: "vault layout contains a symlink",
            });
        }
        if metadata.is_dir() {
            harden_dir(&path, now)?;
        } else if metadata.is_file() {
            if is_stale_temp_file(&path, &metadata, now) {
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(io_error("remove stale temporary file", &path, error));
                    }
                }
            } else {
                match platform::set_private_file(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(io_error("secure vault file", &path, error)),
                }
            }
        } else {
            return Err(Error::InvalidVaultLayout {
                path,
                reason: "vault layout contains an unsupported file type",
            });
        }
    }
    Ok(())
}

fn is_stale_temp_file(path: &Path, metadata: &fs::Metadata, now: SystemTime) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    if !is_temp_file_name(name) {
        return false;
    }
    let Ok(modified) = metadata.modified() else {
        return false;
    };
    now.duration_since(modified)
        .is_ok_and(|age| age >= STALE_TEMP_AGE)
}

#[cfg(unix)]
fn is_temp_file_name(name: &std::ffi::OsStr) -> bool {
    use std::os::unix::ffi::OsStrExt;

    let bytes = name.as_bytes();
    bytes.starts_with(b".tmp-")
        || bytes.starts_with(b".flash-link-")
        || bytes.starts_with(b".flash-restore-")
}

#[cfg(not(unix))]
fn is_temp_file_name(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy();
    name.starts_with(".tmp-")
        || name.starts_with(".flash-link-")
        || name.starts_with(".flash-restore-")
}
