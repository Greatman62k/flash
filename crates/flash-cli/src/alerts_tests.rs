use std::cell::RefCell;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use tempfile::{TempDir, tempdir};

use super::runs::RUN_NOTICE_WINDOW;
use super::*;
use crate::events::UNPROTECTED_RUN;

type Seen = Rc<RefCell<Vec<(String, String)>>>;

struct Fixture {
    _temp: TempDir,
    home: PathBuf,
    vault: PathBuf,
    workspace: PathBuf,
    system: PathBuf,
    alerts: Alerts,
    seen: Seen,
}

fn fixture() -> Fixture {
    let temp = tempdir().expect("temp dir");
    let home = temp.path().join("home");
    let vault = home.join("projects/abc");
    let workspace = temp.path().join("ws");
    fs::create_dir_all(home.join("bin")).expect("bin");
    fs::create_dir_all(&vault).expect("vault");
    let system = temp.path().join("system-bin");
    fs::create_dir_all(&system).expect("system bin");
    std::os::unix::fs::symlink(running_binary(), home.join("bin/git")).expect("wrapper");
    let real_git = temp.path().join("real-git");
    fs::write(&real_git, b"#!/bin/sh\nprintf 'git version 2.0.0\\n'\n").expect("fake Git");
    fs::set_permissions(&real_git, fs::Permissions::from_mode(0o755))
        .expect("make fake Git executable");
    let mut real_git_path = real_git.as_os_str().as_bytes().to_vec();
    real_git_path.push(b'\n');
    fs::write(home.join("real-git"), real_git_path).expect("real-git path");
    let seen: Seen = Rc::default();
    let sink_seen = Rc::clone(&seen);
    let mut alerts = Alerts::with_sink(Box::new(move |title, body| {
        sink_seen
            .borrow_mut()
            .push((title.to_string(), body.to_string()));
    }));
    alerts.watch_system_wrapper(system.clone());
    Fixture {
        _temp: temp,
        home,
        vault,
        workspace,
        system,
        alerts,
        seen,
    }
}

impl Fixture {
    fn project(&self) -> EnrolledProject {
        EnrolledProject {
            vault_root: self.vault.clone(),
            workspace: self.workspace.clone(),
        }
    }

    fn tick(&mut self) {
        self.tick_at(Instant::now());
    }

    fn tick_at(&mut self, now: Instant) {
        let projects = vec![self.project()];
        self.alerts.tick(&self.home, None, &projects, now);
    }

    /// Stop the daemon and start another one: new state, same home. What the
    /// first one showed is forgotten.
    fn restart(&mut self) {
        let sink_seen = Rc::clone(&self.seen);
        self.alerts = Alerts::with_sink(Box::new(move |title, body| {
            sink_seen
                .borrow_mut()
                .push((title.to_string(), body.to_string()));
        }));
        self.alerts.watch_system_wrapper(self.system.clone());
        self.seen.borrow_mut().clear();
    }

    fn unprotected_run(&self, command: &str) {
        events::record(&self.home, UNPROTECTED_RUN, Some(&self.workspace), command)
            .expect("unprotected run event");
    }

    fn titles(&self) -> Vec<String> {
        self.seen.borrow().iter().map(|(t, _)| t.clone()).collect()
    }
}

fn body(path: &Path) -> String {
    path.display().to_string()
}

/// The executable the daemon in these tests is: what `bin/git` must point at.
fn running_binary() -> PathBuf {
    std::env::current_exe().expect("current exe")
}

/// Put `bin/git` back the way `flash setup` leaves it.
fn restore_wrapper(f: &Fixture) {
    let wrapper = f.home.join("bin/git");
    let _ = fs::remove_file(&wrapper);
    std::os::unix::fs::symlink(running_binary(), &wrapper).expect("restore wrapper");
}

