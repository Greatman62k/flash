use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use reflink_copy::reflink_or_copy;

use crate::error::{Error, Result};
use crate::platform;
use crate::types::ObjectId;
use crate::vault::tree::Tree;

const FORMAT_BODY: &str = "flash-vault\nversion=1\n";
const FORMAT_VERSION: u8 = 1;
const MAX_CAPTURE_ATTEMPTS: usize = 4;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

/// The kind of object stored in the vault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    Blob,
    Tree,
    Snapshot,
}

impl ObjectKind {
    fn directory(self) -> &'static str {
        match self {
            Self::Blob => "blob",
            Self::Tree => "tree",
            Self::Snapshot => "snap",
        }
    }
}

/// A project vault rooted outside the workspace.
#[derive(Debug)]
pub struct Vault {
    root: PathBuf,
    objects: PathBuf,
}

/// An exclusive project lock held until this value is dropped.
pub struct VaultLock {
    _file: File,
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
        for attempt in 0..MAX_CAPTURE_ATTEMPTS {
            let before = fs::metadata(source).map_err(|error| io_error("stat", source, error))?;
            if !before.is_file() {
                return Err(Error::NotRegularFile {
                    path: source.to_path_buf(),
                });
            }
            let before = FileFingerprint::from_metadata(&before);
            let temp = TempPath::new(unique_temp_path(&self.object_dir(ObjectKind::Blob)));

            if let Err(error) = reflink_or_copy(source, temp.path()) {
                return Err(io_error("copy", source, error));
            }
            platform::set_private_file(temp.path())
                .map_err(|error| io_error("secure temporary file", temp.path(), error))?;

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

            let id = hash_file(temp.path())?;
            let target = self.object_path(ObjectKind::Blob, id);
            if self.object_exists(&target)? {
                self.verify_object(ObjectKind::Blob, id)?;
                return Ok(id);
            }

            let file = File::open(temp.path())
                .map_err(|error| io_error("open temporary file", temp.path(), error))?;
            platform::sync_file(&file)
                .map_err(|error| io_error("sync temporary file", temp.path(), error))?;
            drop(file);
            rename_temp(temp, &target, &self.object_dir(ObjectKind::Blob))?;
            return Ok(id);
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

fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let target = dir.join(name);
    let temp = TempPath::new(unique_temp_path(dir));
    let mut file = platform::create_temp_file(temp.path())
        .map_err(|error| io_error("create temporary file", temp.path(), error))?;
    file.write_all(bytes)
        .map_err(|error| io_error("write temporary file", temp.path(), error))?;
    platform::sync_file(&file)
        .map_err(|error| io_error("sync temporary file", temp.path(), error))?;
    drop(file);
    rename_temp(temp, &target, dir)
}

fn rename_temp(mut temp: TempPath, target: &Path, parent: &Path) -> Result<()> {
    fs::rename(temp.path(), target).map_err(|error| io_error("rename", target, error))?;
    temp.disarm();
    platform::sync_dir(parent).map_err(|error| io_error("sync directory", parent, error))
}

fn hash_file(path: &Path) -> Result<ObjectId> {
    let mut file = File::open(path).map_err(|error| io_error("open", path, error))?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| io_error("read", path, error))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(ObjectId::from_bytes(*hasher.finalize().as_bytes()))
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

fn io_error(action: &'static str, path: &Path, source: io::Error) -> Error {
    Error::Io {
        action,
        path: path.to_path_buf(),
        source,
    }
}

fn unique_temp_path(dir: &Path) -> PathBuf {
    let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".tmp-{}-{sequence}", std::process::id()))
}

struct TempPath {
    path: PathBuf,
    remove_on_drop: bool,
}

impl TempPath {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            remove_on_drop: true,
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn disarm(&mut self) {
        self.remove_on_drop = false;
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        if self.remove_on_drop {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileFingerprint {
    len: u64,
    #[cfg(unix)]
    mtime: i64,
    #[cfg(unix)]
    mtime_nsec: i64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(not(unix))]
    modified: Option<std::time::SystemTime>,
}

impl FileFingerprint {
    fn from_metadata(metadata: &fs::Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;

            Self {
                len: metadata.len(),
                mtime: metadata.mtime(),
                mtime_nsec: metadata.mtime_nsec(),
                ctime: metadata.ctime(),
                ctime_nsec: metadata.ctime_nsec(),
                inode: metadata.ino(),
            }
        }
        #[cfg(not(unix))]
        {
            Self {
                len: metadata.len(),
                modified: metadata.modified().ok(),
            }
        }
    }
}
