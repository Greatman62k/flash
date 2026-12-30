#![forbid(unsafe_code)]
#![cfg(unix)]

//! A project whose vault was deleted is not one Flash never protected. The
//! agent and the person are both told the saved history is missing.

use std::fs;
use std::process::{Command, Output};

#[allow(dead_code)]
mod agent_hook_machine;
mod agent_hook_util;
mod common;

use agent_hook_machine::{Machine, blocked, machine};

const LOST: &str = "the earlier history is lost";

fn flash(machine: &Machine, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&machine.project)
        .env_clear()
        .env("HOME", &machine.home)
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_HOME", &machine.flash_home)
        .env("FLASH_TRUST_DIR", &machine.trust_dir)
        .args(args)
        .output()
        .expect("run flash")
}

fn all_of(output: &Output) -> String {
    format!("{}{}", common::stdout(output), common::stderr(output))
}

/// A protected project whose vaults are then removed, as a script would.
fn lost() -> Machine {
    let machine = machine();
    common::assert_success(&machine.shell("touch new.txt"));
    fs::remove_dir_all(machine.flash_home.join("projects")).expect("remove vaults");
    machine
}

#[test]
fn a_read_only_agent_command_says_the_history_is_lost() {
    let machine = lost();
    for line in ["git status", "ls"] {
        let output = machine.shell(line);
        common::assert_success(&output);
        let said = common::stdout(&output);
        assert!(said.contains(LOST), "{line}: {said}");
    }
}

#[test]
fn the_persons_commands_say_the_history_is_lost() {
    let machine = lost();
    for args in [
        &["log"][..],
        &["undo"],
        &["restore", "--at", "1m"],
        &["status"],
        &["status", "--json"],
    ] {
        let said = all_of(&flash(&machine, args));
        assert!(said.contains(LOST), "{args:?}: {said}");
    }
}

#[test]
fn a_project_never_protected_is_not_said_to_have_lost_history() {
    let machine = machine();
    for args in [&["log"][..], &["undo"], &["status"]] {
        let said = all_of(&flash(&machine, args));
        assert!(said.contains("not protected"), "{args:?}: {said}");
        assert!(!said.contains(LOST), "{args:?}: {said}");
    }
}

/// The whole data folder goes, records and all, and the next command starts a
/// new vault. Only the shell start-up files still say there was an old one.
#[test]
fn a_deleted_data_folder_is_said_until_setup_and_on_run_again() {
    let machine = machine();
    common::assert_success(&machine.shell("touch new.txt"));
    for dir in [&machine.flash_home, &machine.trust_dir] {
        fs::remove_dir_all(dir).expect("remove data");
        fs::create_dir_all(dir).expect("empty dir");
    }

    for line in ["ls", "git status"] {
        let said = common::stdout(&machine.shell(line));
        assert!(said.contains(LOST), "{line}: {said}");
    }
    for args in [&["log"][..], &["undo"], &["status"]] {
        let said = all_of(&flash(&machine, args));
        assert!(said.contains(LOST), "{args:?}: {said}");
    }

    let setup = agent_hook_util::run_flash(
        &machine.home,
        &machine.flash_home,
        &machine.trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    // The note beside the data folder outlives setup: this project's history is
    // still gone, until the person starts it a new vault.
    let said = common::stdout(&machine.shell("ls"));
    assert!(said.contains(LOST), "{said}");
    // No watcher runs here, so `on` does not exit 0; its message is the check.
    let on = all_of(&flash(&machine, &["on"]));
    assert!(on.contains("a new one was created"), "{on}");
    let said = common::stdout(&machine.shell("ls"));
    assert!(!said.contains(LOST), "{said}");
}

/// A script removes the vaults, the records and the notes beside the data
/// folder, and leaves the rest of the data folder.
#[test]
fn deleting_the_vaults_and_both_records_is_still_said() {
    let machine = lost();
    fs::remove_dir_all(machine.flash_home.join("enrolled")).expect("remove records");
    let mut notes = machine.trust_dir.clone().into_os_string();
    notes.push("-enrolled");
    fs::remove_dir_all(notes).expect("remove notes");

    let said = common::stdout(&machine.shell("ls"));
    assert!(said.contains(LOST), "ls: {said}");
    for args in [&["log"][..], &["undo"], &["status"]] {
        let said = all_of(&flash(&machine, args));
        assert!(said.contains(LOST), "{args:?}: {said}");
    }
    // A guarded command does not start a new vault by itself.
    assert!(blocked(&machine.shell("git checkout -q .")));

    let on = all_of(&flash(&machine, &["on"]));
    assert!(on.contains("a new one was created"), "{on}");
    let said = common::stdout(&machine.shell("ls"));
    assert!(!said.contains(LOST), "{said}");
}

/// Every note Flash made goes with a purge, so the data folder can go too.
#[test]
fn a_purge_leaves_no_data_folder() {
    let machine = machine();
    common::assert_success(&machine.shell("touch new.txt"));
    let purge = agent_hook_util::run_flash(
        &machine.home,
        &machine.flash_home,
        &machine.trust_dir,
        "y\n",
        &["uninstall", "--purge"],
    );
    common::assert_success(&purge);
    assert!(!machine.flash_home.exists(), "{}", all_of(&purge));
}
