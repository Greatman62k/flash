use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reflink_copy::reflink_file_to_path;

use crate::error::{Error, Result};
use crate::platform;
use crate::types::{ObjectId, Snapshot};
use crate::vault::cache::{FileFingerprint, now_ms};
use crate::vault::fs::{
    TempPath, create_unique_temp_file, hash_file, hash_open_file, io_error, rename_temp,
    rename_temp_unsynced_dir, unique_temp_path, write_atomic, write_atomic_path_unsynced,
};
use crate::vault::snapshot::{decode_snapshot, encode_snapshot};
use crate::vault::sparse::{self, Sparse};
use crate::vault::tree::Tree;
use crate::vault::verified;
#[cfg(test)]
pub(crate) use crate::vault::verified::clear_verified_object_cache_for_test;

mod sparse_stored;

const FORMAT_BODY: &str = "flash-vault\nversion=1\n";
const FORMAT_VERSION: u8 = 1;
const MAX_CAPTURE_ATTEMPTS: usize = 4;
const MAX_TEMP_COLLISION_ATTEMPTS: usize = 32;
const MAX_PIN_NAME_ATTEMPTS: usize = 32;
const STALE_TEMP_AGE: Duration = Duration::from_secs(60 * 60);

static NEXT_PIN: AtomicU64 = AtomicU64::new(0);
static ACTIVE_PINS: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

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

/// Blobs captured during one checkpoint, synced and renamed together.
pub(crate) struct BlobBatch {
    /// What every object in the batch is.
    kind: ObjectKind,
    state: Mutex<BatchState>,
}

#[derive(Default)]
struct BatchState {
    pending: Vec<PendingBlob>,
    ids: HashSet<ObjectId>,
}

struct PendingBlob {
    temp: TempPath,
    target: PathBuf,
    id: ObjectId,
}

type BlobCheck = Result<(bool, Option<(ObjectId, FileFingerprint)>)>;

impl BlobBatch {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(BatchState::default()),
            kind: ObjectKind::Blob,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BatchState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Return false when this batch already holds the same object id.
    fn insert_id(&self, id: ObjectId) -> bool {
        self.lock().ids.insert(id)
    }

    fn push(&self, pending: PendingBlob) {
        self.lock().pending.push(pending);
    }

    /// Sync the batch, rename every temp into place, and make the directory
    /// entries durable. The caller must not write a snapshot before this returns.
    pub(crate) fn finish(&self, vault: &Vault) -> Result<()> {
        let pending = {
            let mut state = self.lock();
            if state.pending.is_empty() {
                return Ok(());
            }
            std::mem::take(&mut state.pending)
        };
        sync_pending(vault, &pending)?;
        let threads = std::thread::available_parallelism()
            .map(|count| count.get())
            .unwrap_or(1)
            .min(8)
            .min(pending.len());
        let results = rename_pending(pending, threads);
        let mut records = Vec::new();
        for result in results {
            records.push(result?);
        }
        {
            let mut cache = verified::lock(&vault.root)?;
            for (id, fingerprint) in records {
                cache.record(&vault.root, self.kind, id, fingerprint);
            }
        }
        self.lock().ids.clear();
        let dir = vault.object_dir(self.kind);
        platform::sync_dir(&dir).map_err(|error| io_error("sync directory", &dir, error))?;
        Ok(())
    }

    pub(crate) fn for_trees() -> Self {
        Self {
            kind: ObjectKind::Tree,
            ..Self::new()
        }
    }
}

#[cfg(target_os = "linux")]
const SYNC_BATCH_MIN: usize = 64;

fn sync_pending(vault: &Vault, pending: &[PendingBlob]) -> Result<()> {
    let _perf_fn = crate::perf::span("batch.sync");
    #[cfg(target_os = "linux")]
    if pending.len() >= SYNC_BATCH_MIN {
        let dir = vault.object_dir(ObjectKind::Blob);
        let file = File::open(&dir).map_err(|error| io_error("open", &dir, error))?;
        rustix::fs::syncfs(&file)
            .map_err(|error| io_error("sync", &dir, io::Error::from(error)))?;
        return Ok(());
    }
    let _ = vault;
    for pending in pending {
        let file = File::open(pending.temp.path())
            .map_err(|error| io_error("open", pending.temp.path(), error))?;
        platform::sync_file(&file).map_err(|error| io_error("sync", pending.temp.path(), error))?;
        crate::progress::step();
    }
    Ok(())
}

