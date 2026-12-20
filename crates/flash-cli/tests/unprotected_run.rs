#![forbid(unsafe_code)]
#![cfg(unix)]

//! A guarded command that runs while protection is off leaves a line in
//! `events.log`, so the daemon can say so even when the `DISABLED` marker is
//! gone before it looks. These drive the real binary, and the last test also
//! runs the real daemon with a stand-in for the desktop notifier.

mod common;

use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::{Machine, assert_success, machine, stderr};
use flash_cli::events::{self, Event, UNPROTECTED_RUN};
use flash_cli::project;

fn runs(machine: &Machine) -> Vec<Event> {
    let (all, _) = events::read_since(&machine.home, 0).expect("read events");
    all.into_iter()
        .filter(|event| event.kind == UNPROTECTED_RUN)
        .collect()
}

fn marker(machine: &Machine) -> PathBuf {
    machine.vault_root().join("DISABLED")
}

#[test]
fn a_guarded_command_with_protection_off_is_recorded_with_its_command() {
    let m = machine();
    project::disable(&m.vault_root()).expect("disable");
    let scratch = m.write("scratch.txt", "scratch");

    let output = m.guard(&["clean", "-fd"]);

    assert_success(&output);
    assert!(stderr(&output).contains("protection is OFF"));
    assert!(!scratch.exists(), "the command still runs");
    let found = runs(&m);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].project, m.workspace.display().to_string());
    assert_eq!(found[0].detail, "git clean -fd");
}

#[test]
fn every_unprotected_command_is_recorded_not_just_the_first() {
    let m = machine();
    project::disable(&m.vault_root()).expect("disable");
    for name in ["one.txt", "two.txt"] {
        m.write(name, "x");
        assert_success(&m.guard(&["clean", "-fd"]));
    }
    assert_eq!(runs(&m).len(), 2);
}

#[test]
fn a_marker_written_by_hand_and_removed_again_still_leaves_a_record() {
    let m = machine();
    let marker = marker(&m);
    fs::write(&marker, b"").expect("touch DISABLED");
    m.write("scratch.txt", "scratch");

    assert_success(&m.guard(&["clean", "-fd"]));
    fs::remove_file(&marker).expect("rm DISABLED");

    assert!(!marker.exists(), "nothing is left for a poll to find");
    let found = runs(&m);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].detail, "git clean -fd");
}

#[test]
fn a_protected_command_records_no_unprotected_run() {
    let m = machine();
    m.write("scratch.txt", "scratch");
    assert_success(&m.guard(&["clean", "-fd"]));
    assert!(runs(&m).is_empty());
}

#[test]
fn a_command_that_cannot_be_recorded_does_not_run_unprotected() {
    let m = machine();
    project::disable(&m.vault_root()).expect("disable");
    // A directory where the log should be: the append cannot open it, even as root.
    fs::create_dir(m.home.join(events::FILE)).expect("block the log");
    let scratch = m.write("scratch.txt", "scratch");

    let output = m.guard(&["clean", "-fd"]);

    assert!(!output.status.success(), "{}", stderr(&output));
    assert!(scratch.exists(), "Git must not have run");
    assert!(
        stderr(&output).contains(events::FILE),
        "{}",
        stderr(&output)
    );
}

/// A `notify-send` (`osascript` on macOS) that writes what it was asked to show
/// to a file, so no real notification appears.
struct Notifier {
    bin: PathBuf,
    out: PathBuf,
}

impl Notifier {
    fn new(root: &Path) -> Self {
        let bin = root.join("notifier-bin");
        fs::create_dir_all(&bin).expect("notifier dir");
        let out = root.join("notifications.txt");
        let name = if cfg!(target_os = "macos") {
            "osascript"
        } else {
            "notify-send"
        };
        let script = format!("#!/bin/sh\necho \"$@\" >> '{}'\n", out.display());
        let path = bin.join(name);
        fs::write(&path, script).expect("write notifier");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod notifier");
        Self { bin, out }
    }

    fn shown(&self) -> String {
        fs::read_to_string(&self.out).unwrap_or_default()
    }

    fn wait_for(&self, needle: &str) -> bool {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if self.shown().contains(needle) {
                return true;
            }
            thread::sleep(Duration::from_millis(50));
        }
        false
    }
}

/// The real daemon, stopped when the test ends.
struct Daemon(Child);

