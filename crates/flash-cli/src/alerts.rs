//! What the daemon tells the user, outside the agent's channel.
//!
//! Each pass looks for the ways protection gets switched off or quietly
//! undermined and raises one notification per change, not one per pass:
//!
//! - a project's `DISABLED` or `ALLOW_ONCE` marker appears;
//! - a project's vault is deleted or the project is no longer enrolled;
//! - the Git wrapper or `real-git` is missing from the home;
//! - the home registration is missing, unreadable or names another home;
//! - `events.log` records `off`, `allow-once`, `allow-once-used` or
//!   `home-mismatch`.
//!
//! The command-line tools write their event before they touch a marker. A
//! marker that no event explains was written by hand, and the alert says so.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::events::{self, Event};
use crate::notify;
use crate::project::{self, EnrolledProject};
use crate::trust;

/// How long an event stays available to explain a marker.
const EXPLAIN_FOR: Duration = Duration::from_secs(30);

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
}

impl Default for Alerts {
    fn default() -> Self {
        Self::with_sink(Box::new(notify::send))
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
        }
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
            // Old events were already seen by whoever was around; start at the end.
            self.offset = events::len(home);
            self.started = true;
        }
        self.explained
            .retain(|_, seen| now.duration_since(*seen) < EXPLAIN_FOR);
        self.read_events(home, now);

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
    }

    fn read_events(&mut self, home: &Path, now: Instant) {
        let Ok((events, next)) = events::read_since(home, self.offset) else {
            return;
        };
        self.offset = next;
        for event in events {
            self.announce(&event, now);
        }
    }

    fn announce(&mut self, event: &Event, now: Instant) {
        let project = &event.project;
        match event.kind.as_str() {
            "off" => {
                self.explained.insert(format!("disabled:{project}"), now);
                (self.sink)("Flash protection turned OFF", project);
            }
            "allow-once" => {
                self.explained.insert(format!("allow-once:{project}"), now);
                (self.sink)(
                    "Flash: one Git command approved to run unprotected",
                    project,
                );
            }
            "allow-once-used" => (self.sink)(
                "Flash: a Git command ran without a checkpoint",
                &format!("{project}: {}", event.detail),
            ),
            "home-mismatch" => (self.sink)(
                "Flash ignored a redirected FLASH_HOME",
                &format!(
                    "a command tried to use another Flash home ({})",
                    event.detail
                ),
            ),
            "real-git-fallback" => (self.sink)("Flash recovered the Git executable", &event.detail),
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
        if std::fs::symlink_metadata(home.join("bin/git")).is_err() {
            missing.push("the Git wrapper");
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

#[cfg(test)]
#[path = "alerts_tests.rs"]
mod tests;
