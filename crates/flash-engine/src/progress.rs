//! Proof that long work is still moving.
//!
//! The background service stops beating when its main loop or a project watcher
//! stops finishing steps, so a step is counted after each small piece of work: a
//! file, a block of a large file, a directory or a loop turn. A thread counts
//! only while a [`Progress`] is installed on it. Elsewhere [`step`] does nothing.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

thread_local! {
    static CURRENT: RefCell<Option<Progress>> = const { RefCell::new(None) };
}

/// A count of finished steps, and of the files a save has to copy. Clones share
/// the counts.
#[derive(Debug, Clone, Default)]
pub struct Progress(Arc<Counts>);

#[derive(Debug, Default)]
struct Counts {
    steps: AtomicU64,
    copied: AtomicU64,
    to_copy: AtomicU64,
}

impl Progress {
    /// Steps finished so far.
    pub fn steps(&self) -> u64 {
        self.0.steps.load(Ordering::Relaxed)
    }

    /// Files copied, and files to copy, in the save now running. Both are zero
    /// until it knows what has changed.
    pub fn files(&self) -> (u64, u64) {
        let copied = self.0.copied.load(Ordering::Relaxed);
        (copied, self.0.to_copy.load(Ordering::Relaxed))
    }

    /// Whether both handles share one count.
    pub fn same_count(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Count this thread's steps here until the guard is dropped.
    pub fn install(&self) -> Installed {
        Installed(CURRENT.replace(Some(self.clone())))
    }
}

/// Puts the thread's earlier count back when dropped.
pub struct Installed(Option<Progress>);

impl Drop for Installed {
    fn drop(&mut self) {
        CURRENT.set(self.0.take());
    }
}

/// Count one finished step on this thread.
pub fn step() {
    with_installed(|counts| {
        counts.steps.fetch_add(1, Ordering::Relaxed);
    });
}

/// Start counting a copy of `files` files.
pub(crate) fn expect_files(files: usize) {
    with_installed(|counts| {
        counts.copied.store(0, Ordering::Relaxed);
        counts.to_copy.store(files as u64, Ordering::Relaxed);
    });
}

/// Count one file of the copy as dealt with.
pub(crate) fn file_done() {
    with_installed(|counts| {
        counts.copied.fetch_add(1, Ordering::Relaxed);
    });
}

fn with_installed(change: impl FnOnce(&Counts)) {
    CURRENT.with_borrow(|current| {
        if let Some(progress) = current {
            change(&progress.0);
        }
    });
}

/// This thread's count, to hand to worker threads it starts.
pub(crate) fn current() -> Progress {
    CURRENT.with_borrow(|current| current.clone().unwrap_or_default())
}
