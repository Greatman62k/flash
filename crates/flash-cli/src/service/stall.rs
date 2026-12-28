//! Stop the service when it stops doing work.
//!
//! The heartbeat has its own thread, so on its own it would keep beating while
//! the main loop or a project watcher was stuck. That thread therefore checks
//! their step counts before each beat. When one has not moved for
//! [`STALL_LIMIT`], the service exits with an error: systemd and launchd start
//! it again, and until something does the missing heartbeat makes guarded Git
//! commands, agent hooks and `flash run` warn.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use flash_engine::progress::Progress;

/// How long one part may go without finishing a step. A step is one file, block
/// or directory, so this is far above what a large first snapshot needs.
pub(crate) const STALL_LIMIT: Duration = Duration::from_secs(10 * 60);
/// A longer gap between two checks means the whole process was not running
/// (suspended or stopped), so nothing can be said about any part of it.
const PAUSE_GAP: Duration = Duration::from_secs(60);

/// One thing that has to keep moving.
#[derive(Clone)]
pub(crate) struct Part {
    /// The project a watcher is on; `None` for the main loop.
    pub project: Option<PathBuf>,
    pub progress: Progress,
}

/// The parts to watch. The main loop keeps the list current.
#[derive(Clone, Default)]
pub(crate) struct Parts(Arc<Mutex<Vec<Part>>>);

impl Parts {
    pub(crate) fn replace(&self, parts: Vec<Part>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = parts;
    }

    pub(crate) fn current(&self) -> Vec<Part> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

struct Seen {
    progress: Progress,
    steps: u64,
    moved_at: Instant,
}

/// Remembers when each part last moved.
pub(crate) struct Monitor {
    limit: Duration,
    seen: Vec<Seen>,
    checked_at: Option<Instant>,
}

impl Monitor {
    pub(crate) fn new(limit: Duration) -> Self {
        Self {
            limit,
            seen: Vec::new(),
            checked_at: None,
        }
    }

    /// The first part that has not moved for the limit, if there is one.
    pub(crate) fn check(&mut self, parts: &[Part], now: Instant) -> Option<Part> {
        let paused = self
            .checked_at
            .is_some_and(|last| now.duration_since(last) >= PAUSE_GAP);
        self.checked_at = Some(now);
        let mut seen = Vec::with_capacity(parts.len());
        let mut stalled = None;
        for part in parts {
            let steps = part.progress.steps();
            let moved_at = self
                .seen
                .iter()
                .find(|old| old.progress.same_count(&part.progress))
                .filter(|old| !paused && old.steps == steps)
                .map_or(now, |old| old.moved_at);
            if stalled.is_none() && now.duration_since(moved_at) >= self.limit {
                stalled = Some(part.clone());
            }
            seen.push(Seen {
                progress: part.progress.clone(),
                steps,
                moved_at,
            });
        }
        self.seen = seen;
        stalled
    }
}

/// Beat while the main loop and every watcher keep working. A stuck one ends the
/// process, so that the service manager starts a working one.
pub(crate) fn spawn_heartbeat(home: PathBuf, parts: Parts, every: Duration) {
    thread::spawn(move || {
        let mut monitor = Monitor::new(STALL_LIMIT);
        loop {
            if let Some(stalled) = monitor.check(&parts.current(), Instant::now()) {
                stop_stalled(&home, &stalled);
            }
            if let Err(error) = crate::project::write_daemon_heartbeat(&home) {
                eprintln!("flash: daemon: {error}");
            }
            thread::sleep(every);
        }
    });
}

fn stop_stalled(home: &Path, stalled: &Part) {
    let what = match &stalled.project {
        Some(project) => format!("the watcher for {}", project.display()),
        None => "the main loop".to_string(),
    };
    let detail = format!(
        "{what} made no progress for {} minutes",
        STALL_LIMIT.as_secs() / 60
    );
    eprintln!("flash: daemon: {detail}; stopping so that the service can be restarted");
    // The one trace left under launchd, which discards the service's stderr.
    crate::events::record_best_effort(home, "service-stalled", stalled.project.as_deref(), &detail);
    std::process::exit(1);
}

#[cfg(test)]
mod tests {
    use std::fs;

