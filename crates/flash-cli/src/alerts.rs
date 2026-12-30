//! What the daemon tells the user, outside the agent's channel.
//!
//! Each pass looks for the ways protection gets switched off or quietly
//! undermined and raises one notification per change, not one per pass:
//!
//! - a project's `DISABLED` or `ALLOW_ONCE` marker appears;
//! - a project's vault is deleted or the project is no longer enrolled;
//! - the Git wrapper or `real-git` is missing from the home, or the wrapper no
//!   longer leads to this Flash binary, or was swapped and put back between two
//!   passes, or the system wrapper once seen is gone or redirected;
//! - a shell file loses the managed hook block;
//! - an agent's hook is removed or turned off;
//! - the home registration is missing, unreadable or names another home;
//! - `events.log` records `off`, `allow-once`, `allow-once-used`,
//!   `unprotected-run` or `home-mismatch`.
//!
//! The command-line tools write their event before they touch a marker. A
//! marker that no event explains was written by hand, and the alert says so.
//!
//! A guarded command that runs while a marker is set writes `unprotected-run`
//! itself, so a marker that is set and cleared between two passes (touch, run,
//! rm) is still reported. While protection stays off the daemon says so for the
//! first run, then once per window with a count, not once per command.
//!
//! The daemon saves how far it has read `events.log` (`events.seen`) after each
//! pass. When it starts it announces what was recorded since, so stopping the
//! daemon first does not hide a run from the user: the first few are announced
//! and the rest counted. `flash setup` saves the log's length as the starting
//! position, so the first start announces what came after setup and not an old
//! log. A missing or unreadable position is a first start only if no daemon has
//! run in this home; otherwise it is treated as lost: the daemon says so and
//! checks the whole log, because skipping the gap is what deleting the file
//! would be for.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::events::{self, Event};
use crate::notify;
use crate::project::{self, EnrolledProject};
use crate::trust;

mod agents;
mod hooks;
mod runs;
mod wrapper;

/// How long an event stays available to explain a marker.
const EXPLAIN_FOR: Duration = Duration::from_secs(30);

/// When the daemon starts and finds events it missed, this many are announced
/// one by one; the rest are counted.
const MISSED_LIMIT: usize = 5;

/// Added to what is announced from a log the daemon was not running to watch.
const MISSED_NOTE: &str = " (recorded while the Flash service was not running)";

/// Said when the wrapper exists but no longer leads to this Flash binary.
const REDIRECTED_TITLE: &str = "Flash Git wrapper was redirected";

/// Said when the saved position is gone but a daemon has run before.
const LOST_TITLE: &str = "Flash lost its place in the event log";
const LOST_BODY: &str = "events.seen was missing or unreadable, so the whole of events.log was checked; older events may be announced again";

type Sink = Box<dyn FnMut(&str, &str)>;

/// Alert state kept by the daemon between passes.
pub struct Alerts {
    sink: Sink,
    started: bool,
    offset: u64,
    /// Conditions that are true now and already announced.
    active: HashSet<String>,
    /// Markers an event in `events.log` already announced.
    explained: HashMap<String, Instant>,
    /// Vault and workspace of every project seen enrolled.
    known: HashMap<PathBuf, PathBuf>,
    /// Last notice about unprotected runs, by project.
    run_notices: HashMap<String, runs::RunNotice>,
    /// The next read follows a restart: what it finds was missed.
    missed: bool,
    /// A daemon had run in this home before this one started.
    ran_before: bool,
    /// The saved position was gone although a daemon had run: say so.
    lost: bool,
    /// The position last written to `events.seen`.
    saved: Option<u64>,
    save_warned: bool,
    /// Where the optional system Git wrapper would be, if it is watched.
    system_dir: Option<PathBuf>,
    /// How each watched wrapper looked on the last pass it looked right.
    identities: HashMap<&'static str, wrapper::Identity>,
    /// The shell files watched for the hook `flash setup` writes.
    hooks: hooks::ShellHooks,
    /// The agent hooks watched for the same reason.
    agents: agents::AgentHooks,
}

impl Default for Alerts {
    fn default() -> Self {
        let mut alerts = Self::with_sink(Box::new(notify::send));
        alerts.watch_system_wrapper(crate::setup::system_bin_dir());
        if let Ok(user_home) = crate::setup::home_dir() {
            alerts.watch_shell_files(crate::setup::shell_files_for(&user_home));
            if let Ok(exe) = std::env::current_exe() {
                alerts.watch_agent_hooks(user_home, exe);
            }
        }
        alerts
    }
}

impl Alerts {
    pub fn with_sink(sink: Sink) -> Self {
        Self {
            sink,
            started: false,
            offset: 0,
            active: HashSet::new(),
            explained: HashMap::new(),
            known: HashMap::new(),
            run_notices: HashMap::new(),
            missed: false,
            ran_before: false,
            lost: false,
            saved: None,
            save_warned: false,
            system_dir: None,
            identities: HashMap::new(),
            hooks: hooks::ShellHooks::default(),
            agents: agents::AgentHooks::default(),
        }
    }