#[test]
fn a_hand_written_disabled_marker_is_announced_once_and_again_after_it_clears() {
    let mut f = fixture();
    f.tick();
    assert!(f.titles().is_empty(), "{:?}", f.titles());
    fs::write(f.vault.join("DISABLED"), b"").expect("marker");
    f.tick();
    f.tick();
    assert_eq!(f.titles(), ["Flash protection is OFF"]);
    assert!(f.seen.borrow()[0].1.contains("without the flash command"));
    fs::remove_file(f.vault.join("DISABLED")).expect("remove");
    f.tick();
    fs::write(f.vault.join("DISABLED"), b"").expect("marker again");
    f.tick();
    assert_eq!(f.titles().len(), 2);
}

#[test]
fn an_off_event_and_its_marker_make_one_alert() {
    let mut f = fixture();
    f.tick();
    events::record(&f.home, "off", Some(&f.workspace), "").expect("event");
    fs::write(f.vault.join("DISABLED"), b"").expect("marker");
    f.tick();
    f.tick();
    assert_eq!(f.titles(), ["Flash protection turned OFF"]);
    assert_eq!(f.seen.borrow()[0].1, body(&f.workspace));
}

#[test]
fn allow_once_is_announced_even_if_the_marker_is_gone_before_the_next_pass() {
    let mut f = fixture();
    f.tick();
    events::record(&f.home, "allow-once", Some(&f.workspace), "").expect("event");
    events::record(
        &f.home,
        "allow-once-used",
        Some(&f.workspace),
        "git clean -fd",
    )
    .expect("used");
    f.tick();
    assert_eq!(
        f.titles(),
        [
            "Flash: one Git command approved to run unprotected",
            "Flash: a Git command ran without a checkpoint"
        ]
    );
}

#[test]
fn a_redirected_flash_home_is_announced() {
    let mut f = fixture();
    f.tick();
    events::record(&f.home, "home-mismatch", None, "FLASH_HOME=/tmp/fake").expect("event");
    f.tick();
    assert_eq!(f.titles(), ["Flash ignored a redirected FLASH_HOME"]);
    assert!(f.seen.borrow()[0].1.contains("/tmp/fake"));
}

#[test]
fn a_stale_real_git_fallback_is_announced() {
    let mut f = fixture();
    f.tick();
    events::record(
        &f.home,
        "real-git-fallback",
        None,
        "saved /old/git was unavailable; using /usr/bin/git",
    )
    .expect("event");
    f.tick();
    assert_eq!(f.titles(), ["Flash recovered the Git executable"]);
    assert!(f.seen.borrow()[0].1.contains("/usr/bin/git"));
}

#[test]
fn events_from_before_the_daemon_started_are_not_replayed() {
    let mut f = fixture();
    events::record(&f.home, "off", Some(&f.workspace), "").expect("old event");
    f.tick();
    assert!(f.titles().is_empty(), "{:?}", f.titles());
}

#[test]
fn a_project_already_off_at_startup_is_announced_plainly() {
    let mut f = fixture();
    fs::write(f.vault.join("DISABLED"), b"").expect("marker");
    f.tick();
    assert_eq!(f.titles(), ["Flash protection is OFF"]);
    assert!(!f.seen.borrow()[0].1.contains("without the flash command"));
}

#[test]
fn a_deleted_vault_is_announced() {
    let mut f = fixture();
    fs::write(f.vault.join("WORKSPACE"), b"").expect("workspace");
    f.tick();
    fs::remove_dir_all(&f.vault).expect("delete vault");
    f.alerts.tick(&f.home, None, &[], Instant::now());
    assert_eq!(f.titles(), ["Flash is no longer protecting a project"]);
    assert!(f.seen.borrow()[0].1.contains("vault was deleted"));
    f.alerts.tick(&f.home, None, &[], Instant::now());
    assert_eq!(f.titles().len(), 1, "announced once");
}

