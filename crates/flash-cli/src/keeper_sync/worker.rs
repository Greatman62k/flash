//! One background worker with a one-slot newest-snapshot queue.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use flash_engine::{ObjectId, Vault};

use super::metadata::{endpoint, note_failure, note_success};

const RETRY_AFTER: Duration = Duration::from_secs(30);

#[derive(Default)]
struct QueueState {
    pending: Option<ObjectId>,
    closed: bool,
}

#[derive(Default)]
pub(super) struct LatestPending {
    state: Mutex<QueueState>,
    ready: Condvar,
}

impl LatestPending {
    pub(super) fn submit(&self, id: ObjectId) -> bool {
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

    pub(super) fn take(&self) -> Option<ObjectId> {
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

    pub(super) fn close(&self) {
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

    pub(super) fn start_with_policy(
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
    let endpoint = endpoint(vault_root)?.context("automatic keeper copies are not configured")?;
    let vault = Vault::open(vault_root)?;
    flash_keeper::Client::connect(&endpoint.socket, endpoint.keeper_uid, allow_same_user)?
        .push(&vault, snapshot, workspace)?;
    note_success(vault_root, snapshot, &endpoint.socket, endpoint.keeper_uid)
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixListener;
    use std::time::Instant;

    use super::super::metadata::{configure, read_record};
    use super::*;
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
        configure(&root, &socket, current_uid()).expect("configure keeper");

        let started = Instant::now();
        let mut pusher = Pusher::start_with_policy(&root, &workspace, true).expect("start pusher");
        pusher.submit(id);
        assert!(
            started.elapsed() < Duration::from_millis(250),
            "submit must not do the upload"
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(mut client) = Client::connect(&socket, current_uid(), true)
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
