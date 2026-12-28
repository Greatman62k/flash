//! Where an agent's long-lived shell may be.
//!
//! VS Code and Copilot reuse one shell, and their hook payloads name the
//! session's folder, not the shell's. Flash keeps every folder the session's
//! lines went to and treats each as somewhere the next line may run. A `cd` the
//! person typed is in none of those lines, so for VS Code the folders of the
//! running terminal shells are read too.

use std::fs;
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::live_shells::{self, Live};
use super::parse;
use crate::project;

const DIR: &str = "terminals";
/// The most folders checked for one line; the newest are kept.
const MOST: usize = 32;
const KEEP_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Recorded once a line goes somewhere that cannot be worked out.
const LOST: &[u8] = b"?";

pub(crate) struct Terminal {
    file: PathBuf,
    /// The call came from VS Code, so its shells can be asked where they are.
    vscode: bool,
}

pub(crate) struct Followed {
    /// Folders earlier lines went to or a terminal is in, other than the
    /// session's own.
    pub(crate) earlier: Vec<PathBuf>,
    /// This line may change files, and the shell's folder is not fully known.
    pub(crate) lost: bool,
    /// Why the running shells could not be asked, if they could not.
    pub(crate) unread: Option<String>,
    /// Where else the terminals lead.
    pub(crate) live: Live,
}

impl Terminal {
    pub(crate) fn open(home: &Path, session: Option<&str>, vscode: bool) -> Self {
        let name: String = session
            .unwrap_or_default()
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
            .take(80)
            .collect();
        let name = if name.is_empty() { "default" } else { &name };
        Self {
            file: home.join(DIR).join(name),
            vscode,
        }
    }

    /// What earlier lines left behind, after noting where `line` goes and where
    /// the scripts it runs go (`also`).
    pub(crate) fn follow(&self, line: &str, cwd: &Path, also: &[PathBuf]) -> Followed {
        let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
        let saved = fs::read(&self.file).unwrap_or_default();
        let entries: Vec<&[u8]> = saved.split(|byte| *byte == b'\n').collect();
        let mut lost = entries.contains(&LOST);
        let mut earlier: Vec<PathBuf> = entries
            .iter()
            .filter(|entry| !entry.is_empty() && **entry != LOST)
            .map(|entry| PathBuf::from(std::ffi::OsString::from_vec(entry.to_vec())))
            .collect();
        earlier.drain(..earlier.len().saturating_sub(MOST));

        let (mut live, unread) = self.live(line);
        let folders = std::mem::take(&mut live.folders);
        // A relative `cd` may start from any folder seen so far.
        let mut new: Vec<PathBuf> = Vec::new();
        let mut newly_lost = false;
        let mut went: Vec<PathBuf> = also.to_vec();
        for base in std::iter::once(&cwd).chain(&earlier).chain(&folders) {
            let found = parse::scan(line, base);
            newly_lost |= found.lost;
            went.extend(found.dirs.into_iter().chain([found.end]));
        }
        for dir in went {
            if dir != cwd && dir.is_dir() && !earlier.contains(&dir) && !new.contains(&dir) {
                new.push(dir);
            }
        }
        let mut added = Vec::new();
        for dir in &new {
            let bytes = dir.as_os_str().as_bytes();
            if !bytes.contains(&b'\n') {
                added.extend_from_slice(bytes);
                added.push(b'\n');
            }
        }
        if newly_lost && !lost {
            added.extend_from_slice(LOST);
            added.push(b'\n');
        }
        lost |= newly_lost;
        if !added.is_empty() && self.append(&added).is_err() {
            lost = true;
        }
        for dir in folders {
            if dir != cwd && !earlier.contains(&dir) {
                earlier.push(dir);
            }
        }
        Followed {
            earlier: earlier.into_iter().filter(|dir| dir.is_dir()).collect(),
            lost: lost && parse::may_change(line),
            unread,
            live,
        }
    }

    /// Where VS Code's shells are now, for a line that may change files.
    fn live(&self, line: &str) -> (Live, Option<String>) {
        if !self.vscode || !parse::may_change(line) {
            return (Live::default(), None);
        }
        let found = project::home_dir()
            .map_err(|error| format!("{error:#}"))
            .and_then(|home| live_shells::vscode(&home));
        match found {
            Ok(mut live) => {
                live.folders.truncate(MOST);
                (live, None)
            }
            Err(why) => (Live::default(), Some(why)),
        }
    }

    fn append(&self, bytes: &[u8]) -> std::io::Result<()> {
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir)?;
            if !self.file.exists() {
                drop_old(dir);
            }
        }
        fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)?
            .write_all(bytes)
    }
}

/// Forget sessions that ended long ago.
fn drop_old(dir: &Path) {
    let now = SystemTime::now();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| now.duration_since(at).is_ok_and(|age| age > KEEP_FOR));
        if old {
            let _ = fs::remove_file(entry.path());
        }
    }
}
