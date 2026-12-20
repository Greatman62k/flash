//! Notices about guarded commands that ran while protection was off.
//!
//! The first run in a project is announced at once. Runs in the next
//! [`RUN_NOTICE_WINDOW`] are counted and reported together, so a long
//! deliberate `flash off` is not one notification per command.

use std::time::{Duration, Instant};

use super::Alerts;
use crate::events::Event;

/// After announcing an unprotected run in a project, later runs in it are
/// counted for this long and reported together.
pub(super) const RUN_NOTICE_WINDOW: Duration = Duration::from_secs(60);

/// Unprotected runs in one project since its last notice.
pub(super) struct RunNotice {
    pub(super) at: Instant,
    pub(super) held_back: u32,
}

impl Alerts {
    /// The first run after a quiet window is announced at once; runs inside
    /// the window are only counted.
    pub(super) fn unprotected_run(&mut self, event: &Event, now: Instant, note: &str) {
        let mut carried = 0;
        if let Some(notice) = self.run_notices.get_mut(&event.project) {
            if now.duration_since(notice.at) < RUN_NOTICE_WINDOW {
                notice.held_back = notice.held_back.saturating_add(1);
                return;
            }
            // The window ended before a pass reported its count.
            carried = notice.held_back;
        }
        self.run_notices.insert(
            event.project.clone(),
            RunNotice {
                at: now,
                held_back: 0,
            },
        );
        if carried > 0 {
            self.more_runs(&event.project, carried);
        }
        (self.sink)(
            "Flash: a command ran with protection off",
            &format!("{}: {}{note}", event.project, event.detail),
        );
    }

    /// Say how many runs the window held back once it has passed, and forget
    /// projects that have been quiet since.
    pub(super) fn report_held_back_runs(&mut self, now: Instant) {
        let mut reports = Vec::new();
        for (project, notice) in &mut self.run_notices {
            if notice.held_back > 0 && now.duration_since(notice.at) >= RUN_NOTICE_WINDOW {
                reports.push((project.clone(), notice.held_back));
                notice.held_back = 0;
                notice.at = now;
            }
        }
        self.run_notices
            .retain(|_, notice| now.duration_since(notice.at) < RUN_NOTICE_WINDOW);
        for (project, count) in reports {
            self.more_runs(&project, count);
        }
    }

    fn more_runs(&mut self, project: &str, count: u32) {
        (self.sink)(
            "Flash: more commands ran with protection off",
            &format!("{project}: {count} more since the last notice"),
        );
    }
}
