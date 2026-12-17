use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use reflink_copy::reflink_or_copy;

use crate::error::{Error, Result};
use crate::platform;
use crate::types::{ObjectId, Snapshot};
use crate::vault::cache::FileFingerprint;
use crate::vault::fs::{
    TempPath, hash_file, io_error, rename_temp, unique_temp_path, write_atomic, write_atomic_path,
};
use crate::vault::snapshot::{decode_snapshot, encode_snapshot};
use crate::vault::tree::Tree;

const FORMAT_BODY: &str = "flash-vault\nversion=1\n";
const FORMAT_VERSION: u8 = 1;
const MAX_CAPTURE_ATTEMPTS: usize = 4;

/// The kind of object stored in the vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
    id: ObjectId,
}

impl Drop for SnapshotPin {
    fn drop(&mut self) {
        let _ = self.vault.unpin_snapshot(self.id);
    }
}

impl Vault {
    /// Create a vault or open an existing one at `root`.
    pub fn create(root: &Path) -> Result<Self> {
        platform::create_private_dir_all(root)
            .map_err(|error| io_error("create vault directory", root, error))?;
        let objects = root.join("objects");
        platform::create_private_dir_all(&objects)
            .map_err(|error| io_error("create objects directory", &objects, error))?;

        for kind in [ObjectKind::Blob, ObjectKind::Tree, ObjectKind::Snapshot] {
            let dir = objects.join(kind.directory());
            platform::create_private_dir_all(&dir)
                .map_err(|error| io_error("create object directory", &dir, error))?;
        }
        let pins = root.join("pins");
        platform::create_private_dir_all(&pins)
            .map_err(|error| io_error("create pins directory", &pins, error))?;
        platform::set_private_dir(root)
            .map_err(|error| io_error("secure vault directory", root, error))?;
        platform::set_private_dir(&objects)
            .map_err(|error| io_error("secure objects directory", &objects, error))?;

        for name in ["HEAD", "lock"] {
            let path = root.join(name);
            platform::open_private_file(&path)
                .map_err(|error| io_error("create vault file", &path, error))?;
        }

        let format_path = root.join("FORMAT");
        match fs::metadata(&format_path) {
            Ok(_) => validate_format(&format_path)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                write_atomic(root, "FORMAT", format_contents().as_bytes())?;
            }
            Err(error) => return Err(io_error("stat", &format_path, error)),
        }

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
            let before = fs::metadata(source)
                .map_err(|error| capture_source_error("stat", source, error))?;
            if !before.is_file() {
                return Err(Error::NotRegularFile {
                    path: source.to_path_buf(),
                });
            }
            let before = FileFingerprint::from_metadata(&before);
            let temp = TempPath::new(unique_temp_path(&self.object_dir(ObjectKind::Blob)));

            if let Err(error) = reflink_or_copy(source, temp.path()) {
                return Err(capture_source_error("copy", source, error));
            }
            platform::set_private_file(temp.path())
                .map_err(|error| io_error("secure temporary file", temp.path(), error))?;

            let id = hash_file(temp.path())?;

            // Stat after hashing so writes that happen while the copy is hashed
            // are still treated as an unstable capture.
            let after = match fs::metadata(source) {
                Ok(metadata) => FileFingerprint::from_metadata(&metadata),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    if attempt + 1 == MAX_CAPTURE_ATTEMPTS {
                        return Err(Error::UnstableFile {
                            path: source.to_path_buf(),
                        });
                    }
                    continue;
                }
                Err(error) => return Err(io_error("stat", source, error)),
            };

            if before != after {
                if attempt + 1 == MAX_CAPTURE_ATTEMPTS {
                    return Err(Error::UnstableFile {
                        path: source.to_path_buf(),
                    });
                }
                continue;
            }
            let target = self.object_path(ObjectKind::Blob, id);
            if self.object_exists(&target)? {
                self.verify_object(ObjectKind::Blob, id)?;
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
            self.verify_object(kind, id)?;
            return Ok(id);
        }

        let temp = TempPath::new(unique_temp_path(&self.object_dir(kind)));
        let mut file = platform::create_temp_file(temp.path())
            .map_err(|error| io_error("create temporary file", temp.path(), error))?;
        file.write_all(bytes)
            .map_err(|error| io_error("write temporary file", temp.path(), error))?;
        platform::sync_file(&file)
            .map_err(|error| io_error("sync temporary file", temp.path(), error))?;
        drop(file);
        rename_temp(temp, &target, &self.object_dir(kind))?;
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
        platform::create_private_dir_all(&pins)
            .map_err(|error| io_error("create pins directory", &pins, error))?;
        write_atomic_path(&pins.join(id.to_hex()), b"pin\n")?;
        Ok(SnapshotPin {
            vault: self.clone(),
            id,
        })
    }

    fn unpin_snapshot(&self, id: ObjectId) -> Result<()> {
        let _lock = self.lock()?;
        let path = self.root.join("pins").join(id.to_hex());
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_error("remove pin", &path, error)),
        }
    }

    /// Snapshot ids currently pinned against garbage collection.
    pub fn pinned_snapshots(&self) -> Result<std::collections::HashSet<ObjectId>> {
        let dir = self.root.join("pins");
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(std::collections::HashSet::new());
            }
            Err(error) => return Err(io_error("read", &dir, error)),
        };
        let mut ids = std::collections::HashSet::new();
        for entry in entries {
            let entry = entry.map_err(|error| io_error("read directory entry", &dir, error))?;
            let name = entry.file_name();
            if let Some(name) = name.to_str()
                && let Ok(id) = ObjectId::from_hex(name)
            {
                ids.insert(id);
            }
        }
        Ok(ids)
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
        match fs::metadata(path) {
            Ok(metadata) => Ok(metadata.is_file()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(io_error("stat", path, error)),
        }
    }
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
    if path.is_dir() {
        Ok(())
    } else {
        Err(Error::InvalidVaultLayout {
            path: path.to_path_buf(),
            reason: what,
        })
    }
}

fn require_file(path: &Path, what: &'static str) -> Result<()> {
    if path.is_file() {
        Ok(())
    } else {
        Err(Error::InvalidVaultLayout {
            path: path.to_path_buf(),
            reason: what,
        })
    }
}
