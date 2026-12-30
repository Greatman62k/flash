//! What the keeper holds. Objects are only ever added, so nothing here removes
//! one. A tree is accepted only when what it names is already held, and a snapshot
//! is recorded only when its tree is held.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use flash_engine::{EntryKind, ObjectId, ObjectKind, Tree, Vault};
use tempfile::NamedTempFile;

/// Trees and snapshots are read into memory, so they are bounded.
const LARGEST_METADATA: u64 = 64 * 1024 * 1024;
/// A project path is kept in the log for good, so it is bounded.
const LONGEST_PROJECT: usize = 4096;

pub struct Store {
    vault: Vault,
    incoming: PathBuf,
    log: PathBuf,
    used: u64,
    quota: u64,
    reserved: Arc<AtomicU64>,
}

pub(crate) struct PendingUpload {
    kind: ObjectKind,
    id: ObjectId,
    len: u64,
    temp: NamedTempFile,
    _reservation: UploadReservation,
}

impl PendingUpload {
    pub(crate) fn file_mut(&mut self) -> &mut File {
        self.temp.as_file_mut()
    }
}

struct UploadReservation {
    bytes: u64,
    reserved: Arc<AtomicU64>,
}

impl Drop for UploadReservation {
    fn drop(&mut self) {
        self.reserved.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

impl Store {
    pub fn open(root: &Path, quota: u64) -> Result<Self> {
        let vault = Vault::create(root).context("open keeper store")?;
        let log = root.join("snapshots.log");
        let logged = fs::metadata(&log).map_or(0, |found| found.len());
        let used = size_of(&root.join("objects"))?.saturating_add(logged);
        let incoming = root.join("incoming");
        fs::create_dir_all(&incoming).context("create keeper upload directory")?;
        fs::set_permissions(&incoming, fs::Permissions::from_mode(0o700))
            .context("protect keeper upload directory")?;
        Ok(Self {
            incoming,
            log,
            vault,
            used,
            quota,
            reserved: Arc::new(AtomicU64::new(0)),
        })
    }

    pub fn has(&self, kind: ObjectKind, id: ObjectId) -> bool {
        self.vault.object_path(kind, id).is_file()
    }

    pub fn object(&self, kind: ObjectKind, id: ObjectId) -> Result<(File, u64)> {
        let file = File::open(self.vault.object_path(kind, id))
            .with_context(|| format!("the keeper does not hold {id}"))?;
        let len = file.metadata()?.len();
        Ok((file, len))
    }

    /// Reserve quota and a private per-upload file before reading network data.
    pub(crate) fn begin_upload(
        &self,
        kind: ObjectKind,
        id: ObjectId,
        len: u64,
    ) -> Result<PendingUpload> {
        if kind != ObjectKind::Blob && len > LARGEST_METADATA {
            bail!("a {len}-byte tree or snapshot is too large");
        }
        self.reserve(len)?;
        let reservation = UploadReservation {
            bytes: len,
            reserved: Arc::clone(&self.reserved),
        };
        let temp = NamedTempFile::new_in(&self.incoming)
            .context("create private temporary file for keeper upload")?;
        Ok(PendingUpload {
            kind,
            id,
            len,
            temp,
            _reservation: reservation,
        })
    }

    /// Verify and store an upload after its network body has been received.
    pub(crate) fn finish_upload(&mut self, upload: PendingUpload) -> Result<()> {
        let found = upload.temp.as_file().metadata()?.len();
        if found != upload.len {
            bail!("the upload has {found} bytes; expected {}", upload.len);
        }
        if !self.has(upload.kind, upload.id) {
            self.file_away(upload.kind, upload.id, upload.temp.path())?;
            self.used = self.used.saturating_add(upload.len);
        }
        Ok(())
    }

    fn reserve(&self, len: u64) -> Result<()> {
        let mut reserved = self.reserved.load(Ordering::Acquire);
        loop {
            let total = self
                .used
                .checked_add(reserved)
                .and_then(|current| current.checked_add(len))
                .context("keeper quota accounting overflow")?;
            if total > self.quota {
                bail!("the keeper is full; nothing old was removed");
            }
            let next = reserved
                .checked_add(len)
                .context("keeper upload reservation overflow")?;
            match self.reserved.compare_exchange_weak(
                reserved,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Ok(()),
                Err(actual) => reserved = actual,
            }
        }
    }

    fn file_away(&self, kind: ObjectKind, id: ObjectId, source: &Path) -> Result<()> {
        if kind == ObjectKind::Blob {
            if self.vault.put_blob_from_file(source)? != id {
                bail!("content does not match its name");
            }
            return Ok(());
        }
        let bytes = fs::read(source).context("read keeper upload")?;
        if ObjectId::from_content(&bytes) != id {
            bail!("content does not match its name");
        }
        // Checked before storing, so a held tree is complete all the way down.
        if kind == ObjectKind::Tree {
            self.require_entries(&bytes)?;
        }
        self.vault.put_bytes(kind, &bytes)?;
        Ok(())
    }

    fn require_entries(&self, tree: &[u8]) -> Result<()> {
        for entry in Tree::decode(tree)?.entries() {
            let kind = match entry.kind() {
                EntryKind::Directory => ObjectKind::Tree,
                _ => ObjectKind::Blob,
            };
            if !self.has(kind, entry.id()) {
                bail!("a tree names content the keeper does not hold");
            }
        }
        Ok(())
    }

    fn require_root(&self, snapshot: ObjectId) -> Result<()> {
        let root = self.vault.read_snapshot(snapshot)?.root;
        if !self.has(ObjectKind::Tree, root) {
            bail!("a snapshot names a tree the keeper does not hold");
        }
        Ok(())
    }

    /// Note a complete snapshot, with the keeper's own clock.
    pub fn record(&mut self, id: ObjectId, project: &[u8]) -> Result<()> {
        self.require_root(id)?;
        if project.len() > LONGEST_PROJECT {
            bail!("the project path is too long");
        }
        let received = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let project = String::from_utf8_lossy(project)
            .escape_default()
            .to_string();
        let lines = self.list()?;
        let known = String::from_utf8_lossy(&lines).lines().any(|line| {
            let mut fields = line.splitn(3, ' ');
            fields.next() == Some(id.to_hex().as_str()) && fields.nth(1) == Some(project.as_str())
        });
        if known {
            return Ok(());
        }
        let line = format!("{id} {received} {project}\n");
        let len = line.len() as u64;
        if self.used.saturating_add(len) > self.quota {
            bail!("the keeper is full; nothing old was removed");
        }
        let mut log = OpenOptions::new()
            .append(true)
            .create(true)
            .open(&self.log)?;
        log.write_all(line.as_bytes())?;
        log.sync_all()?;
        self.used += len;
        Ok(())
    }

    /// One line per recorded snapshot: id, Unix seconds received, project.
    pub fn list(&self) -> Result<Vec<u8>> {
        match fs::read(&self.log) {
            Ok(lines) => Ok(lines),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error).context("read snapshot log"),
        }
    }
}

fn size_of(dir: &Path) -> Result<u64> {
    let mut total = 0;
    for entry in fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))? {
        let entry = entry?;
        let metadata = entry.metadata()?;
        total += if metadata.is_dir() {
            size_of(&entry.path())?
        } else {
            metadata.len()
        };
    }
    Ok(total)
}