    /// Say whether a daemon had run in this home before this one started. It
    /// decides what a missing position means, so it must be read before the
    /// daemon takes its lock.
    pub fn set_ran_before(&mut self, ran_before: bool) {
        self.ran_before = ran_before;
    }

    /// Run one pass. `trust_dir` is the per-user registration directory, if the
    /// machine has one.
    pub fn tick(
        &mut self,
        home: &Path,
        trust_dir: Option<&Path>,
        projects: &[EnrolledProject],
        now: Instant,
    ) {
        let first = !self.started;
        if first {
            // Resume where the last run stopped. With nothing saved and no
            // daemon ever run this is the first start: begin at the end. With
            // nothing saved after a daemon ran, the gap is unknown: read it all.
            match events::position(home) {
                events::Position::Saved(offset) => {
                    self.saved = Some(offset);
                    self.missed = true;
                    self.offset = offset;
                }
                _ if self.ran_before => {
                    self.saved = None;
                    self.missed = true;
                    self.lost = true;
                    self.offset = 0;
                }
                _ => {
                    self.saved = None;
                    self.missed = false;
                    self.offset = events::len(home);
                }
            }
            self.started = true;
        }
        self.explained
            .retain(|_, seen| now.duration_since(*seen) < EXPLAIN_FOR);
        self.read_events(home, now);
        self.report_held_back_runs(now);

        for project in projects {
            self.known
                .insert(project.vault_root.clone(), project.workspace.clone());
            let workspace = &project.workspace;
            let disabled = project::is_disabled(&project.vault_root);
            let allow_once = project.vault_root.join("ALLOW_ONCE").exists();
            self.marker(home, "disabled", workspace, disabled, first, now, |text| {
                (
                    "Flash protection is OFF".to_string(),
                    format!("{}{text}", workspace.display()),
                )
            });
            self.marker(
                home,
                "allow-once",
                workspace,
                allow_once,
                first,
                now,
                |text| {
                    (
                        "Flash: one Git command may run unprotected".to_string(),
                        format!("{}{text}", workspace.display()),
                    )
                },
            );
        }
        self.vanished(projects);
        self.home_problems(home, trust_dir);
        self.watch_home_wrapper(home);
        self.watch_system(home);
        self.watch_shell_hooks(home);
        self.check_agent_hooks(home, projects);
        self.save_position(home);
    }

    /// Remember how far the log has been read and announced, after the
    /// announcements, so a stop in between repeats a notice instead of losing it.
    fn save_position(&mut self, home: &Path) {
        if self.saved == Some(self.offset) {
            return;
        }
        match events::save_offset(home, self.offset) {
            Ok(()) => self.saved = Some(self.offset),
            Err(error) if !self.save_warned => {
                self.save_warned = true;
                eprintln!(
                    "flash: daemon: could not save its position in {}: {error:#}; events recorded while it is stopped will not be announced",
                    events::SEEN_FILE
                );
            }
            Err(_) => {}
        }
    }

    fn read_events(&mut self, home: &Path, now: Instant) {
        let Ok((events, next)) = events::read_since(home, self.offset) else {
            return;
        };
        self.offset = next;
        if std::mem::take(&mut self.missed) {
            if std::mem::take(&mut self.lost) {
                (self.sink)(LOST_TITLE, LOST_BODY);
            }
            self.announce_missed(&events, now);
            return;
        }
        for event in events {
            self.announce(&event, now, "");
        }
    }

    /// Events from while the daemon was stopped: the first few one by one, then
    /// a count, so a long outage is not a flood of notifications.
    fn announce_missed(&mut self, events: &[Event], now: Instant) {
        let mut shown = 0;
        let mut counted = 0;
        for event in events.iter().filter(|event| is_announced(&event.kind)) {
            if shown < MISSED_LIMIT {
                shown += 1;
                self.announce(event, now, MISSED_NOTE);
            } else {
                counted += 1;
            }
        }
        if counted > 0 {
            (self.sink)(
                "Flash: more events were recorded while the service was not running",
                &format!("{counted} more; see {} in the Flash home", events::FILE),
            );
        }
    }

    fn announce(&mut self, event: &Event, now: Instant, note: &str) {
        let project = &event.project;
        match event.kind.as_str() {
            "off" => {
                self.explained.insert(format!("disabled:{project}"), now);
                (self.sink)("Flash protection turned OFF", &format!("{project}{note}"));
            }
            "allow-once" => {
                self.explained.insert(format!("allow-once:{project}"), now);
                (self.sink)(
                    "Flash: one Git command approved to run unprotected",
                    &format!("{project}{note}"),
                );
            }
            "allow-once-used" => (self.sink)(
                "Flash: a Git command ran without a checkpoint",
                &format!("{project}: {}{note}", event.detail),
            ),
            events::UNPROTECTED_RUN => self.unprotected_run(event, now, note),
            "home-mismatch" => (self.sink)(
                "Flash ignored a redirected FLASH_HOME",
                &format!(
                    "a command tried to use another Flash home ({}){note}",
                    event.detail
                ),
            ),
            "real-git-fallback" => (self.sink)(
                "Flash recovered the Git executable",
                &format!("{}{note}", event.detail),
            ),
            _ => {}
        }
    }

