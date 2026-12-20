#![forbid(unsafe_code)]
#![cfg(unix)]

//! Every event written to `events.log` is also handed to the system log, which
//! a process of the same user cannot edit. These drive the real binary and the
//! real daemon with a stand-in for `logger`, named by `FLASH_TEST_LOGGER`
//! (a `test-seams` variable: without it a test build copies nothing anywhere).

mod common;

use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::{Machine, assert_success, machine, stderr};
use flash_cli::events;
use flash_cli::project;

/// A `logger` that writes each argument on its own line, then a blank line.
fn stand_in(root: &Path, body: &str) -> PathBuf {
    let path = root.join("logger-stand-in");
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write logger");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod logger");
    path
}

fn recording_logger(m: &Machine) -> (PathBuf, PathBuf) {
    let out = m.temp.path().join("system-log.txt");
    let body = format!(
        "for a in \"$@\"; do echo \"$a\" >> '{0}'; done; echo >> '{0}'",
        out.display()
    );
    (stand_in(m.temp.path(), &body), out)
}

fn guard_with(m: &Machine, logger: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .arg0("git")
        .current_dir(&m.workspace)
        .env_clear()
        .env("HOME", m.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("FLASH_TRUST_DIR", &m.home)
        .env("FLASH_TEST_LOGGER", logger)
        .args(args)
        .output()
        .expect("run guard")
}

fn flash_with(m: &Machine, logger: &Path, answer: &str, args: &[&str]) -> Output {
    let tty = m.temp.path().join("answer");
    fs::write(&tty, answer).expect("write answer");
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&m.workspace)
        .env_clear()
        .env("HOME", m.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_TRUST_DIR", &m.home)
        .env("FLASH_TEST_TTY", tty)
        .env("FLASH_TEST_LOGGER", logger)
        .args(args)
        .output()
        .expect("run flash")
}

fn copied(out: &Path) -> String {
    fs::read_to_string(out).unwrap_or_default()
}

#[test]
fn an_unprotected_run_is_copied_to_the_system_log() {
    let m = machine();
    let (logger, out) = recording_logger(&m);
    project::disable(&m.vault_root()).expect("disable");
    m.write("scratch.txt", "scratch");

    assert_success(&guard_with(&m, &logger, &["clean", "-fd"]));

    let text = copied(&out);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(&lines[..4], ["-t", "flash", "-p", "auth.notice"], "{text}");
    assert!(text.contains("unprotected-run"), "{text}");
    assert!(text.contains(&m.workspace.display().to_string()), "{text}");
    assert!(text.contains("git clean -fd"), "{text}");
}

#[test]
fn switching_protection_off_is_copied_to_the_system_log() {
    let m = machine();
    let (logger, out) = recording_logger(&m);

    assert_success(&flash_with(&m, &logger, "y", &["off"]));

    let text = copied(&out);
    assert!(text.contains("off project="), "{text}");
    assert!(text.contains(&m.workspace.display().to_string()), "{text}");
}

#[test]
fn a_refused_off_leaves_nothing_in_the_system_log() {
    let m = machine();
    let (logger, out) = recording_logger(&m);

    assert_success(&flash_with(&m, &logger, "n", &["off"]));

    assert!(
        !project::is_disabled(&m.vault_root()),
        "protection stays on"
    );
    assert_eq!(copied(&out), "");
}

#[test]
fn a_system_log_that_cannot_be_reached_does_not_stop_a_command() {
    let m = machine();
    let missing = m.temp.path().join("no-such-logger");
    let failing = stand_in(m.temp.path(), "echo 'no /dev/log' >&2; exit 1");
    for logger in [missing, failing] {
        project::disable(&m.vault_root()).expect("disable");
        let scratch = m.write("scratch.txt", "scratch");

        let output = guard_with(&m, &logger, &["clean", "-fd"]);

        assert_success(&output);
        assert!(
            !scratch.exists(),
            "the command still runs: {}",
            stderr(&output)
        );
        let (all, _) = events::read_since(&m.home, 0).expect("read events");
        assert!(
            all.iter()
                .any(|event| event.kind == events::UNPROTECTED_RUN),
            "the file log is still written"
        );
    }
}

#[test]
fn a_logger_that_hangs_does_not_hold_a_command_for_long() {
    let m = machine();
    let hanging = stand_in(m.temp.path(), "exec sleep 60");
    project::disable(&m.vault_root()).expect("disable");
    m.write("scratch.txt", "scratch");

    let started = Instant::now();
    assert_success(&guard_with(&m, &hanging, &["clean", "-fd"]));

    assert!(
        started.elapsed() < Duration::from_secs(15),
        "took {:?}",
        started.elapsed()
    );
}

/// The real daemon, stopped when the test ends. `notify-send` is a stand-in
/// that shows nothing.
struct Daemon(Child);

impl Daemon {
    fn start(m: &Machine, logger: &Path) -> (Self, PathBuf) {
        let bin = m.temp.path().join("quiet-bin");
        fs::create_dir_all(&bin).expect("bin dir");
        for name in ["notify-send", "osascript"] {
            let path = bin.join(name);
            fs::write(&path, "#!/bin/sh\nexit 0\n").expect("write notifier");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
        }
        let err = m.temp.path().join("daemon.stderr");
        let child = Command::new(env!("CARGO_BIN_EXE_flash"))
            .arg("daemon")
            .env_clear()
            .env("HOME", m.temp.path())
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("FLASH_TRUST_DIR", &m.home)
            .env("FLASH_TEST_LOGGER", logger)
            .stdout(Stdio::null())
            .stderr(File::create(&err).expect("daemon log"))
            .spawn()
            .expect("start daemon");
        (Self(child), err)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_for(path: &Path, needle: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if copied(path).contains(needle) {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn the_daemon_marks_its_start_in_the_system_log() {
    let m = machine();
    let (logger, out) = recording_logger(&m);

    let (_daemon, _) = Daemon::start(&m, &logger);

    assert!(wait_for(&out, "daemon-start"), "{}", copied(&out));
}

#[test]
fn the_daemon_says_when_events_cannot_reach_the_system_log() {
    let m = machine();
    let failing = stand_in(m.temp.path(), "echo 'no /dev/log' >&2; exit 1");

    let (_daemon, err) = Daemon::start(&m, &failing);

    assert!(
        wait_for(&err, "system log"),
        "the daemon stayed silent: {}",
        copied(&err)
    );
    assert!(copied(&err).contains("no /dev/log"), "{}", copied(&err));
}
