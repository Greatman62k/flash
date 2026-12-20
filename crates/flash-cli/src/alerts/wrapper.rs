//! Whether the Git wrapper still leads to this Flash binary, and whether it
//! stayed the same file.
//!
//! `flash setup` installs `bin/git` as a symlink to the Flash executable. The
//! daemon already says when the wrapper is missing or dangling. This module adds:
//!
//! - a wrapper that still exists but leads somewhere else, or is no longer a
//!   symlink, so `git` on `PATH` would run something other than the guard;
//! - a wrapper that was swapped and put back between two passes. A pass compares
//!   the wrapper's file identity (inode and change time, plus the change time of
//!   the `bin` directory) with the last pass, so a swap that was undone before the
//!   next look still leaves a mark. The notice cannot say what ran in between;
//! - the optional system wrapper (`flash setup --system`). That runs as root
//!   against root's home and records nothing the daemon could read, so the daemon
//!   remembers a system wrapper it has seen lead to this binary (`SYSTEM_WRAPPER`
//!   in the Flash home) and speaks up if that one is later gone or redirected. A
//!   `/usr/local/bin/git` that never was Flash's is left alone.
//!
//! The comparison is with the running daemon's own executable, as `flash doctor`
//! does. When that cannot be resolved (the file was replaced under a running
//! daemon, so Linux reports it as deleted) nothing is said: a restart or an
//! upgrade is not an attack, and a false alarm each time would be ignored.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::Alerts;
use crate::project;

/// File in the Flash home naming the system wrapper the daemon has seen lead to
/// this binary.
pub(super) const SYSTEM_RECORD: &str = "SYSTEM_WRAPPER";

const REPLACED_TITLE: &str = "Flash Git wrapper was replaced and put back";
const SYSTEM_GONE_TITLE: &str = "Flash system Git wrapper is gone";
const SYSTEM_REDIRECTED_TITLE: &str = "Flash system Git wrapper was redirected";
const SYSTEM_REPLACED_TITLE: &str = "Flash system Git wrapper was replaced and put back";

/// Which file a wrapper is, as far as the file system tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Identity {
    ino: u64,
    ctime: (i64, i64),
    dir_mtime: Option<(i64, i64)>,
}

#[cfg(unix)]
fn identity(wrapper: &Path, with_dir: bool) -> Option<Identity> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::symlink_metadata(wrapper).ok()?;
    let dir_mtime = if with_dir {
        let dir = fs::metadata(wrapper.parent()?).ok()?;
        Some((dir.mtime(), dir.mtime_nsec()))
    } else {
        None
    };
    Some(Identity {
        ino: metadata.ino(),
        ctime: (metadata.ctime(), metadata.ctime_nsec()),
        dir_mtime,
    })
}

#[cfg(not(unix))]
fn identity(_wrapper: &Path, _with_dir: bool) -> Option<Identity> {
    None
}

/// What a wrapper that exists leads to.
pub(super) enum Check {
    /// A symlink that resolves to the running Flash binary.
    Ours,
    /// Something else, with what to tell the person.
    Redirected(String),
    /// Cannot tell: unreadable, dangling, or the running binary cannot be resolved.
    Unknown,
}

pub(super) fn check(wrapper: &Path) -> Check {
    let Ok(metadata) = fs::symlink_metadata(wrapper) else {
        return Check::Unknown;
    };
    if !metadata.file_type().is_symlink() {
        return Check::Redirected(format!(
            "{} is not a symlink to the Flash binary; `git` may not run the guard. Run `flash doctor`",
            wrapper.display()
        ));
    }
    let Ok(exe) = std::env::current_exe() else {
        return Check::Unknown;
    };
    let Ok(running) = fs::canonicalize(&exe) else {
        return Check::Unknown;
    };
    let Ok(link) = fs::read_link(wrapper) else {
        return Check::Unknown;
    };
    let target = crate::setup::resolve_link_target(wrapper, link);
    let Ok(reached) = fs::canonicalize(&target) else {
        return Check::Unknown;
    };
    if reached == running {
        return Check::Ours;
    }
    Check::Redirected(format!(
        "{} points to {}, not the running Flash binary {}; `git` may not run the guard. Run `flash doctor`",
        wrapper.display(),
        target.display(),
        exe.display()
    ))
}