impl Daemon {
    fn start(m: &Machine, notifier: &Notifier) -> Self {
        let path = format!("{}:/usr/bin:/bin", notifier.bin.display());
        let log = File::create(m.temp.path().join("daemon.stderr")).expect("daemon log");
        let child = Command::new(env!("CARGO_BIN_EXE_flash"))
            .arg("daemon")
            .env_clear()
            .env("HOME", m.temp.path())
            .env("PATH", path)
            .env("FLASH_TRUST_DIR", &m.home)
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .expect("start daemon");
        Self(child)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn the_daemon_notifies_about_an_unprotected_run_after_the_marker_is_gone() {
    let m = machine();
    let notifier = Notifier::new(m.temp.path());
    let marker = marker(&m);
    // Off at the start, so the daemon's own first notice says it has read the
    // log's end; only runs after that count as new.
    project::disable(&m.vault_root()).expect("disable");
    let _daemon = Daemon::start(&m, &notifier);
    assert!(
        notifier.wait_for("Flash protection is OFF"),
        "the daemon never started: {}",
        notifier.shown()
    );

    // touch, command, rm.
    fs::remove_file(&marker).expect("protection on");
    fs::write(&marker, b"").expect("touch DISABLED");
    m.write("scratch.txt", "scratch");
    assert_success(&m.guard(&["clean", "-fd"]));
    fs::remove_file(&marker).expect("rm DISABLED");

    assert!(
        notifier.wait_for("ran with protection off"),
        "no notification for the run: {}",
        notifier.shown()
    );
    let shown = notifier.shown();
    assert!(shown.contains("git clean -fd"), "{shown}");
    assert!(
        shown.contains(&m.workspace.display().to_string()),
        "{shown}"
    );
    assert!(!marker.exists());
}

#[test]
fn the_daemon_notifies_about_a_run_that_happened_while_it_was_stopped() {
    let m = machine();
    let notifier = Notifier::new(m.temp.path());
    project::disable(&m.vault_root()).expect("disable");
    let first = Daemon::start(&m, &notifier);
    assert!(
        notifier.wait_for("Flash protection is OFF"),
        "the daemon never started: {}",
        notifier.shown()
    );
    // It saves where it has read to once the pass is over.
    let deadline = Instant::now() + Duration::from_secs(20);
    while events::saved_offset(&m.home).is_none() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
    assert!(events::saved_offset(&m.home).is_some(), "no saved position");

    // Stopped, as an agent (or a crash, or a reboot) would leave it.
    drop(first);
    m.write("scratch.txt", "scratch");
    assert_success(&m.guard(&["clean", "-fd"]));
    assert!(
        !notifier.shown().contains("ran with protection off"),
        "nothing is running to notify yet"
    );

    let _second = Daemon::start(&m, &notifier);
    assert!(
        notifier.wait_for("ran with protection off"),
        "the run while it was stopped was never reported: {}",
        notifier.shown()
    );
    let shown = notifier.shown();
    assert!(shown.contains("git clean -fd"), "{shown}");
    assert!(
        shown.contains("while the Flash service was not running"),
        "{shown}"
    );
}

#[test]
fn deleting_the_saved_position_does_not_hide_a_run_from_the_next_daemon() {
    let m = machine();
    let notifier = Notifier::new(m.temp.path());
    project::disable(&m.vault_root()).expect("disable");
    let first = Daemon::start(&m, &notifier);
    assert!(
        notifier.wait_for("Flash protection is OFF"),
        "the daemon never started: {}",
        notifier.shown()
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    while events::saved_offset(&m.home).is_none() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(50));
    }
    assert!(events::saved_offset(&m.home).is_some(), "no saved position");

    // Stopped, and the position removed by a process of the same user.
    drop(first);
    fs::remove_file(m.home.join(events::SEEN_FILE)).expect("delete the position");
    m.write("scratch.txt", "scratch");
    assert_success(&m.guard(&["clean", "-fd"]));

    let _second = Daemon::start(&m, &notifier);
    assert!(
        notifier.wait_for("ran with protection off"),
        "the run was hidden by deleting the position: {}",
        notifier.shown()
    );
    let shown = notifier.shown();
    assert!(shown.contains("lost its place"), "{shown}");
    assert!(shown.contains("git clean -fd"), "{shown}");
}
