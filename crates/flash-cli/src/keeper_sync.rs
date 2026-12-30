//! Background copies of project snapshots to a configured keeper.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use flash_engine::{ObjectId, Vault};
use flash_keeper::Client;

use crate::project;

const ENDPOINT_FILE: &str = "KEEPER";
const STATUS_FILE: &str = "KEEPER_STATUS";
const RETRY_AFTER: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CopyRecord {
    pub snapshot: Option<ObjectId>,
    pub copied_at_ms: Option<u64>,
    endpoint: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Health {
    pub configured: bool,
    pub config_error: Option<String>,
    pub record: CopyRecord,
    pub status_error: Option<String>,
    pub connection_error: Option<String>,
    pub behind: bool,
    pub redirected: bool,
}

pub(crate) fn configure(vault_root: &Path, socket: &Path) -> Result<()> {
    if !socket.is_absolute() {
        bail!(
            "keeper socket must be an absolute path: {}",
            socket.display()
        );
    }
    if socket.as_os_str().is_empty() {
        bail!("keeper socket path is empty");
    }
    let encoded = hex_encode(project::path_bytes(socket));
    let contents = format!("flash-keeper-v1\n{encoded}\n");
    project::write_private_atomic(&vault_root.join(ENDPOINT_FILE), contents.as_bytes())
        .context("save keeper connection for automatic copies")
}

pub(crate) fn endpoint(vault_root: &Path) -> Result<Option<PathBuf>> {
    let path = vault_root.join(ENDPOINT_FILE);
    let bytes = match read_private_control(&path, 32 * 1024) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    let text = std::str::from_utf8(&bytes).context("keeper connection is not UTF-8 metadata")?;
    let mut lines = text.lines();
    if lines.next() != Some("flash-keeper-v1") {
        bail!("keeper connection has an unsupported format");
    }
    let encoded = lines
        .next()
        .context("keeper connection has no socket path")?;
    if lines.next().is_some() {
        bail!("keeper connection has extra data");
    }
    let socket = PathBuf::from(path_from_bytes(&hex_decode(encoded)?));
    if !socket.is_absolute() || socket.as_os_str().is_empty() {
        bail!("keeper connection does not contain an absolute socket path");
    }
    Ok(Some(socket))
}

pub(crate) fn health(vault_root: &Path, newest: Option<ObjectId>) -> Health {
    let (socket, config_error) = match endpoint(vault_root) {
        Ok(socket) => (socket, None),
        Err(error) => (None, Some(format!("{error:#}"))),
    };
    let (record, status_error) = match read_record(vault_root) {
        Ok(record) => (record, None),
        Err(error) => (CopyRecord::default(), Some(format!("{error:#}"))),
    };
    let configured = socket.is_some();
    let connection_error = socket.as_ref().and_then(|socket| {
        Client::connect(socket, false)
            .err()
            .map(|error| format!("{error:#}"))
    });
    let behind = newest.is_some() && newest != record.snapshot;
    let redirected = socket.as_deref().is_some_and(|path| {
        record
            .endpoint
            .as_deref()
            .is_some_and(|last| last != hex_encode(project::path_bytes(path)))
    });
    Health {
        configured,
        config_error,
        record,
        status_error,
        connection_error,
        behind,
        redirected,
    }
}

fn read_record(vault_root: &Path) -> Result<CopyRecord> {
    let path = vault_root.join(STATUS_FILE);
    let bytes = match read_private_control(&path, 64 * 1024) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(CopyRecord::default());
        }
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).context("parse keeper copy status")?;
    let snapshot = value
        .get("snapshot")
        .and_then(serde_json::Value::as_str)
        .map(ObjectId::from_hex)
        .transpose()
        .context("read snapshot id in keeper copy status")?;
    let copied_at_ms = value
        .get("copied_at_ms")
        .and_then(serde_json::Value::as_u64);
    let endpoint = value
        .get("endpoint")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let error = value
        .get("error")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    Ok(CopyRecord {
        snapshot,
        copied_at_ms,
        endpoint,
        error,
    })
}

fn write_record(vault_root: &Path, record: &CopyRecord) -> Result<()> {
    let value = serde_json::json!({
        "version": 1,
        "snapshot": record.snapshot.map(|id| id.to_hex()),
        "copied_at_ms": record.copied_at_ms,
        "endpoint": record.endpoint,
        "error": record.error,
    });
    let bytes = serde_json::to_vec(&value).context("encode keeper copy status")?;
    project::write_private_atomic(&vault_root.join(STATUS_FILE), &bytes)
        .context("save keeper copy status")
}

