#![forbid(unsafe_code)]

//! `flash on` is the explicit "protect this project now" command. When a
//! project was already enrolled by its first guarded command, the vault has a
//! head, but files added afterwards (including files the timeline skips, such
//! as very large ones) are not in any snapshot until a checkpoint runs.

mod common;

use std::fs;

use common::{assert_success, machine, new_repo, stdout};
use flash_cli::project::vault_path;
use flash_engine::history::history;
use flash_engine::{Vault, restore_to_new_dir};

#[test]
fn flash_on_after_auto_enrollment_saves_a_baseline_of_the_current_workspace() {
    let m = machine();
    let fresh = m.temp.path().join("auto-enrolled");
    new_repo(&fresh);

    // The first guarded command enrolls the project and saves a guard snapshot.
    let guard = m.guard_in(&fresh, &["clean", "-fd"]);
    assert_success(&guard);

    // A file added without another guarded command is not in that guard snapshot.
    fs::write(fresh.join("late.bin"), b"late file content").expect("write late file");

    // No daemon runs here, so `flash on` saves the baseline and exits 1.
    let on = m.flash_in(&fresh, "none", &["on"]);
    assert!(
        stdout(&on).contains("baseline saved"),
        "flash on did not save a baseline: {}",
        stdout(&on)
    );

    let vault = Vault::open(&vault_path(&m.home, &fresh).expect("vault path")).expect("open vault");
    let entries = history(&vault).expect("history");
    let latest = entries.first().expect("snapshot").id;
    let restored = m.temp.path().join("restored-late");
    restore_to_new_dir(&vault, latest, &restored).expect("restore latest snapshot");
    assert_eq!(
        fs::read(restored.join("late.bin")).expect("late.bin restored"),
        b"late file content"
    );
}
