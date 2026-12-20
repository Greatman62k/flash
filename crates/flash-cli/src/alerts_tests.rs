use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use tempfile::{TempDir, tempdir};

use super::*;

type Seen = Rc<RefCell<Vec<(String, String)>>>;

struct Fixture {
    _temp: TempDir,
    home: PathBuf,
    vault: PathBuf,
    workspace: PathBuf,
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
    fs::write(home.join("bin/git"), b"").expect("wrapper");
    fs::write(home.join("real-git"), b"/usr/bin/git\n").expect("real-git");
    let seen: Seen = Rc::default();
    let sink_seen = Rc::clone(&seen);
    let alerts = Alerts::with_sink(Box::new(move |title, body| {
        sink_seen
            .borrow_mut()
            .push((title.to_string(), body.to_string()));
    }));
    Fixture {
        _temp: temp,
        home,
        vault,
        workspace,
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
        let projects = vec![self.project()];
        self.alerts
            .tick(&self.home, None, &projects, Instant::now());
    }

    fn titles(&self) -> Vec<String> {
        self.seen.borrow().iter().map(|(t, _)| t.clone()).collect()
    }
}

fn body(path: &Path) -> String {
    path.display().to_string()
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
    fs::write(f.home.join("bin/git"), b"").expect("restore");
    f.tick();
    fs::remove_file(f.home.join("real-git")).expect("remove real-git");
    f.tick();
    assert_eq!(f.titles().len(), 2);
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
