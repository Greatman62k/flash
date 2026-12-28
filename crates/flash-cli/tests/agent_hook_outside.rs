#![forbid(unsafe_code)]

//! Files outside the home folder and every project are copied before a call
//! that may change them, and `flash home restore` brings them back.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde_json::json;

#[allow(dead_code)] // Only part of the shared fixtures is used here.
mod agent_hook_machine;
mod agent_hook_util;
mod common;
#[allow(dead_code)]
mod home_copies;

use home_copies::{Machine, blocked, flash, hook, machine, read, restore_all};

/// A folder beside the home folder, in no project.
fn elsewhere(machine: &Machine) -> PathBuf {
    let dir = machine.home.parent().expect("temp").join("elsewhere");
    fs::create_dir_all(&dir).expect("dir");
    dir.canonicalize().expect("real")
}

fn put(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    fs::write(&path, text).expect("write");
    path
}

#[test]
fn an_outside_file_is_copied_and_comes_back() {
    let machine = machine();
    let data = put(&elsewhere(&machine), "data.csv", "rows");
    let said = hook(&machine, "project", &format!("rm {}", data.display()));
    assert!(said.contains("Flash copied 1 file there"), "{said}");
    assert!(said.contains("outside your home folder"), "{said}");
    fs::remove_file(&data).expect("the command");

    let listed = flash(&machine, &["home"]);
    let id = listed.split_whitespace().next().expect("an id");
    let shown = flash(&machine, &["home", "show", &id[..12]]);
    assert_eq!(shown.trim(), data.display().to_string());
    restore_all(&machine);
    assert_eq!(read(&data), "rows");
}

#[test]
fn an_outside_folder_comes_back_with_its_modes() {
    let machine = machine();
    let dir = elsewhere(&machine);
    let deep = put(&dir, "a/b/run.sh", "#!/bin/sh");
    fs::set_permissions(&deep, fs::Permissions::from_mode(0o750)).expect("mode");
    hook(&machine, "project", &format!("rm -rf {}", dir.display()));
    fs::remove_dir_all(&dir).expect("the command");

    restore_all(&machine);
    assert_eq!(read(&deep), "#!/bin/sh");
    let mode = fs::metadata(&deep).expect("metadata").permissions().mode();
    assert_eq!(mode & 0o777, 0o750);
}

#[test]
fn an_outside_edit_is_copied() {
    let machine = machine();
    let data = put(&elsewhere(&machine), "conf.ini", "old");
    let input = json!({ "file_path": data, "content": "new" });
    let output = machine.claude("Write", &input);
    common::assert_success(&output);
    fs::write(&data, "new").expect("the edit");

    restore_all(&machine);
    assert_eq!(read(&data), "old");
}

/// One call changes both places: each keeps its own copy.
#[test]
fn home_and_outside_files_both_come_back() {
    let machine = machine();
    let data = put(&elsewhere(&machine), "data.csv", "rows");
    let notes = put(&machine.home, "notes.txt", "plan");
    let line = format!("rm ~/notes.txt {}", data.display());
    hook(&machine, "project", &line);
    fs::remove_file(&data).expect("the command");
    fs::remove_file(&notes).expect("the command");

    restore_all(&machine);
    assert_eq!(read(&data), "rows");
    assert_eq!(read(&notes), "plan");
}

#[test]
fn only_the_asked_outside_file_is_put_back() {
    let machine = machine();
    let dir = elsewhere(&machine);
    let one = put(&dir, "one", "1");
    let two = put(&dir, "two", "2");
    let line = format!("rm {} {}", one.display(), two.display());
    hook(&machine, "project", &line);
    fs::remove_file(&one).expect("the command");
    fs::remove_file(&two).expect("the command");

    let listed = flash(&machine, &["home"]);
    let id = listed.split_whitespace().next().expect("an id");
    let path = one.to_str().expect("utf-8");
    flash(&machine, &["home", "restore", id, path, "--yes"]);
    assert_eq!(read(&one), "1");
    assert!(!two.exists());
}

/// A folder holding the home folder is not copied whole, and this is said.
#[test]
fn a_folder_too_broad_to_copy_is_said_and_not_copied() {
    let machine = machine();
    let above = machine
        .home
        .parent()
        .expect("temp")
        .canonicalize()
        .expect("real");
    put(&elsewhere(&machine), "data.csv", "rows");
    let said = hook(
        &machine,
        "project",
        &format!("python3 tidy.py {}", above.display()),
    );
    assert!(said.contains("made no copy"), "{said}");
    assert!(!said.contains("Flash copied"), "{said}");
}

#[test]
fn an_outside_file_over_the_limit_is_named() {
    let machine = machine();
    let dir = elsewhere(&machine);
    put(&dir, "small", "s");
    let big = fs::File::create(dir.join("big.bin")).expect("create");
    big.set_len(51 * 1024 * 1024).expect("size");
    let said = hook(&machine, "project", &format!("rm -r {}", dir.display()));
    assert!(said.contains("Flash copied 1 file there"), "{said}");
    assert!(said.contains("big.bin (over 50 MiB)"), "{said}");
}

#[test]
fn an_agent_may_not_remove_the_outside_copies() {
    let machine = machine();
    let data = put(&elsewhere(&machine), "data.csv", "rows");
    hook(&machine, "project", &format!("rm {}", data.display()));
    assert!(machine.flash_home.join("outside-files").is_dir());
    let output = machine.shell(&machine.line("rm -rf {flash}/outside-files"));
    assert!(blocked(&output), "{}", common::stderr(&output));
}

#[test]
fn purge_removes_the_outside_copies() {
    let machine = machine();
    let data = put(&elsewhere(&machine), "data.csv", "rows");
    hook(&machine, "project", &format!("rm {}", data.display()));
    assert!(machine.flash_home.join("outside-files").is_dir());
    flash(&machine, &["uninstall", "--purge", "--yes"]);
    assert!(!machine.flash_home.join("outside-files").exists());
}