/// What is wrong with a wrapper that exists, if anything. A missing or dangling
/// wrapper is not reported here; `wrapper_problem` in the parent module does that.
pub(super) fn redirect(wrapper: &Path) -> Option<String> {
    match check(wrapper) {
        Check::Redirected(message) => Some(message),
        Check::Ours | Check::Unknown => None,
    }
}

/// The system wrapper as the daemon sees it this pass.
enum System {
    Gone,
    Dangling,
    Redirected(String),
    Ours,
    Unknown,
}

fn system_state(wrapper: &Path) -> System {
    match fs::symlink_metadata(wrapper) {
        Err(error) if error.kind() == ErrorKind::NotFound => System::Gone,
        Err(_) => System::Unknown,
        Ok(_) if fs::metadata(wrapper).is_err() => System::Dangling,
        Ok(_) => match check(wrapper) {
            Check::Ours => System::Ours,
            Check::Redirected(message) => System::Redirected(message),
            Check::Unknown => System::Unknown,
        },
    }
}

impl Alerts {
    /// Also watch the system wrapper in `dir` (what `flash setup --system` makes).
    pub fn watch_system_wrapper(&mut self, dir: PathBuf) {
        self.system_dir = Some(dir);
    }

    /// Notice a wrapper that changed identity between two passes while looking
    /// right both times. A pass that finds anything wrong forgets the identity, so
    /// a repair is not reported as a swap.
    fn replaced(&mut self, key: &'static str, wrapper: &Path, with_dir: bool, ours: bool) {
        let now = if ours {
            identity(wrapper, with_dir)
        } else {
            None
        };
        let Some(now) = now else {
            self.identities.remove(key);
            return;
        };
        let title = if key == "system" {
            SYSTEM_REPLACED_TITLE
        } else {
            REPLACED_TITLE
        };
        if self
            .identities
            .insert(key, now)
            .is_some_and(|before| before != now)
        {
            (self.sink)(
                title,
                &format!(
                    "{} was replaced since the last check and leads to the Flash binary again; Git commands run in between were not guarded",
                    wrapper.display()
                ),
            );
        }
    }

    /// The Git wrapper in the Flash home, for a swap that was undone.
    pub(super) fn watch_home_wrapper(&mut self, home: &Path) {
        let wrapper = home.join("bin/git");
        let ours = matches!(check(&wrapper), Check::Ours);
        self.replaced("home", &wrapper, true, ours);
    }

    /// The system wrapper: speak only about one that has been seen to be Flash's.
    pub(super) fn watch_system(&mut self, home: &Path) {
        let Some(dir) = self.system_dir.clone() else {
            return;
        };
        let wrapper = dir.join("git");
        let record = home.join(SYSTEM_RECORD);
        let wanted = project::path_bytes(&wrapper);
        let recorded = fs::read(&record).is_ok_and(|bytes| bytes == wanted);
        let mut gone = None;
        let mut redirected = None;
        let state = system_state(&wrapper);
        let ours = matches!(state, System::Ours);
        match state {
            System::Ours if !recorded => {
                // Best effort: without the record the next start learns it again.
                let _ = project::write_private_atomic(&record, &wanted);
            }
            System::Gone if recorded => {
                gone = Some(format!(
                    "{} is gone; Git commands that do not go through the shell hook are not guarded. Run `sudo flash setup --system` to put it back",
                    wrapper.display()
                ));
                // Said once: forget it, or every restart would say it again.
                let _ = fs::remove_file(&record);
            }
            System::Dangling if recorded => {
                redirected = Some(format!(
                    "{} points to a missing file; `git` may not run the guard. Run `flash doctor`",
                    wrapper.display()
                ));
            }
            System::Redirected(message) if recorded => redirected = Some(message),
            _ => {}
        }
        self.condition("system-wrapper", SYSTEM_GONE_TITLE, gone);
        self.condition("system-wrapper-target", SYSTEM_REDIRECTED_TITLE, redirected);
        self.replaced("system", &wrapper, false, ours);
    }
}