#[test]
fn a_missing_wrapper_is_announced_once_until_it_returns() {
    let mut f = fixture();
    f.tick();
    fs::remove_file(f.home.join("bin/git")).expect("remove wrapper");
    f.tick();
    f.tick();
    assert_eq!(f.titles(), ["Flash Git wrapper is missing"]);
    restore_wrapper(&f);
    f.tick();
    fs::remove_file(f.home.join("real-git")).expect("remove real-git");
    f.tick();
    assert_eq!(f.titles().len(), 2);
}

#[test]
fn a_dangling_wrapper_symlink_is_announced_until_it_resolves() {
    let mut f = fixture();
    let wrapper = f.home.join("bin/git");
    let target = f.home.join("flash-binary");
    fs::remove_file(&wrapper).expect("remove wrapper");
    std::os::unix::fs::symlink(&target, &wrapper).expect("dangling link");
    f.tick();
    f.tick();
    assert_eq!(f.titles(), ["Flash Git wrapper is missing"]);
    assert!(
        f.seen.borrow()[0].1.contains("points to a missing file"),
        "{:?}",
        f.seen.borrow()[0]
    );
    std::os::unix::fs::symlink(running_binary(), &target).expect("create target");
    f.tick();
    fs::remove_file(&target).expect("remove target");
    f.tick();
    assert_eq!(f.titles().len(), 2, "announced again after it dangles anew");
}

const REDIRECTED: &str = "Flash Git wrapper was redirected";

fn another_executable(f: &Fixture, name: &str) -> PathBuf {
    let path = f.home.join(name);
    fs::write(&path, b"#!/bin/sh\nexec /usr/bin/git \"$@\"\n").expect("write script");
    path
}

#[test]
fn a_wrapper_retargeted_to_another_executable_is_announced_once_until_it_is_put_back() {
    let mut f = fixture();
    f.tick();
    assert!(f.titles().is_empty(), "{:?}", f.titles());
    let other = another_executable(&f, "other-git");
    let wrapper = f.home.join("bin/git");
    fs::remove_file(&wrapper).expect("remove wrapper");
    std::os::unix::fs::symlink(&other, &wrapper).expect("retarget");
    f.tick();
    f.tick();
    assert_eq!(f.titles(), [REDIRECTED]);
    let said = f.seen.borrow()[0].1.clone();
    assert!(said.contains(&other.display().to_string()), "{said}");
    assert!(
        said.contains(&running_binary().display().to_string()),
        "{said}"
    );
    restore_wrapper(&f);
    f.tick();
    assert_eq!(f.titles().len(), 1, "nothing new once it is put back");
    let wrapper = f.home.join("bin/git");
    fs::remove_file(&wrapper).expect("remove again");
    std::os::unix::fs::symlink(&other, &wrapper).expect("retarget again");
    f.tick();
    assert_eq!(f.titles(), [REDIRECTED, REDIRECTED], "announced again");
}

#[test]
fn a_wrapper_replaced_by_a_regular_file_is_announced() {
    let mut f = fixture();
    let wrapper = f.home.join("bin/git");
    fs::remove_file(&wrapper).expect("remove wrapper");
    fs::copy(another_executable(&f, "other-git"), &wrapper).expect("copy over");
    f.tick();
    assert_eq!(f.titles(), [REDIRECTED]);
    assert!(
        f.seen.borrow()[0].1.contains("not a symlink"),
        "{:?}",
        f.seen.borrow()[0]
    );
}

#[test]
fn a_wrapper_that_reaches_the_running_binary_another_way_is_not_an_alert() {
    let mut f = fixture();
    let hop = f.home.join("hop");
    std::os::unix::fs::symlink(running_binary(), &hop).expect("hop");
    let wrapper = f.home.join("bin/git");
    fs::remove_file(&wrapper).expect("remove wrapper");
    std::os::unix::fs::symlink(Path::new("../hop"), &wrapper).expect("relative chain");
    f.tick();
    assert!(f.titles().is_empty(), "{:?}", f.titles());
}

