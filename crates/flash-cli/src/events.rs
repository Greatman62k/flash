//! Append-only record of the actions that weaken or bypass protection.
//!
//! The log lives in the registered Flash home, so a command that was pointed at
//! a different `FLASH_HOME` still leaves its mark in the real one. Each line is
//! `unix_ms<TAB>kind<TAB>project<TAB>detail`. The file is opened for append
//! only and never rewritten by Flash. The same user can still edit it, so this
//! is evidence and a trigger for the daemon's notifier, not a lock. Each line
//! is also copied to the system log (`syslog`), which that user cannot edit.
//!
//! Kinds: `off`, `on`, `auto-enroll` (a guarded command created the project's
//! vault), `allow-once` (approved), `allow-once-used` (a guarded command ran
//! without a checkpoint), `unprotected-run` (a guarded command ran while the
//! project's `DISABLED` marker was set), `home-mismatch` (`FLASH_HOME` ignored),
//! `service-stalled` (the background service stopped itself).

use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

/// File name inside the Flash home.
pub const FILE: &str = "events.log";

/// File in the Flash home that holds how far the daemon has read the log.
pub const SEEN_FILE: &str = "events.seen";

/// Kind of the event a guarded command writes when it runs while the
/// project's `DISABLED` marker is set, whoever wrote the marker.
pub const UNPROTECTED_RUN: &str = "unprotected-run";

/// One parsed log line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub at_ms: u64,
    pub kind: String,
    pub project: String,
    pub detail: String,
}

/// Append one event. Fails if the line cannot be written.
pub fn record(home: &Path, kind: &str, project: Option<&Path>, detail: &str) -> Result<()> {
    let _perf_fn = flash_engine::perf::span("events.record");
    let line = format!(
        "{}\t{}\t{}\t{}\n",
        now_ms(),
        clean(kind),
        clean(
            &project
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default()
        ),
        clean(detail)
    );
    let path = home.join(FILE);
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&path)
        .with_context(|| format!("open {}", path.display()))?;
    // One `write` on an `O_APPEND` descriptor keeps concurrent lines whole.
    file.write_all(line.as_bytes())
        .with_context(|| format!("append to {}", path.display()))?;
    // The copy a same-user process cannot edit. The line above is the record
    // that decides whether a command may run; a copy that cannot be made never
    // blocks one (the daemon says at start whether copies are reaching the log).
    let project = project.map(|path| path.to_string_lossy());
    let _ = crate::syslog::mirror(kind, project.as_deref().unwrap_or_default(), detail);
    Ok(())
}

/// Append one event, saying so on stderr if that fails. For actions that do
/// not weaken protection and so need not be refused when the log is unwritable.
pub fn record_best_effort(home: &Path, kind: &str, project: Option<&Path>, detail: &str) {
    if let Err(error) = record(home, kind, project, detail) {
        eprintln!("flash: could not record {kind} in {FILE}: {error:#}");
    }
}

/// What the Flash home says about where the daemon stopped reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    /// A position was saved.
    Saved(u64),
    /// There is no position file.
    Absent,
    /// There is a position file that does not hold a number.
    Unreadable,
}

/// The saved position, told apart from a missing or damaged one.
pub fn position(home: &Path) -> Position {
    match fs::read_to_string(home.join(SEEN_FILE)) {
        Ok(text) => text
            .trim()
            .parse()
            .map_or(Position::Unreadable, Position::Saved),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Position::Absent,
        Err(_) => Position::Unreadable,
    }
}

/// Where the daemon stopped reading last time, if it saved a position that
/// can be read. A missing or unreadable file is `None`.
pub fn saved_offset(home: &Path) -> Option<u64> {
    match position(home) {
        Position::Saved(offset) => Some(offset),
        Position::Absent | Position::Unreadable => None,
    }
}

/// Whether a daemon has ever run in this home: its lock file is created by the
/// first one and kept. A daemon asks before it takes the lock itself.
pub fn daemon_ran_before(home: &Path) -> bool {
    home.join("DAEMON_LOCK").exists()
}

/// Called by `flash setup`: if no daemon has run and no position is saved,
/// start the daemon's first read at the end of the log as it is now. An old
/// log is not replayed on install, and what is recorded between setup and the
/// daemon's first start is announced instead of skipped. An existing position,
/// readable or not, is left alone, as is the home of a daemon that has run.
pub fn seed_position(home: &Path) -> Result<()> {
    if daemon_ran_before(home) || position(home) != Position::Absent {
        return Ok(());
    }
    save_offset(home, len(home))
}

/// Save how far the daemon has read, so a restart can pick up from there.
pub fn save_offset(home: &Path, offset: u64) -> Result<()> {
    crate::project::write_private_atomic(&home.join(SEEN_FILE), offset.to_string().as_bytes())
}

/// Size of the log, or 0 if there is none.
pub fn len(home: &Path) -> u64 {
    fs::metadata(home.join(FILE)).map_or(0, |metadata| metadata.len())
}

