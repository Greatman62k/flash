//! A copy of each event in the system log.
//!
//! `events.log` is a file the user owns, so a process running as the user can
//! edit it, and the daemon cannot tell. The system log (journald on Linux, the
//! unified log on macOS) is written through a socket a process of the same user
//! can write to but not rewrite: entries are stored by a root-owned service. So
//! every event is also handed to `logger`, and the user can compare the two.
//!
//! The daemon does not read this copy and does not alert from it. It is a
//! record for the user to review (`journalctl -t flash` on Linux), kept where
//! the user's own processes cannot reach it.
//!
//! Best effort by design: if no system log is reachable the event is still
//! written to `events.log` and the command is not stopped. The daemon checks the
//! path once when it starts and says so if it fails.
//!
//! `logger` is run by absolute path, not looked up on `PATH`, because `PATH` is
//! the first thing a process that wants to swallow the copy would change.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

/// Where the copy shows up: `journalctl -t flash`, `log show` with the sender.
const TAG: &str = "flash";

/// `auth` is kept apart from ordinary user messages and is root-readable only
/// on common Linux setups; `notice` is above routine chatter.
const PRIORITY: &str = "auth.notice";

/// Syslog transports cut long lines at various sizes; stay well under them.
const MAX_CHARS: usize = 900;

/// A hung system log must not hold a guarded command for long.
const WAIT: Duration = Duration::from_secs(2);

#[cfg(not(feature = "test-seams"))]
const LOGGER_PATHS: [&str; 2] = ["/usr/bin/logger", "/bin/logger"];

/// Copy one event. The error says why not; callers decide whether to mention it.
pub fn mirror(kind: &str, project: &str, detail: &str) -> Result<()> {
    // A test build with no stand-in named copies nothing, so a test never
    // writes to the log of the machine it runs on.
    let Some(logger) = logger_path() else {
        return Ok(());
    };
    send(&logger?, &message(kind, project, detail), WAIT)
}

/// The program to run: the real `logger`, or in a test build the stand-in named
/// by `FLASH_TEST_LOGGER` (`None` when a test build names none).
fn logger_path() -> Option<Result<PathBuf>> {
    #[cfg(feature = "test-seams")]
    {
        let stand_in = std::env::var_os("FLASH_TEST_LOGGER").filter(|path| !path.is_empty())?;
        Some(Ok(PathBuf::from(stand_in)))
    }
    #[cfg(not(feature = "test-seams"))]
    {
        Some(
            LOGGER_PATHS
                .iter()
                .map(Path::new)
                .find(|path| path.is_file())
                .map(Path::to_path_buf)
                .with_context(|| format!("no logger program at {}", LOGGER_PATHS.join(" or "))),
        )
    }
}

/// `kind project=<path> detail=<text>`, on one line and not too long.
fn message(kind: &str, project: &str, detail: &str) -> String {
    let mut text = kind.to_string();
    if !project.is_empty() {
        text.push_str(" project=");
        text.push_str(project);
    }
    if !detail.is_empty() {
        text.push_str(" detail=");
        text.push_str(detail);
    }
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if text.chars().count() <= MAX_CHARS {
        return text;
    }
    let mut cut: String = text.chars().take(MAX_CHARS).collect();
    cut.push('…');
    cut
}

fn send(logger: &Path, message: &str, wait: Duration) -> Result<()> {
    let mut child = Command::new(logger)
        .args(["-t", TAG, "-p", PRIORITY, "--", message])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("run {}", logger.display()))?;
    let deadline = Instant::now() + wait;
    let status = loop {
        if let Some(status) = child.try_wait().context("wait for the logger")? {
            break status;
        }
        if Instant::now() >= deadline {
            // Not read afterwards: a stuck program may still hold the pipe.
            let _ = child.kill();
            let _ = child.wait();
            bail!("{} did not finish in {}s", logger.display(), wait.as_secs());
        }
        thread::sleep(Duration::from_millis(5));
    };
    if status.success() {
        return Ok(());
    }
    let mut said = String::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut said);
    }
    bail!("{} failed ({status}): {}", logger.display(), said.trim())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use tempfile::tempdir;

    use super::*;

    fn script(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("logger");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
        path
    }

    #[test]
    fn the_message_names_the_event_and_stays_on_one_line() {
        assert_eq!(message("off", "/w/a", ""), "off project=/w/a");
        assert_eq!(
            message("unprotected-run", "/w/a", "git clean -fd"),
            "unprotected-run project=/w/a detail=git clean -fd"
        );
        assert_eq!(message("daemon-start", "", ""), "daemon-start");
        assert_eq!(
            message("x", "", "a\nb\u{1b}[31mc"),
            "x detail=a b [31mc",
            "control characters cannot start a second line or a terminal escape"
        );
    }

    #[test]
    fn a_long_message_is_cut_on_a_character_boundary() {
        let long = "é".repeat(2_000);
        let cut = message("x", "", &long);
        assert_eq!(cut.chars().count(), MAX_CHARS + 1);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn the_logger_gets_a_tag_a_priority_and_the_message_as_one_argument() {
        let dir = tempdir().expect("temp dir");
        let out = dir.path().join("args");
        let logger = script(
            dir.path(),
            &format!(
                "for a in \"$@\"; do echo \"$a\" >> '{}'; done",
                out.display()
            ),
        );
        send(&logger, "-rf looks like an option", Duration::from_secs(5)).expect("send");
        let args = fs::read_to_string(out).expect("args");
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            [
                "-t",
                "flash",
                "-p",
                "auth.notice",
                "--",
                "-rf looks like an option"
            ]
        );
    }

    #[test]
    fn a_failing_logger_says_what_it_said() {
        let dir = tempdir().expect("temp dir");
        let logger = script(
            dir.path(),
            "echo 'socket /dev/log: no such file' >&2; exit 3",
        );
        let error = send(&logger, "x", Duration::from_secs(5)).expect_err("fails");
        assert!(
            format!("{error:#}").contains("socket /dev/log"),
            "{error:#}"
        );
    }

    #[test]
    fn a_missing_logger_is_an_error_not_a_panic() {
        let dir = tempdir().expect("temp dir");
        assert!(send(&dir.path().join("none"), "x", Duration::from_secs(5)).is_err());
    }

    #[test]
    fn a_logger_that_never_returns_is_stopped() {
        let dir = tempdir().expect("temp dir");
        let logger = script(dir.path(), "exec sleep 60");
        let started = Instant::now();
        let error = send(&logger, "x", Duration::from_millis(100)).expect_err("times out");
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(format!("{error:#}").contains("did not finish"), "{error:#}");
    }
}