    use flash_engine::{Vault, WatchConfig, WatcherHandle, progress};
    use tempfile::tempdir;

    use super::*;

    const LIMIT: Duration = Duration::from_secs(600);

    fn part(project: Option<&str>) -> Part {
        Part {
            project: project.map(PathBuf::from),
            progress: Progress::default(),
        }
    }

    fn step(part: &Part) {
        let _counting = part.progress.install();
        progress::step();
    }

    /// Check every few seconds, as the heartbeat thread does, up to `until`.
    fn run(
        monitor: &mut Monitor,
        parts: &[Part],
        start: Instant,
        until: Duration,
        mut each: impl FnMut(),
    ) -> Option<Part> {
        let mut after = Duration::ZERO;
        while after <= until {
            each();
            if let Some(stalled) = monitor.check(parts, start + after) {
                return Some(stalled);
            }
            after += Duration::from_secs(5);
        }
        None
    }

    #[test]
    fn parts_that_keep_moving_are_never_stalled() {
        let parts = [part(None), part(Some("/a"))];
        let stalled = run(
            &mut Monitor::new(LIMIT),
            &parts,
            Instant::now(),
            LIMIT * 3,
            || parts.iter().for_each(step),
        );
        assert!(stalled.is_none());
    }

    #[test]
    fn one_stuck_watcher_is_found_while_the_rest_move() {
        let parts = [part(None), part(Some("/stuck"))];
        let mut monitor = Monitor::new(LIMIT);
        let start = Instant::now();

        let early = run(
            &mut monitor,
            &parts,
            start,
            LIMIT - Duration::from_secs(5),
            || step(&parts[0]),
        );
        assert!(early.is_none(), "stalled before the limit");
        step(&parts[0]);
        let stalled = monitor.check(&parts, start + LIMIT).expect("stalled");

        assert_eq!(stalled.project, Some(PathBuf::from("/stuck")));
    }

    #[test]
    fn a_stuck_main_loop_is_found() {
        let parts = [part(None)];
        let stalled = run(
            &mut Monitor::new(LIMIT),
            &parts,
            Instant::now(),
            LIMIT,
            || {},
        );
        assert!(stalled.expect("stalled").project.is_none());
    }

    #[test]
    fn a_suspended_machine_is_not_a_stall() {
        let parts = [part(None)];
        let mut monitor = Monitor::new(LIMIT);
        let start = Instant::now();
        assert!(monitor.check(&parts, start).is_none());

        assert!(monitor.check(&parts, start + LIMIT * 2).is_none());
    }

    #[test]
    fn a_restarted_watcher_starts_its_own_clock() {
        let mut monitor = Monitor::new(LIMIT);
        let start = Instant::now();
        run(
            &mut monitor,
            &[part(Some("/a"))],
            start,
            LIMIT - Duration::from_secs(5),
            || {},
        );

        let replacement = [part(Some("/a"))];

        assert!(monitor.check(&replacement, start + LIMIT).is_none());
    }

    /// The real hang: a watcher that can never take the vault lock stays
    /// "running", but its steps stop.
    #[test]
    fn a_watcher_blocked_on_the_vault_lock_stops_counting() {
        let temp = tempdir().expect("temp dir");
        let workspace = temp.path().join("workspace");
        fs::create_dir_all(&workspace).expect("workspace");
        fs::write(workspace.join("file.txt"), b"one").expect("write");
        let vault = Vault::create(&temp.path().join("vault")).expect("vault");
        let lock = vault.lock().expect("lock");
        let watcher =
            WatcherHandle::start(&vault, &workspace, WatchConfig::default()).expect("watcher");

        thread::sleep(Duration::from_millis(500));
        let before = watcher.progress().steps();
        thread::sleep(Duration::from_millis(2500));
        assert!(watcher.is_running());
        assert_eq!(
            watcher.progress().steps(),
            before,
            "a blocked watcher moved"
        );

        drop(lock);
        // Its first check can be slow, so wait for the step instead of a set time.
        let freed = Instant::now();
        while watcher.progress().steps() <= before {
            assert!(
                freed.elapsed() < Duration::from_secs(60),
                "a freed watcher stayed still"
            );
            thread::sleep(Duration::from_millis(20));
        }
        watcher.stop();
    }
}