    /// Announce a marker the first time it is seen, unless an event already did.
    #[allow(clippy::too_many_arguments)]
    fn marker(
        &mut self,
        home: &Path,
        name: &str,
        workspace: &Path,
        present: bool,
        startup: bool,
        now: Instant,
        message: impl Fn(&str) -> (String, String),
    ) {
        let key = format!("{name}:{}", workspace.display());
        if !present {
            self.active.remove(&key);
            self.explained.remove(&key);
            return;
        }
        if !self.active.insert(key.clone()) || self.explained.contains_key(&key) {
            return;
        }
        // The command-line tool logs before it writes the marker, so an event
        // may have arrived since this pass read the log.
        self.read_events(home, now);
        if self.explained.contains_key(&key) {
            return;
        }
        let text = if startup {
            ""
        } else {
            " (the marker was written without the flash command)"
        };
        let (title, body) = message(text);
        (self.sink)(&title, &body);
    }

    fn vanished(&mut self, projects: &[EnrolledProject]) {
        let present: HashSet<&PathBuf> = projects.iter().map(|p| &p.vault_root).collect();
        let gone: Vec<(PathBuf, PathBuf)> = self
            .known
            .iter()
            .filter(|(vault, _)| !present.contains(vault))
            .map(|(vault, workspace)| (vault.clone(), workspace.clone()))
            .collect();
        for (vault, workspace) in gone {
            self.known.remove(&vault);
            let why = if vault.is_dir() {
                "it is no longer enrolled"
            } else {
                "its vault was deleted"
            };
            (self.sink)(
                "Flash is no longer protecting a project",
                &format!("{}: {why}", workspace.display()),
            );
        }
    }

    fn home_problems(&mut self, home: &Path, trust_dir: Option<&Path>) {
        let mut missing = Vec::new();
        let wrapper_gone = wrapper_problem(&home.join("bin/git"));
        if let Some(problem) = wrapper_gone {
            missing.push(problem);
        }
        if !project::saved_real_git_is_usable(home) {
            missing.push("the saved real Git executable");
        }
        let wrapper = (!missing.is_empty()).then(|| {
            format!(
                "{} is missing from {}; Git commands are not guarded",
                missing.join(" and "),
                home.display()
            )
        });
        self.condition("wrapper", "Flash Git wrapper is missing", wrapper);
        // Only for a wrapper that exists: a missing one has its own notice above.
        let redirected = match wrapper_gone {
            None => wrapper::redirect(&home.join("bin/git")),
            Some(_) => None,
        };
        self.condition("wrapper-target", REDIRECTED_TITLE, redirected);

        let registration = trust_dir.and_then(|dir| match trust::registered_home(Some(dir)) {
            Ok(None) => Some(trust::missing_registration_message(dir)),
            Ok(Some(registered)) if !trust::same_directory(&registered, home) => Some(format!(
                "the registered home is {}, not {}",
                registered.display(),
                home.display()
            )),
            Ok(Some(_)) => None,
            Err(error) => Some(format!("{error:#}")),
        });
        self.condition(
            "registration",
            "Flash home registration problem",
            registration,
        );
    }

    /// Announce a problem when it starts and forget it when it ends.
    fn condition(&mut self, key: &str, title: &str, problem: Option<String>) {
        match problem {
            Some(body) => {
                if self.active.insert(key.to_string()) {
                    (self.sink)(title, &body);
                }
            }
            None => {
                self.active.remove(key);
            }
        }
    }
}

/// What is wrong with the wrapper, if anything. `symlink_metadata` succeeds on
/// a dangling symlink, so a second lookup that follows the link tells a wrapper
/// that exists from one whose target is gone.
fn wrapper_problem(wrapper: &Path) -> Option<&'static str> {
    match (
        std::fs::symlink_metadata(wrapper),
        std::fs::metadata(wrapper),
    ) {
        (Err(_), _) => Some("the Git wrapper"),
        (Ok(_), Err(_)) => Some("the Git wrapper (its link points to a missing file)"),
        (Ok(_), Ok(_)) => None,
    }
}

/// Whether an event of this kind is ever announced.
fn is_announced(kind: &str) -> bool {
    matches!(
        kind,
        "off"
            | "allow-once"
            | "allow-once-used"
            | events::UNPROTECTED_RUN
            | "home-mismatch"
            | "real-git-fallback"
    )
}

#[cfg(test)]
#[path = "alerts_tests.rs"]
mod tests;