#[test]
fn a_missing_wrapper_is_not_also_called_redirected() {
    let mut f = fixture();
    fs::remove_file(f.home.join("bin/git")).expect("remove wrapper");
    f.tick();
    assert_eq!(f.titles(), ["Flash Git wrapper is missing"]);
}

#[test]
fn a_stale_real_git_does_not_hide_a_redirected_wrapper() {
    let mut f = fixture();
    let wrapper = f.home.join("bin/git");
    fs::remove_file(&wrapper).expect("remove wrapper");
    std::os::unix::fs::symlink(another_executable(&f, "other-git"), &wrapper).expect("retarget");
    fs::write(f.home.join("real-git"), b"/definitely/missing/git\n").expect("stale real git");
    f.tick();
    let mut titles = f.titles();
    titles.sort();
    assert_eq!(titles, ["Flash Git wrapper is missing", REDIRECTED]);
}

const REPLACED: &str = "Flash Git wrapper was replaced and put back";
const SYSTEM_GONE: &str = "Flash system Git wrapper is gone";
const SYSTEM_REDIRECTED: &str = "Flash system Git wrapper was redirected";
const SYSTEM_REPLACED: &str = "Flash system Git wrapper was replaced and put back";

/// File timestamps tick coarsely, so a test that changes a file right after
/// reading it must wait for the clock to move on.
fn settle() {
    std::thread::sleep(Duration::from_millis(40));
}

fn put_other_wrapper_back_and_forth(wrapper: &Path, other: &Path) {
    fs::remove_file(wrapper).expect("remove wrapper");
    std::os::unix::fs::symlink(other, wrapper).expect("evil wrapper");
    fs::remove_file(wrapper).expect("remove evil wrapper");
    std::os::unix::fs::symlink(running_binary(), wrapper).expect("restore wrapper");
}

#[test]
fn a_wrapper_swapped_and_put_back_between_two_passes_is_announced_once() {
    let mut f = fixture();
    f.tick();
    settle();
    let other = another_executable(&f, "other-git");
    put_other_wrapper_back_and_forth(&f.home.join("bin/git"), &other);
    f.tick();
    f.tick();
    assert_eq!(f.titles(), [REPLACED]);
    settle();
    f.tick();
    assert_eq!(f.titles().len(), 1, "one swap is one notice");
}

#[test]
fn a_wrapper_moved_aside_and_moved_back_is_announced() {
    let mut f = fixture();
    f.tick();
    settle();
    let wrapper = f.home.join("bin/git");
    let aside = f.home.join("bin/git.orig");
    fs::rename(&wrapper, &aside).expect("move aside");
    std::os::unix::fs::symlink(another_executable(&f, "other-git"), &wrapper).expect("evil");
    fs::remove_file(&wrapper).expect("remove evil");
    fs::rename(&aside, &wrapper).expect("move back");
    f.tick();
    assert_eq!(f.titles(), [REPLACED]);
}

#[test]
fn an_untouched_wrapper_is_never_called_replaced() {
    let mut f = fixture();
    for _ in 0..4 {
        f.tick();
        settle();
    }
    assert!(f.titles().is_empty(), "{:?}", f.titles());
}

fn install_system_wrapper(f: &Fixture) -> PathBuf {
    let wrapper = f.system.join("git");
    std::os::unix::fs::symlink(running_binary(), &wrapper).expect("system wrapper");
    wrapper
}

#[test]
fn a_system_git_that_was_never_flash_is_left_alone() {
    let mut f = fixture();
    std::os::unix::fs::symlink(another_executable(&f, "their-git"), f.system.join("git"))
        .expect("their git");
    f.tick();
    fs::remove_file(f.system.join("git")).expect("they remove it");
    f.tick();
    assert!(f.titles().is_empty(), "{:?}", f.titles());
    assert!(!f.home.join("SYSTEM_WRAPPER").exists());
}

