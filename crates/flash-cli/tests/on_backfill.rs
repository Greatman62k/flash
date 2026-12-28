#![forbid(unsafe_code)]

//! `flash on` with a background service: source first, the rest later, and
//! said plainly while it is unfinished.

mod common;

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use common::{Machine, assert_success, machine, new_repo, stderr, stdout};
use flash_cli::project::vault_path;

/// A heartbeat as a running service writes it, without running one.
fn heartbeat(m: &Machine, extra: &str) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_millis();
    let contents = format!("pid=1\nupdated_ms={now}\n{extra}");
    fs::write(m.home.join("DAEMON"), contents).expect("heartbeat");
}

/// `flash on` without waiting for a watcher that no test runs.
fn flash_on(m: &Machine, repo: &std::path::Path) -> std::process::Output {
    m.flash_in_with(repo, "none", &["on"], |command| {
        command.env("FLASH_ON_WAIT_MS", "100");
    })
}

fn project_with_dependencies(m: &Machine) -> std::path::PathBuf {
    let repo = m.temp.path().join("app");
    new_repo(&repo);
    fs::create_dir_all(repo.join("node_modules/x")).expect("dirs");
    fs::write(repo.join("node_modules/x/index.js"), b"library").expect("write");
    repo
}

#[test]
fn flash_on_says_dependencies_are_still_to_copy_until_a_checkpoint_saves_them() {
    let m = machine();
    let repo = project_with_dependencies(&m);
    let mark = vault_path(&m.home, &repo).expect("vault").join("BACKFILL");

    heartbeat(&m, "backfill=1\n");
    let on = flash_on(&m, &repo);
    assert!(
        stdout(&on).contains("source saved; still copying"),
        "{}",
        stdout(&on)
    );
    assert!(mark.is_file());

    let status = m.flash_in(&repo, "none", &["status"]);
    assert!(
        stdout(&status).contains("dependencies and build output are not saved yet"),
        "{}",
        stdout(&status)
    );

    assert_success(&m.flash_in(&repo, "none", &["checkpoint"]));
    assert!(!mark.exists());
    let status = m.flash_in(&repo, "none", &["status"]);
    assert!(
        !stdout(&status).contains("not saved yet"),
        "{}",
        stdout(&status)
    );
}

#[test]
fn flash_on_saves_everything_at_once_under_a_service_that_cannot_finish() {
    let m = machine();
    let repo = project_with_dependencies(&m);
    let mark = vault_path(&m.home, &repo).expect("vault").join("BACKFILL");

    heartbeat(&m, "");
    let on = flash_on(&m, &repo);

    assert!(!stdout(&on).contains("still copying"), "{}", stdout(&on));
    assert!(!mark.exists());
}

#[test]
fn status_counts_the_files_copied_so_far() {
    let m = machine();
    let repo = project_with_dependencies(&m);
    heartbeat(&m, "backfill=1\n");
    flash_on(&m, &repo);
    let vault = vault_path(&m.home, &repo).expect("vault");
    fs::write(vault.join("BACKFILL_COUNT"), "12000 42000").expect("count");

    heartbeat(&m, "backfill=1\n");
    let status = m.flash_in(&repo, "none", &["status"]);

    assert!(
        stdout(&status).contains("(12,000 of 42,000 files)"),
        "{}",
        stdout(&status)
    );
}

#[test]
fn a_long_checkpoint_and_guarded_command_report_on_stderr() {
    let m = machine();
    let repo = project_with_dependencies(&m);
    heartbeat(&m, "");
    flash_on(&m, &repo);
    for index in 0..300 {
        fs::write(repo.join(format!("file{index}")), b"changed").expect("write");
    }
    let at_once = |command: &mut std::process::Command| {
        command.env("FLASH_PROGRESS_MS", "0");
    };

    let checkpoint = m.flash_in_with(&repo, "none", &["checkpoint"], at_once);

    assert_success(&checkpoint);
    let said = stderr(&checkpoint);
    assert!(said.contains("flash: saving the checkpoint"), "{said}");
    assert!(said.contains("flash: snapshot saved"), "{said}");
    assert!(!stdout(&checkpoint).contains("saving the checkpoint"));

    let quiet = m.flash_in(&repo, "none", &["checkpoint"]);
    assert!(
        !stderr(&quiet).contains("snapshot saved"),
        "{}",
        stderr(&quiet)
    );
}