pub(crate) fn note_success(vault_root: &Path, snapshot: ObjectId, socket: &Path) -> Result<()> {
    write_record(
        vault_root,
        &CopyRecord {
            snapshot: Some(snapshot),
            copied_at_ms: Some(current_ms()),
            endpoint: Some(hex_encode(project::path_bytes(socket))),
            error: None,
        },
    )
}

fn note_failure(vault_root: &Path, error: &str) {
    let mut record = match read_record(vault_root) {
        Ok(record) => record,
        Err(read_error) => CopyRecord {
            error: Some(format!("keeper status could not be read: {read_error:#}")),
            ..CopyRecord::default()
        },
    };
    record.error = Some(error.to_owned());
    let _ = write_record(vault_root, &record);
}

fn read_private_control(path: &Path, max_len: u64) -> std::io::Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() || metadata.len() > max_len {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "keeper metadata is not a regular file or is too large",
        ));
    }
    fs::read(path)
}

fn current_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn hex_encode(bytes: Vec<u8>) -> String {
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn hex_decode(text: &str) -> Result<Vec<u8>> {
    if text.len() % 2 != 0 {
        bail!("keeper socket path has invalid hexadecimal data");
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    let (pairs, _) = text.as_bytes().as_chunks::<2>();
    for pair in pairs {
        let pair = std::str::from_utf8(pair).context("keeper socket path has invalid encoding")?;
        out.push(
            u8::from_str_radix(pair, 16)
                .context("keeper socket path has invalid hexadecimal data")?,
        );
    }
    Ok(out)
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;

    std::ffi::OsString::from_vec(bytes.to_vec())
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> std::ffi::OsString {
    String::from_utf8_lossy(bytes).into_owned().into()
}

#[derive(Default)]
struct QueueState {
    pending: Option<ObjectId>,
    closed: bool,
}

#[derive(Default)]
struct LatestPending {
    state: Mutex<QueueState>,
    ready: Condvar,
}

impl LatestPending {
    fn submit(&self, id: ObjectId) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.closed {
            return false;
        }
        state.pending = Some(id);
        self.ready.notify_one();
        true
    }

    fn take(&self) -> Option<ObjectId> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if let Some(id) = state.pending.take() {
                return Some(id);
            }
            if state.closed {
                return None;
            }
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    fn after_failure(&self, retry: ObjectId, delay: Duration) -> Option<ObjectId> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.closed {
            return None;
        }
        if state.pending.is_some() {
            drop(state);
            return self.take();
        }
        let (mut state, _) = self
            .ready
            .wait_timeout(state, delay)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(id) = state.pending.take() {
            Some(id)
        } else if state.closed {
            None
        } else {
            Some(retry)
        }
    }

    fn close(&self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.closed = true;
        self.ready.notify_all();
    }
}

pub(crate) struct Pusher {
    queue: Arc<LatestPending>,
    last_submitted: Option<ObjectId>,
    workspace: PathBuf,
}

impl Pusher {
    pub(crate) fn start(vault_root: &Path, workspace: &Path) -> Result<Self> {
        Self::start_with_policy(vault_root, workspace, false)
    }

    fn start_with_policy(
        vault_root: &Path,
        workspace: &Path,
        allow_same_user: bool,
    ) -> Result<Self> {
        let queue = Arc::new(LatestPending::default());
        let worker_queue = Arc::clone(&queue);
        let vault_root = vault_root.to_path_buf();
        let worker_workspace = workspace.to_path_buf();
        thread::Builder::new()
            .name("flash-keeper-push".into())
            .spawn(move || push_worker(worker_queue, vault_root, worker_workspace, allow_same_user))
            .context("start keeper copy worker")?;
        Ok(Self {
            queue,
            last_submitted: None,
            workspace: workspace.to_path_buf(),
        })
    }

    pub(crate) fn watches(&self, workspace: &Path) -> bool {
        self.workspace == workspace
    }

    pub(crate) fn submit(&mut self, snapshot: ObjectId) {
        if self.last_submitted == Some(snapshot) {
            return;
        }
        if self.queue.submit(snapshot) {
            self.last_submitted = Some(snapshot);
        }
    }
}

impl Drop for Pusher {
    fn drop(&mut self) {
        self.queue.close();
    }
}

fn push_worker(
    queue: Arc<LatestPending>,
    vault_root: PathBuf,
    workspace: PathBuf,
    allow_same_user: bool,
) {
    while let Some(mut snapshot) = queue.take() {
        loop {
            match push_one(&vault_root, &workspace, snapshot, allow_same_user) {
                Ok(()) => break,
                Err(error) => {
                    let message = format!("{error:#}");
                    note_failure(&vault_root, &message);
                    eprintln!(
                        "flash: keeper copy failed for {}: {message}",
                        workspace.display()
                    );
                    let Some(newest) = queue.after_failure(snapshot, RETRY_AFTER) else {
                        return;
                    };
                    snapshot = newest;
                }
            }
        }
    }
}

fn push_one(
    vault_root: &Path,
    workspace: &Path,
    snapshot: ObjectId,
    allow_same_user: bool,
) -> Result<()> {
    let socket = endpoint(vault_root)?.context("automatic keeper copies are not configured")?;
    let vault = Vault::open(vault_root)?;
    flash_keeper::Client::connect(&socket, allow_same_user)?.push(&vault, snapshot, workspace)?;
    note_success(vault_root, snapshot, &socket)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::time::Instant;

    use flash_engine::{SnapshotKind, checkpoint};
    use flash_keeper::{Client, Store, serve};

    fn current_uid() -> u32 {
        nix::unistd::geteuid().as_raw()
    }

    #[test]
    fn pending_snapshot_is_replaced_by_the_newest() {
        let queue = LatestPending::default();
        let older = ObjectId::from_content(b"older snapshot");
        let newest = ObjectId::from_content(b"newest snapshot");
        assert!(queue.submit(older));
        assert!(queue.submit(newest));
        assert_eq!(queue.take(), Some(newest));
    }

    #[test]
    fn a_closed_queue_does_not_accept_more_snapshots() {
        let queue = LatestPending::default();
        queue.close();
        assert!(!queue.submit(ObjectId::from_content(b"closed")));
        assert_eq!(queue.take(), None);
    }

    #[test]
    fn keeper_endpoint_round_trips_non_utf8_socket_bytes() {
        use std::os::unix::ffi::OsStringExt;

        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path().join("vault");
        let socket = PathBuf::from(std::ffi::OsString::from_vec(
            b"/tmp/keeper-\xff.sock".to_vec(),
        ));
        configure(&root, &socket).expect("configure");
        assert_eq!(endpoint(&root).expect("endpoint"), Some(socket));
    }

    #[test]
    fn keeper_health_says_when_local_history_is_ahead() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        let first = ObjectId::from_content(b"copied");
        let newer = ObjectId::from_content(b"not copied yet");
        configure(root, Path::new("/run/keeper.sock")).expect("configure");
        write_record(
            root,
            &CopyRecord {
                snapshot: Some(first),
                copied_at_ms: Some(10),
                endpoint: Some(hex_encode(b"/run/old.sock".to_vec())),
                error: None,
            },
        )
        .expect("write status");
        let health = health(root, Some(newer));
        assert!(health.configured);
        assert!(health.behind);
        assert_eq!(health.record.snapshot, Some(first));
    }

    #[test]
    fn keeper_health_flags_a_redirected_endpoint() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path();
        let id = ObjectId::from_content(b"copied");
        configure(root, Path::new("/run/new.sock")).expect("configure");
        write_record(
            root,
            &CopyRecord {
                snapshot: Some(id),
                copied_at_ms: Some(10),
                endpoint: Some(hex_encode(b"/run/old.sock".to_vec())),
                error: None,
            },
        )
        .expect("write status");
        assert!(health(root, Some(id)).redirected);
    }

    #[test]
    fn daemon_pusher_copies_a_snapshot_on_its_worker_thread() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path().join("vault");
        let workspace = temp.path().join("project");
        std::fs::create_dir_all(&workspace).expect("create project");
        std::fs::write(workspace.join("file.txt"), b"first").expect("write project file");
        let vault = Vault::create(&root).expect("create vault");
        let id =
            checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("save snapshot");
        let socket = temp.path().join("keeper.sock");
        let listener = UnixListener::bind(&socket).expect("bind keeper socket");
        let store = Store::open(&temp.path().join("keeper-store"), 1 << 20).expect("open keeper");
        thread::spawn(move || serve(&listener, store, current_uid()));
        configure(&root, &socket).expect("configure keeper");

        let started = Instant::now();
        let mut pusher = Pusher::start_with_policy(&root, &workspace, true).expect("start pusher");
        pusher.submit(id);
        assert!(
            started.elapsed() < Duration::from_millis(250),
            "submit must not do the upload"
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(mut client) = Client::connect(&socket, true)
                && client.list().is_ok_and(|list| list.contains(&id.to_hex()))
                && read_record(&root).is_ok_and(|record| record.snapshot == Some(id))
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "daemon worker did not copy the snapshot"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
}
