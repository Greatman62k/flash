//! The second step of the first snapshot, run by the background service.
//!
//! `flash on` saves the source, marks the vault with `BACKFILL` and returns.
//! The service copies the folders that were left out and removes the mark. The
//! mark survives a restart, and holds the last error while there is one.

use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use flash_engine::Vault;

use crate::progress_line::grouped;
use crate::project;

const MARK: &str = "BACKFILL";
/// "copied total" for the copy now running. Apart from the mark, so that a
/// late report cannot bring a cleared mark back.
const COUNT: &str = "BACKFILL_COUNT";
const MAX_RETRY_SECS: u64 = 60;

/// Said after `flash on` while the second step is still to finish.
pub(crate) const COPYING_NOTE: &str = "flash: source saved; still copying dependencies and build output in the background. \
Until it finishes, deleting or overwriting them outside a guarded command cannot be undone. Run `flash status` to check.";

/// Record that this vault's skipped folders are still to be copied.
pub(crate) fn mark(vault_root: &Path) -> Result<()> {
    remove(&vault_root.join(COUNT))?;
    // Synced: losing it would leave a partial snapshot with nothing to say so.
    project::write_private_atomic(&vault_root.join(MARK), b"")
}

/// Record that a full snapshot exists, or is being saved another way.
pub(crate) fn clear(vault_root: &Path) -> Result<()> {
    remove(&vault_root.join(COUNT))?;
    remove(&vault_root.join(MARK))
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).with_context(|| format!("remove {}", path.display())),
    }
}

pub(crate) fn is_pending(vault_root: &Path) -> bool {
    vault_root.join(MARK).is_file()
}

/// The `flash status` warning, while the second step is unfinished.
pub(crate) fn warning(vault_root: &Path, daemon_running: bool) -> Option<String> {
    // Switched off: status already says nothing is being saved.
    if project::is_disabled(vault_root) {
        return None;
    }
    let error = fs::read_to_string(vault_root.join(MARK)).ok()?;
    let mut text = "dependencies and build output are not saved yet".to_string();
    if !daemon_running {
        text.push_str(
            ": the background service is not running; run `flash checkpoint` to save them now",
        );
    } else if error.is_empty() {
        text.push_str(": still copying in the background");
        if let Some((copied, total)) = count(vault_root) {
            text.push_str(&format!(
                " ({} of {} files)",
                grouped(copied),
                grouped(total)
            ));
        }
    } else {
        text.push_str(&format!(
            ": the last attempt failed, and it will be retried: {error}"
        ));
    }
    Some(text)
}

fn count(vault_root: &Path) -> Option<(u64, u64)> {
    let text = fs::read_to_string(vault_root.join(COUNT)).ok()?;
    let (copied, total) = text.split_once(' ')?;
    Some((copied.parse().ok()?, total.trim().parse().ok()?))
}

/// The copies the service has running.
#[derive(Default)]
pub(crate) struct Backfills {
    running: HashMap<PathBuf, Receiver<Result<(), String>>>,
    failed: HashMap<PathBuf, (u32, Instant)>,
}

impl Backfills {
    /// Collect a finished copy and start one that is due. Returns whether one
    /// is running, so that cleanup can wait for it. Cleanup does not wait
    /// between failed attempts: it may be what makes the next one succeed.
    pub(crate) fn tick(&mut self, vault_root: &Path, workspace: &Path, now: Instant) -> bool {
        self.collect(vault_root, now);
        if !is_pending(vault_root) {
            self.failed.remove(vault_root);
        } else if !self.is_waiting(vault_root, now) && !self.running.contains_key(vault_root) {
            self.start(vault_root, workspace);
        }
        self.running.contains_key(vault_root)
    }

    fn is_waiting(&self, vault_root: &Path, now: Instant) -> bool {
        self.failed
            .get(vault_root)
            .is_some_and(|(_, retry_at)| now < *retry_at)
    }

    fn start(&mut self, vault_root: &Path, workspace: &Path) {
        let (tx, rx) = mpsc::channel();
        let root = vault_root.to_path_buf();
        let workspace = workspace.to_path_buf();
        thread::spawn(move || {
            let _ = tx.send(copy(&root, &workspace).map_err(|error| format!("{error:#}")));
        });
        self.running.insert(vault_root.to_path_buf(), rx);
    }

    fn collect(&mut self, vault_root: &Path, now: Instant) {
        let outcome = match self.running.get(vault_root).map(Receiver::try_recv) {
            None | Some(Err(TryRecvError::Empty)) => return,
            Some(Ok(outcome)) => outcome,
            Some(Err(TryRecvError::Disconnected)) => Err("the copy stopped".to_string()),
        };
        self.running.remove(vault_root);
        let Err(error) = outcome else {
            self.failed.remove(vault_root);
            return;
        };
        eprintln!(
            "flash: daemon: background copy for {} failed: {error}",
            vault_root.display()
        );
        let attempts = self
            .failed
            .get(vault_root)
            .map_or(1, |(count, _)| count + 1);
        let delay = Duration::from_secs((1 << attempts.min(6)).min(MAX_RETRY_SECS));
        self.failed
            .insert(vault_root.to_path_buf(), (attempts, now + delay));
        // Only while still wanted: `flash checkpoint` may have cleared it.
        if is_pending(vault_root) {
            let _ = project::write_private_atomic(&vault_root.join(MARK), error.as_bytes());
        }
    }
}

/// Copy until done, or until the mark goes or the project is switched off.
fn copy(vault_root: &Path, workspace: &Path) -> Result<()> {
    let vault = Vault::open(vault_root)?;
    let wanted = || is_pending(vault_root) && !project::is_disabled(vault_root);
    // A mark that cannot be removed only means one more, quick, copy.
    let finished = || {
        let _ = clear(vault_root);
    };
    // Only for `flash status`, so a failed write is not a failed copy.
    let copied = |done: usize, total: usize| {
        let text = format!("{done} {total}");
        let _ = project::write_private_unsynced(&vault_root.join(COUNT), text.as_bytes());
    };
    flash_engine::backfill::backfill(&vault, workspace, &wanted, &copied, &finished)?;
    Ok(())
}