fn rename_pending(
    pending: Vec<PendingBlob>,
    threads: usize,
) -> Vec<Result<(ObjectId, FileFingerprint)>> {
    let _perf_fn = crate::perf::span("batch.rename");
    if threads <= 1 || pending.len() < 256 {
        return pending.into_iter().map(rename_one_pending).collect();
    }
    let mut results = Vec::with_capacity(pending.len());
    let mut panicked = false;
    let mut chunks: Vec<Vec<PendingBlob>> = (0..threads).map(|_| Vec::new()).collect();
    for (index, item) in pending.into_iter().enumerate() {
        chunks[index % threads].push(item);
    }
    let progress = crate::progress::current();
    std::thread::scope(|scope| {
        let handles: Vec<_> = chunks
            .into_iter()
            .map(|chunk| {
                let progress = &progress;
                scope.spawn(move || {
                    let _counting = progress.install();
                    chunk
                        .into_iter()
                        .map(rename_one_pending)
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for handle in handles {
            match handle.join() {
                Ok(local) => results.extend(local),
                Err(_) => panicked = true,
            }
        }
    });
    if panicked {
        results.push(Err(Error::InvalidVaultLayout {
            path: PathBuf::from("objects/blob"),
            reason: "blob rename thread failed",
        }));
    }
    results
}

fn rename_one_pending(pending: PendingBlob) -> Result<(ObjectId, FileFingerprint)> {
    crate::progress::step();
    rename_temp_unsynced_dir(pending.temp, &pending.target)?;
    let metadata = fs::symlink_metadata(&pending.target)
        .map_err(|error| io_error("stat", &pending.target, error))?;
    if !metadata.is_file() {
        return Err(Error::InvalidVaultLayout {
            path: pending.target,
            reason: "object is not a regular file",
        });
    }
    Ok((pending.id, FileFingerprint::from_metadata(&metadata)))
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

        harden_vault_tree(root, None)?;
        Ok(Self {
            root: root.to_path_buf(),
            objects,
        })
    }

    /// Open an existing vault and validate its layout and format marker.
    pub fn open(root: &Path) -> Result<Self> {
        let _perf_fn = crate::perf::span("vault.open");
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

        // Stored objects are left to `harden`: walking them made every guarded
        // command slower as history grew. Each one is still checked when used.
        harden_vault_tree(root, Some(&objects))?;
        validate_format(&root.join("FORMAT"))?;

        Ok(Self {
            root: root.to_path_buf(),
            objects,
        })
    }

    /// Repair permissions, reject symlinks and remove stale temporary files
    /// across the whole vault, stored objects included.
    pub fn harden(&self) -> Result<()> {
        harden_vault_tree(&self.root, None)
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
        let captured = self.put_blob_from_file_deferred(source)?;
        self.sync_blob_dir()?;
        Ok(captured)
    }

    /// Make blob renames durable. Snapshot builders call this once, before
    /// writing any tree or snapshot that refers to deferred blobs.
    pub(crate) fn sync_blob_dir(&self) -> Result<()> {
        let dir = self.object_dir(ObjectKind::Blob);
        platform::sync_dir(&dir).map_err(|error| io_error("sync directory", &dir, error))
    }

    /// Like `put_blob_from_file_verified`, but the caller must `sync_blob_dir`.
    /// File contents are still synced before the rename.
    pub(crate) fn put_blob_from_file_deferred(&self, source: &Path) -> Result<CapturedBlob> {
        self.put_blob_from_file_deferred_batch(source, None)
    }

    /// Capture a blob into a checkpoint batch. On Linux the batch flushes the
    /// vault filesystem once and renames all temps together in `finish`.
    pub(crate) fn put_blob_from_file_deferred_batch(
        &self,
        source: &Path,
        batch: Option<&BlobBatch>,
    ) -> Result<CapturedBlob> {
        crate::progress::step();
        for attempt in 0..MAX_CAPTURE_ATTEMPTS {
            let (mut source_file, before, sparse) =
                crate::perf::time("blob.open_inspect", || open_source_nofollow(source))?;
            if let Some(sparse) = sparse {
                // Saving a sparse file would store its holes as zeros, unless
                // the vault already holds its content, which takes no space.
                match self.capture_stored_sparse(
                    &mut source_file,
                    source,
                    before,
                    sparse.logical,
                )? {
                    sparse_stored::Stored::Blob(captured) => return Ok(captured),
                    sparse_stored::Stored::Missing => return Err(sparse.into_error(source)),
                    sparse_stored::Stored::Unstable if attempt + 1 == MAX_CAPTURE_ATTEMPTS => {
                        return Err(Error::UnstableFile {
                            path: source.to_path_buf(),
                        });
                    }
                    sparse_stored::Stored::Unstable => continue,
                }
            }
            let temp = crate::perf::time("blob.copy", || {
                copy_source_to_temp(&mut source_file, &self.object_dir(ObjectKind::Blob), source)
            })?;
            platform::set_private_file(temp.path())
                .map_err(|error| io_error("secure temporary file", temp.path(), error))?;

            let id = crate::perf::time("blob.hash_temp", || hash_file(temp.path()))?;
            crate::perf::add("blob.captured", 1);
            crate::perf::add(
                "blob.bytes",
                std::fs::metadata(temp.path()).map_or(0, |m| m.len()),
            );

            // Check both the opened descriptor and the path after hashing so
            // writes, replacements and symlink swaps are treated as unstable.
            let (after_fd, after_path) = current_fingerprints(source, &source_file)?;

            if before != after_fd || before != after_path {
                if attempt + 1 == MAX_CAPTURE_ATTEMPTS {
                    return Err(Error::UnstableFile {
                        path: source.to_path_buf(),
                    });
                }
                continue;
            }
            // Unchanged metadata proves nothing for a file written within the
            // timestamp tick: an in-place rewrite of the same size can leave
            // every field equal while the copy read a mix of old and new bytes.
            // Re-read the source and accept the copy only if it hashes the same.
            if before.is_racy(now_ms())
                && crate::perf::time("blob.rehash_racy", || {
                    hash_open_file(&mut source_file, source)
                })? != id
            {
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

            if let Some(batch) = batch {
                if batch.insert_id(id) {
                    batch.push(PendingBlob { temp, target, id });
                }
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
            rename_temp_unsynced_dir(temp, &target)?;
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
        let _perf_fn = crate::perf::span("obj.put_bytes");
        crate::progress::step();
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
    /// Like [`Vault::put_tree`], but leaves the sync and rename to `batch`.
    pub(crate) fn put_tree_batched(&self, tree: &Tree, batch: &BlobBatch) -> Result<ObjectId> {
        crate::progress::step();
        let bytes = tree.encode();
        let id = ObjectId::from_content(&bytes);
        let target = self.object_path(ObjectKind::Tree, id);
        if self.object_exists(&target)? {
            self.verify_object_cached(ObjectKind::Tree, id)?;
            return Ok(id);
        }
        if batch.insert_id(id) {
            let (temp, mut file) = create_unique_temp_file(&self.object_dir(ObjectKind::Tree))?;
            file.write_all(&bytes)
                .map_err(|error| io_error("write temporary file", temp.path(), error))?;
            batch.push(PendingBlob { temp, target, id });
        }
        Ok(id)
    }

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
        let _perf_fn = crate::perf::span("obj.read");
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
        let _perf_fn = crate::perf::span("obj.rehash_verify");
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
        if self.verify_object_cached_optional(kind, id)? {
            Ok(())
        } else {
            Err(Error::CorruptObject {
                path: self.object_path(kind, id),
                expected: id,
                actual: ObjectId::from_bytes([0; 32]),
            })
        }
    }

    /// Verify a batch of blobs with one verified-cache lock. Returns whether
    /// each object exists; a damaged object is still an error.
    pub(crate) fn verify_blobs_cached_optional(&self, ids: &[ObjectId]) -> Result<Vec<bool>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let expected = verified::lock(&self.root)?.fingerprints(&self.root, ObjectKind::Blob, ids);
        let dir = self.object_dir(ObjectKind::Blob);
        let checked = if ids.len() < 256 {
            let mut path = PathBuf::new();
            ids.iter()
                .zip(expected.iter())
                .map(|(id, slot)| self.check_blob(*id, *slot, &dir, &mut path))
                .collect()
        } else {
            let threads = std::thread::available_parallelism()
                .map(|count| count.get())
                .unwrap_or(1)
                .min(8)
                .min(ids.len());
            self.check_blobs_parallel(ids, &expected, &dir, threads)?
        };
        let mut results = Vec::with_capacity(ids.len());
        let mut record = Vec::new();
        for item in checked {
            let (exists, verified) = item?;
            if let Some(pair) = verified {
                record.push(pair);
            }
            results.push(exists);
        }
        if !record.is_empty() {
            let mut cache = verified::lock(&self.root)?;
            for (id, fingerprint) in record {
                cache.record(&self.root, ObjectKind::Blob, id, fingerprint);
            }
        }
        Ok(results)
    }

    fn check_blobs_parallel(
        &self,
        ids: &[ObjectId],
        expected: &[Option<FileFingerprint>],
        dir: &Path,
        threads: usize,
    ) -> Result<Vec<BlobCheck>> {
        let per_thread = ids.len().div_ceil(threads);
        let mut checked = Vec::with_capacity(ids.len());
        let mut panicked = false;
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads)
                .map(|thread| {
                    let start = thread * per_thread;
                    let end = (start + per_thread).min(ids.len());
                    let ids = &ids[start..end];
                    let expected = &expected[start..end];
                    let progress = crate::progress::current();
                    scope.spawn(move || {
                        let _counting = progress.install();
                        let mut path = PathBuf::new();
                        let mut local = Vec::with_capacity(ids.len());
                        for (id, slot) in ids.iter().zip(expected.iter()) {
                            local.push(self.check_blob(*id, *slot, dir, &mut path));
                        }
                        local
                    })
                })
                .collect();
            for handle in handles {
                match handle.join() {
                    Ok(local) => checked.extend(local),
                    Err(_) => panicked = true,
                }
            }
        });
        if panicked {
            return Err(Error::InvalidVaultLayout {
                path: self.root.clone(),
                reason: "blob verification thread failed",
            });
        }
        Ok(checked)
    }

    fn check_blob(
        &self,
        id: ObjectId,
        expected: Option<FileFingerprint>,
        dir: &Path,
        path: &mut PathBuf,
    ) -> BlobCheck {
        crate::progress::step();
        push_object_path(path, dir, id);
        let metadata = match fs::symlink_metadata(&*path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((false, None)),
            Err(error) => return Err(io_error("read", path, error)),
        };
        if !metadata.is_file() {
            return Err(Error::InvalidVaultLayout {
                path: path.clone(),
                reason: "object is not a regular file",
            });
        }
        let fingerprint = FileFingerprint::from_metadata(&metadata);
        if expected == Some(fingerprint) {
            return Ok((true, None));
        }
        self.verify_object(ObjectKind::Blob, id)?;
        Ok((true, Some((id, fingerprint))))
    }

    /// Like `verify_object_cached`, but returns `Ok(false)` when the object file
    /// is missing so callers can recapture it. A damaged file is still an error.
    pub(crate) fn verify_object_cached_optional(
        &self,
        kind: ObjectKind,
        id: ObjectId,
    ) -> Result<bool> {
        let path = self.object_path(kind, id);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(io_error("read", &path, error)),
        };
        if !metadata.is_file() {
            return Err(Error::InvalidVaultLayout {
                path,
                reason: "object is not a regular file",
            });
        }
        let fingerprint = FileFingerprint::from_metadata(&metadata);
        if verified::lock(&self.root)?.is_verified(&self.root, kind, id, fingerprint) {
            return Ok(true);
        }
        self.verify_object(kind, id)?;
        verified::lock(&self.root)?.record(&self.root, kind, id, fingerprint);
        Ok(true)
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
        let fingerprint = FileFingerprint::from_metadata(&metadata);
        verified::lock(&self.root)?.record(&self.root, kind, id, fingerprint);
        Ok(())
    }

    /// Drop the record of an object that was deleted from the vault.
    pub(crate) fn forget_verified_object(&self, kind: ObjectKind, id: ObjectId) -> Result<()> {
        verified::lock(&self.root)?.forget(&self.root, kind, id);
        Ok(())
    }

    /// Persist verified object fingerprints for this vault when they changed.
    ///
    /// Entries are not re-checked against the object files here: use compares
    /// the stored fingerprint with the file's, so a stale entry only costs a
    /// rehash.
    pub(crate) fn save_verified_cache(&self) -> Result<()> {
        self.flush_verified_cache(Instant::now(), true)
    }

    /// Persist the verified-object record when it changed and is due, or at
    /// once when `force`. The watcher calls this on its tick instead of writing
    /// after every save: the file is rewritten whole, and a record that is
    /// missing or old only costs a rehash. A failed write keeps the entries for
    /// the next attempt.
    pub(crate) fn flush_verified_cache(&self, now: Instant, force: bool) -> Result<()> {
        let Some(text) = verified::lock(&self.root)?.take_unsaved_if_due(&self.root, now, force)
        else {
            return Ok(());
        };
        write_atomic_path_unsynced(&self.root.join("VERIFIED"), &text).inspect_err(|_| {
            if let Ok(mut cache) = verified::lock(&self.root) {
                cache.mark_unsaved(&self.root);
            }
        })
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
        let _perf_fn = crate::perf::span("vault.lock_wait");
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

/// The fingerprints of an open source file and of its path, for comparing with
/// the one taken when it was opened.
fn current_fingerprints(source: &Path, file: &File) -> Result<(FileFingerprint, FileFingerprint)> {
    let after_fd = file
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
    Ok((after_fd, after_path))
}

/// Open a capture source without following symlinks. The third value is set
/// when the file is sparse, so the caller can decide what to do about it.
fn open_source_nofollow(source: &Path) -> Result<(File, FileFingerprint, Option<Sparse>)> {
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
            // Note a file whose holes would be saved as zeros. Leaves the
            // offset at the start, where the copy begins.
            let mut file = file;
            let sparse = sparse::inspect(&mut file, metadata.len(), source)?;
            return Ok((file, FileFingerprint::from_metadata(&metadata), sparse));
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
        Ok((file, FileFingerprint::from_metadata(&metadata), None))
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

/// Copy to the end, a block at a time, so that a very large file on a slow disk
/// still shows progress. Each block can still use the filesystem's fast copy.
fn copy_in_steps(source: &mut File, destination: &mut File) -> io::Result<()> {
    const BLOCK: u64 = 64 * 1024 * 1024;
    while io::copy(&mut Read::by_ref(source).take(BLOCK), destination)? > 0 {
        crate::progress::step();
    }
    Ok(())
}

fn copy_source_to_temp(source: &mut File, dir: &Path, source_path: &Path) -> Result<TempPath> {
    for _ in 0..MAX_TEMP_COLLISION_ATTEMPTS {
        let candidate = unique_temp_path(dir);
        match reflink_file_to_path(&*source, &candidate) {
            Ok(()) => {
                crate::perf::add("blob.reflink_ok", 1);
                return Ok(TempPath::created(candidate));
            }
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
                crate::perf::add("blob.reflink_fallback_copy", 1);
                source
                    .seek(SeekFrom::Start(0))
                    .map_err(|error| capture_source_error("seek", source_path, error))?;
                match platform::create_temp_file(&candidate) {
                    Ok(mut destination) => {
                        let temp = TempPath::created(candidate);
                        copy_in_steps(source, &mut destination)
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

/// With `skip_objects`, the directories of stored objects are secured but their
/// contents are not listed.
fn harden_vault_tree(root: &Path, skip_objects: Option<&Path>) -> Result<()> {
    harden_dir(root, SystemTime::now(), skip_objects)
}

fn harden_dir(dir: &Path, now: SystemTime, skip_objects: Option<&Path>) -> Result<()> {
    platform::set_private_dir(dir)
        .map_err(|error| io_error("secure vault directory", dir, error))?;
    let entries = fs::read_dir(dir).map_err(|error| io_error("read", dir, error))?;
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| io_error("read directory entry", dir, error))?;
        paths.push(entry.path());
    }
    let threads = std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
        .min(8)
        .min(paths.len());
    let outcomes = if threads > 1 && paths.len() >= 256 {
        harden_paths_parallel(&paths, now, threads)
    } else {
        paths.iter().map(|path| harden_path(path, now)).collect()
    };
    let mut directories = Vec::new();
    for outcome in outcomes {
        if let Some(directory) = outcome? {
            directories.push(directory);
        }
    }
    for directory in directories {
        if skip_objects.is_some_and(|objects| directory.parent() == Some(objects)) {
            platform::set_private_dir(&directory)
                .map_err(|error| io_error("secure vault directory", &directory, error))?;
        } else {
            harden_dir(&directory, now, skip_objects)?;
        }
    }
    Ok(())
}

/// Returns the path when the entry is a directory that must be walked.
fn harden_path(path: &Path, now: SystemTime) -> Result<Option<PathBuf>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_error("stat", path, error)),
    };
    if metadata.file_type().is_symlink() {
        return Err(Error::InvalidVaultLayout {
            path: path.to_path_buf(),
            reason: "vault layout contains a symlink",
        });
    }
    if metadata.is_dir() {
        return Ok(Some(path.to_path_buf()));
    }
    if metadata.is_file() {
        if is_stale_temp_file(path, &metadata, now) {
            match fs::remove_file(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(io_error("remove stale temporary file", path, error)),
            }
        } else {
            match platform::set_private_file_from_metadata(path, &metadata) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(io_error("secure vault file", path, error)),
            }
        }
        return Ok(None);
    }
    Err(Error::InvalidVaultLayout {
        path: path.to_path_buf(),
        reason: "vault layout contains an unsupported file type",
    })
}

fn harden_paths_parallel(
    paths: &[PathBuf],
    now: SystemTime,
    threads: usize,
) -> Vec<Result<Option<PathBuf>>> {
    let per_thread = paths.len().div_ceil(threads);
    let mut results = Vec::with_capacity(paths.len());
    let mut panicked = false;
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|thread| {
                let start = thread * per_thread;
                let end = (start + per_thread).min(paths.len());
                let slice = &paths[start..end];
                scope.spawn(move || {
                    slice
                        .iter()
                        .map(|path| harden_path(path, now))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for handle in handles {
            match handle.join() {
                Ok(local) => results.extend(local),
                Err(_) => panicked = true,
            }
        }
    });
    if panicked {
        results = paths.iter().map(|path| harden_path(path, now)).collect();
    }
    results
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

fn push_object_path(path: &mut PathBuf, dir: &Path, id: ObjectId) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    path.clear();
    path.push(dir);
    let mut hex = [0u8; ObjectId::HEX_LEN];
    for (index, byte) in id.as_bytes().iter().enumerate() {
        hex[index * 2] = HEX[(byte >> 4) as usize];
        hex[index * 2 + 1] = HEX[(byte & 0x0f) as usize];
    }
    if let Ok(text) = std::str::from_utf8(&hex) {
        path.push(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn blob_batch_dedupes_and_finishes() {
        let temp = tempdir().expect("temp dir");
        let vault = Vault::create(&temp.path().join("vault")).expect("vault");
        let source = temp.path().join("a");
        fs::write(&source, b"same").expect("write");
        let batch = BlobBatch::new();
        let first = vault
            .put_blob_from_file_deferred_batch(&source, Some(&batch))
            .expect("first");
        let second = vault
            .put_blob_from_file_deferred_batch(&source, Some(&batch))
            .expect("second");
        assert_eq!(first.id, second.id);
        assert_eq!(batch.lock().pending.len(), 1);
        batch.finish(&vault).expect("finish");
        assert!(vault.object_path(ObjectKind::Blob, first.id).is_file());
        assert_eq!(
            vault.read_object(ObjectKind::Blob, first.id).expect("read"),
            b"same"
        );
    }

    #[test]
    fn dropped_blob_batch_removes_temp_files() {
        let temp = tempdir().expect("temp dir");
        let vault = Vault::create(&temp.path().join("vault")).expect("vault");
        let source = temp.path().join("a");
        fs::write(&source, b"same").expect("write");
        let batch = BlobBatch::new();
        let captured = vault
            .put_blob_from_file_deferred_batch(&source, Some(&batch))
            .expect("capture");
        drop(batch);
        assert!(!vault.object_path(ObjectKind::Blob, captured.id).exists());
        let dir = vault.object_dir(ObjectKind::Blob);
        assert_eq!(
            fs::read_dir(&dir).expect("read dir").count(),
            0,
            "temporary blob files must be removed on drop"
        );
    }
}
