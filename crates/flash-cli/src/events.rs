//! Append-only record of the actions that weaken or bypass protection.
//!
//! The log lives in the registered Flash home, so a command that was pointed at
//! a different `FLASH_HOME` still leaves its mark in the real one. Each line is
//! `unix_ms<TAB>kind<TAB>project<TAB>detail`. The file is opened for append
//! only and never rewritten by Flash. The same user can still edit it, so this
//! is evidence and a trigger for the daemon's notifier, not a lock.
//!
//! Kinds: `off`, `on`, `auto-enroll` (a guarded command created the project's
//! vault), `allow-once` (approved), `allow-once-used` (a guarded command ran
//! without a checkpoint), `home-mismatch` (`FLASH_HOME` ignored).

use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

/// File name inside the Flash home.
pub const FILE: &str = "events.log";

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
        .with_context(|| format!("append to {}", path.display()))
}

/// Append one event, saying so on stderr if that fails. For actions that do
/// not weaken protection and so need not be refused when the log is unwritable.
pub fn record_best_effort(home: &Path, kind: &str, project: Option<&Path>, detail: &str) {
    if let Err(error) = record(home, kind, project, detail) {
        eprintln!("flash: could not record {kind} in {FILE}: {error:#}");
    }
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
    fn a_missing_log_is_empty() {
        let home = tempdir().expect("temp dir");
        assert_eq!(read_since(home.path(), 5).expect("read"), (Vec::new(), 0));
        assert_eq!(len(home.path()), 0);
    }
}
