//! What the keeper holds. Objects are verified before acceptance, and trees and
//! snapshots are recorded only when their referenced content is held. Retention
//! removes objects only after their snapshots expire.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use flash_engine::{EntryKind, ObjectId, ObjectKind, Tree, Vault, collect_garbage_keeping};
use tempfile::NamedTempFile;

/// Trees and snapshots are read into memory, so they are bounded.
const LARGEST_METADATA: u64 = 64 * 1024 * 1024;
/// A project path is kept in the log for good, so it is bounded.
const LONGEST_PROJECT: usize = 4096;
const DAY_SECONDS: u64 = 24 * 60 * 60;
const RECENT_SECONDS: u64 = 7 * DAY_SECONDS;
const HISTORY_SECONDS: u64 = 37 * DAY_SECONDS;

pub struct Store {
    vault: Vault,
    incoming: PathBuf,
    log: PathBuf,
    used: u64,
    quota: u64,
    reserved: Arc<AtomicU64>,
    last_pruned: u64,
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
        let mut store = Self {
            incoming,
            log,
            vault,
            used,
            quota,
            reserved: Arc::new(AtomicU64::new(0)),
            last_pruned: 0,
        };
        store.prune_at(unix_seconds()?, &[])?;
        Ok(store)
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
                bail!("the keeper quota would be exceeded; the upload was refused");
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
        self.record_inner(id, project, true)
    }

    pub(crate) fn record_from_client(
        &mut self,
        id: ObjectId,
        project: &[u8],
        allow_prune: bool,
    ) -> Result<()> {
        self.record_inner(id, project, allow_prune)
    }

    fn record_inner(&mut self, id: ObjectId, project: &[u8], allow_prune: bool) -> Result<()> {
        let received = unix_seconds()?;
        if allow_prune {
            self.prune_if_due_at(received, &[id])?;
        }
        self.record_at(id, project, received)
    }

    fn record_at(&mut self, id: ObjectId, project: &[u8], received: u64) -> Result<()> {
        self.require_root(id)?;
        if project.len() > LONGEST_PROJECT {
            bail!("the project path is too long");
        }
        let project = String::from_utf8_lossy(project)
            .escape_default()
            .to_string();
        let known = decode_log(&self.list()?)?
            .iter()
            .any(|entry| entry.id == id && entry.project == project);
        if known {
            return Ok(());
        }
        let line = format!("{id} {received} {project}\n");
        let len = line.len() as u64;
        if self.used.saturating_add(len) > self.quota {
            bail!("the keeper quota would be exceeded; the snapshot record was refused");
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

    pub(crate) fn prune_if_due(&mut self) -> Result<()> {
        self.prune_if_due_at(unix_seconds()?, &[])
    }

    fn prune_if_due_at(&mut self, now: u64, preserve: &[ObjectId]) -> Result<()> {
        if now.saturating_sub(self.last_pruned) >= DAY_SECONDS {
            self.prune_at(now, preserve)?;
        }
        Ok(())
    }

    fn prune_at(&mut self, now: u64, preserve: &[ObjectId]) -> Result<()> {
        let current = self.list()?;
        let entries = decode_log(&current)?;
        let keep = retained_entries(&entries, now);
        let retained = keep
            .iter()
            .map(|entry| format!("{} {} {}\n", entry.id, entry.received, entry.project))
            .collect::<String>();
        if retained.as_bytes() != current {
            self.replace_log(retained.as_bytes())?;
        }

        let mut ids: Vec<_> = keep.iter().map(|entry| entry.id).collect();
        ids.extend_from_slice(preserve);
        collect_garbage_keeping(&self.vault, 0, 0, &ids)
            .context("prune keeper objects not named by retained snapshots")?;
        self.used =
            size_of(&self.vault.root().join("objects"))?.saturating_add(retained.len() as u64);
        self.last_pruned = now;
        Ok(())
    }

    fn replace_log(&self, contents: &[u8]) -> Result<()> {
        let mut temp =
            NamedTempFile::new_in(self.vault.root()).context("create temporary keeper log")?;
        temp.write_all(contents).context("write keeper log")?;
        temp.as_file().sync_all().context("sync keeper log")?;
        temp.persist(&self.log).context("replace keeper log")?;
        File::open(self.vault.root())
            .and_then(|directory| directory.sync_all())
            .context("sync keeper store directory")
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

#[derive(Debug)]
struct LogEntry {
    id: ObjectId,
    received: u64,
    project: String,
}

fn decode_log(bytes: &[u8]) -> Result<Vec<LogEntry>> {
    let text = std::str::from_utf8(bytes).context("keeper snapshot log is not UTF-8")?;
    text.lines()
        .map(|line| {
            let mut fields = line.splitn(3, ' ');
            let id = fields
                .next()
                .context("keeper snapshot log has a missing id")?;
            let received = fields
                .next()
                .context("keeper snapshot log has a missing receive time")?
                .parse::<u64>()
                .context("keeper snapshot log has an invalid receive time")?;
            let project = fields
                .next()
                .context("keeper snapshot log has a missing project")?;
            Ok(LogEntry {
                id: ObjectId::from_hex(id).context("keeper snapshot log has an invalid id")?,
                received,
                project: project.to_owned(),
            })
        })
        .collect()
}

fn retained_entries(entries: &[LogEntry], now: u64) -> Vec<&LogEntry> {
    let mut keep = vec![false; entries.len()];
    let mut first_per_project_day: std::collections::HashMap<(String, u64), usize> =
        std::collections::HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        let age = now.saturating_sub(entry.received);
        if age < RECENT_SECONDS {
            keep[index] = true;
        } else if age < HISTORY_SECONDS {
            let key = (entry.project.clone(), entry.received / DAY_SECONDS);
            match first_per_project_day.get(&key).copied() {
                Some(previous) if entries[previous].received <= entry.received => {}
                _ => {
                    first_per_project_day.insert(key, index);
                }
            }
        }
    }
    for index in first_per_project_day.into_values() {
        keep[index] = true;
    }
    entries
        .iter()
        .zip(keep)
        .filter_map(|(entry, retained)| retained.then_some(entry))
        .collect()
}

fn unix_seconds() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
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

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