#[test]
fn a_system_wrapper_that_vanishes_is_announced_once_even_after_a_restart() {
    let mut f = fixture();
    let wrapper = install_system_wrapper(&f);
    f.tick();
    assert!(f.home.join("SYSTEM_WRAPPER").is_file(), "remembered");
    f.restart();
    fs::remove_file(&wrapper).expect("remove");
    f.tick();
    f.tick();
    assert_eq!(f.titles(), [SYSTEM_GONE]);
    f.restart();
    f.tick();
    assert!(f.titles().is_empty(), "said once, then forgotten");
}

#[test]
fn a_redirected_system_wrapper_is_announced_until_it_is_put_back() {
    let mut f = fixture();
    let wrapper = install_system_wrapper(&f);
    f.tick();
    settle();
    let other = another_executable(&f, "other-git");
    fs::remove_file(&wrapper).expect("remove");
    std::os::unix::fs::symlink(&other, &wrapper).expect("retarget");
    f.tick();
    f.tick();
    assert_eq!(f.titles(), [SYSTEM_REDIRECTED]);
    fs::remove_file(&wrapper).expect("remove");
    std::os::unix::fs::symlink(running_binary(), &wrapper).expect("restore");
    f.tick();
    fs::remove_file(&wrapper).expect("remove");
    std::os::unix::fs::symlink(&other, &wrapper).expect("retarget again");
    f.tick();
    assert_eq!(f.titles(), [SYSTEM_REDIRECTED, SYSTEM_REDIRECTED]);
}

#[test]
fn a_system_wrapper_that_dangles_is_announced() {
    let mut f = fixture();
    let hop = f.system.join("hop");
    std::os::unix::fs::symlink(running_binary(), &hop).expect("hop");
    std::os::unix::fs::symlink(&hop, f.system.join("git")).expect("wrapper via hop");
    f.tick();
    fs::remove_file(&hop).expect("break the chain");
    f.tick();
    assert_eq!(f.titles(), [SYSTEM_REDIRECTED]);
    assert!(
        f.seen.borrow()[0].1.contains("missing file"),
        "{:?}",
        f.seen.borrow()[0]
    );
}

#[test]
fn a_system_wrapper_swapped_and_put_back_is_announced() {
    let mut f = fixture();
    let wrapper = install_system_wrapper(&f);
    f.tick();
    settle();
    let other = another_executable(&f, "other-git");
    put_other_wrapper_back_and_forth(&wrapper, &other);
    f.tick();
    assert_eq!(f.titles(), [SYSTEM_REPLACED]);
}

#[test]
fn a_missing_registration_is_announced() {
    let mut f = fixture();
    let trust = f._temp.path().join("trust");
    fs::create_dir_all(&trust).expect("trust dir");
    let projects = vec![f.project()];
    f.alerts
        .tick(&f.home, Some(&trust), &projects, Instant::now());
    assert_eq!(f.titles(), ["Flash home registration problem"]);
    fs::write(trust.join("real-git"), b"x").expect("registered");
    // The trust dir is now itself a registered home, which is not this home.
    f.alerts
        .tick(&f.home, Some(&trust), &projects, Instant::now());
    assert_eq!(f.titles().len(), 1, "same condition is not repeated");
}

#[test]
fn daemon_detects_a_stale_saved_real_git_executable() {
    let mut f = fixture();
    f.tick();
    std::fs::write(f.home.join("real-git"), b"/definitely/missing/git\n")
        .expect("write stale Git path");
    f.tick();
    assert!(
        f.seen
            .borrow()
            .iter()
            .any(|(_, body)| body.contains("saved real Git executable")),
        "expected a warning for the stale saved Git path: {:?}",
        f.seen.borrow()
    );
}

#[path = "alerts_runs_tests.rs"]
mod runs_and_missed;

#[path = "alerts_hooks_tests.rs"]
mod hooks;

#[path = "alerts_agent_tests.rs"]
mod agent_hooks;