/// Read the complete lines after `offset`; return them and the next offset.
/// A log shorter than `offset` was replaced, so reading starts over.
pub fn read_since(home: &Path, offset: u64) -> Result<(Vec<Event>, u64)> {
    let path = home.join(FILE);
    let mut file = match fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
        Err(error) => return Err(error).with_context(|| format!("open {}", path.display())),
    };
    let size = file.metadata().map_or(0, |metadata| metadata.len());
    let start = if size < offset { 0 } else { offset };
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let complete = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    let events = String::from_utf8_lossy(&bytes[..complete])
        .lines()
        .filter_map(parse_line)
        .collect();
    Ok((events, start + complete as u64))
}

fn parse_line(line: &str) -> Option<Event> {
    let mut parts = line.splitn(4, '\t');
    Some(Event {
        at_ms: parts.next()?.parse().ok()?,
        kind: parts.next()?.to_string(),
        project: parts.next()?.to_string(),
        detail: parts.next().unwrap_or_default().to_string(),
    })
}

fn clean(text: &str) -> String {
    text.chars()
        .map(|c| {
            if matches!(c, '\t' | '\n' | '\r') {
                ' '
            } else {
                c
            }
        })
        .collect()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn lines_round_trip_and_stay_on_one_line() {
        let home = tempdir().expect("temp dir");
        record(home.path(), "off", Some(Path::new("/w/a\tb")), "x\ny").expect("record");
        let (events, next) = read_since(home.path(), 0).expect("read");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, "off");
        assert_eq!(events[0].project, "/w/a b");
        assert_eq!(events[0].detail, "x y");
        assert_eq!(next, len(home.path()));
    }

    #[test]
    fn reading_resumes_at_the_offset_and_skips_a_partial_line() {
        let home = tempdir().expect("temp dir");
        record(home.path(), "on", None, "").expect("record");
        let (_, offset) = read_since(home.path(), 0).expect("first read");
        record(home.path(), "off", None, "").expect("record");
        let mut partial = OpenOptions::new()
            .append(true)
            .open(home.path().join(FILE))
            .expect("open");
        partial.write_all(b"123\tallow-once").expect("partial");
        let (events, next) = read_since(home.path(), offset).expect("second read");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, "off");
        // The unfinished line is read once it is complete.
        partial.write_all(b"\t/p\t\n").expect("finish");
        let (events, _) = read_since(home.path(), next).expect("third read");
        assert_eq!(events[0].kind, "allow-once");
    }

    #[test]
    fn a_replaced_log_is_read_from_the_start() {
        let home = tempdir().expect("temp dir");
        record(home.path(), "on", None, "").expect("record");
        let (events, _) = read_since(home.path(), 10_000).expect("read");
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn a_saved_position_round_trips_and_a_bad_one_is_none() {
        let home = tempdir().expect("temp dir");
        assert_eq!(saved_offset(home.path()), None);
        save_offset(home.path(), 1234).expect("save");
        assert_eq!(saved_offset(home.path()), Some(1234));
        save_offset(home.path(), 7).expect("save again");
        assert_eq!(saved_offset(home.path()), Some(7));
        fs::write(home.path().join(SEEN_FILE), b"not a number").expect("corrupt");
        assert_eq!(saved_offset(home.path()), None);
    }

    #[test]
    fn a_missing_log_is_empty() {
        let home = tempdir().expect("temp dir");
        assert_eq!(read_since(home.path(), 5).expect("read"), (Vec::new(), 0));
        assert_eq!(len(home.path()), 0);
    }

    #[test]
    fn a_position_is_saved_absent_or_unreadable() {
        let home = tempdir().expect("temp dir");
        assert_eq!(position(home.path()), Position::Absent);
        fs::write(home.path().join(SEEN_FILE), b"nope").expect("corrupt");
        assert_eq!(position(home.path()), Position::Unreadable);
        save_offset(home.path(), 9).expect("save");
        assert_eq!(position(home.path()), Position::Saved(9));
    }

    #[test]
    fn seeding_starts_at_the_end_of_the_log_once_and_only_before_the_daemon_ran() {
        let home = tempdir().expect("temp dir");
        record(home.path(), "on", None, "").expect("record");
        seed_position(home.path()).expect("seed");
        assert_eq!(saved_offset(home.path()), Some(len(home.path())));
        // An existing position, even an unreadable one, is not replaced.
        record(home.path(), "off", None, "").expect("record");
        seed_position(home.path()).expect("seed again");
        assert_ne!(saved_offset(home.path()), Some(len(home.path())));
        fs::write(home.path().join(SEEN_FILE), b"nope").expect("corrupt");
        seed_position(home.path()).expect("seed corrupt");
        assert_eq!(position(home.path()), Position::Unreadable);
        // A daemon that ran before has its own record; setup does not hide a gap.
        let other = tempdir().expect("temp dir");
        record(other.path(), "on", None, "").expect("record");
        fs::write(other.path().join("DAEMON_LOCK"), b"").expect("lock");
        seed_position(other.path()).expect("seed after a run");
        assert_eq!(position(other.path()), Position::Absent);
        assert!(daemon_ran_before(other.path()));
        assert!(!daemon_ran_before(home.path()));
    }
}
