#![forbid(unsafe_code)]

//! A project Flash enrolled whose vault has vanished must not be quietly
//! re-enrolled by the next guarded command: that command would run with the
//! earlier history gone and nothing said at the point of use. A project Flash
//! never saw is still enrolled by its first guarded command.

mod common;

use std::fs;

use common::{Machine, assert_success, machine, new_repo, stderr, stdout};
use flash_cli::enrolled;

fn delete_vault(m: &Machine) {
    fs::remove_dir_all(m.vault_root()).expect("delete vault");
}

#[test]
fn a_deleted_vault_of_an_enrolled_project_blocks_a_guarded_command() {
    let m = machine();
    delete_vault(&m);
    let scratch = m.write("scratch.txt", "work that clean would delete");
    let output = m.guard(&["clean", "-fd"]);
    let err = stderr(&output);
    assert!(!output.status.success(), "{err}");
    assert!(err.contains("BLOCKED git clean -fd"), "{err}");
    assert!(
        err.contains(&m.vault_root().display().to_string()),
        "the message names the vault path: {err}"
    );
    assert!(err.contains("history"), "{err}");
    assert!(scratch.exists(), "the command must not have run");
    assert!(!m.vault_root().exists(), "no new vault may be made quietly");
}

#[test]
fn the_vanished_vault_block_tells_a_caller_without_a_terminal_to_ask_the_user() {
    let m = machine();
    delete_vault(&m);
    m.write("scratch.txt", "x");
    let err = stderr(&m.guard(&["clean", "-fd"]));
    assert!(err.contains("tell the user"), "{err}");
    assert!(err.contains("flash on"), "{err}");
    assert!(
        !err.contains("allow-once"),
        "allow-once cannot apply: {err}"
    );
    assert!(!err.contains("flash off"), "{err}");
}

#[test]
fn safe_commands_still_run_when_the_vault_is_gone() {
    let m = machine();
    delete_vault(&m);
    assert_success(&m.guard(&["status", "--short"]));
    assert!(!m.vault_root().exists());
}

#[test]
fn a_project_flash_never_saw_is_still_enrolled_by_its_first_guarded_command() {
    let m = machine();
    let fresh = m.temp.path().join("fresh");
    new_repo(&fresh);
    fs::write(fresh.join("scratch.txt"), b"x").expect("write scratch");
    let output = m.guard_in(&fresh, &["clean", "-fd"]);
    assert_success(&output);
    let vault = flash_cli::project::vault_path(&m.home, &fresh).expect("vault path");
    assert!(
        vault.is_dir(),
        "the first guarded command enrols the project"
    );
    assert!(enrolled::exists(&m.home, &fresh).expect("read record"));
    let log = fs::read_to_string(m.home.join("events.log")).unwrap_or_default();
    assert!(log.contains("auto-enroll"), "{log}");

    // Once enrolled that way, a vanished vault is noticed too.
    fs::remove_dir_all(&vault).expect("delete vault");
    fs::write(fresh.join("scratch2.txt"), b"y").expect("write scratch");
    let second = m.guard_in(&fresh, &["clean", "-fd"]);
    assert!(!second.status.success(), "{}", stderr(&second));
    assert!(fresh.join("scratch2.txt").exists());
}

#[test]
fn a_project_enrolled_before_records_existed_is_covered_after_one_guarded_command() {
    let m = machine();
    let record = enrolled::record_path(&m.home, &m.workspace).expect("record path");
    fs::remove_file(&record).expect("simulate an enrolment from an older version");
    m.write("scratch.txt", "x");
    assert_success(&m.guard(&["clean", "-fd"]));
    assert!(record.is_file(), "the guard fills in the missing record");

    delete_vault(&m);
    m.write("scratch2.txt", "y");
    let output = m.guard(&["clean", "-fd"]);
    assert!(!output.status.success(), "{}", stderr(&output));
    assert!(m.path("scratch2.txt").exists());
}

#[test]
fn flash_on_makes_a_new_vault_and_says_the_old_history_is_gone() {
    let m = machine();
    delete_vault(&m);
    // No daemon runs here, so `on` exits 1 after saving the baseline.
    let output = m.flash("none", &["on"]);
    let text = format!("{}{}", stdout(&output), stderr(&output));
    assert!(m.vault_root().is_dir(), "{text}");
    assert!(
        text.contains("earlier history"),
        "`flash on` says what was lost: {text}"
    );

    m.write("scratch.txt", "x");
    assert_success(&m.guard(&["clean", "-fd"]));
    assert!(
        m.snapshots()
            .iter()
            .any(|entry| entry.snapshot.kind == flash_engine::SnapshotKind::Guard),
        "the command is checkpointed again"
    );
}

#[test]
fn flash_on_for_a_project_whose_vault_never_vanished_prints_no_loss_notice() {
    let m = machine();
    let output = m.flash("none", &["on"]);
    let text = format!("{}{}", stdout(&output), stderr(&output));
    assert!(!text.contains("earlier history"), "{text}");
}
