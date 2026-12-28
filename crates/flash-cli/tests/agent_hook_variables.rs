#![forbid(unsafe_code)]

//! A name the shell fills in (`$name`, `$(cmd)`) could be any entry of the
//! folder spelled before it, so those entries are copied first.

use std::fs;

#[allow(dead_code)] // Only part of the shared fixtures is used here.
mod agent_hook_machine;
mod agent_hook_util;
mod common;
#[allow(dead_code)]
mod home_copies;

use home_copies::{Machine, hook, machine, read, restore_all};

fn documents() -> Machine {
    let machine = machine();
    for (name, text) in [
        ("Documents/notes.txt", "plan"),
        ("Documents/photo.jpg", "jpg"),
        ("Documents/old/drafts/d.txt", "draft"),
        ("Music/song", "la"),
        ("loose", "loose"),
    ] {
        let path = machine.home.join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        fs::write(path, text).expect("write");
    }
    machine
}

/// Run the hook on `line`, remove `lost` as the command would, and restore.
fn comes_back(cwd: &str, line: &str, lost: &str, text: &str) {
    let machine = documents();
    let said = hook(&machine, cwd, line);
    assert!(said.contains("Flash copied"), "{line}: {said}");
    let lost = machine.home.join(lost);
    fs::remove_file(&lost).expect("the command");
    restore_all(&machine);
    assert_eq!(read(&lost), text, "{line}");
}

#[test]
fn a_name_in_a_variable_copies_what_it_could_name() {
    for (cwd, line) in [
        ("project", "rm ~/Documents/$name"),
        ("project", "rm \"$HOME/Documents/${name}\""),
        ("project", "name=notes.txt; rm ~/Documents/$name"),
        ("project", "for f in a b; do rm ~/Documents/$f; done"),
        ("project", "rm -rf ~/Documents/\"$1\""),
        ("project", "echo new > ~/Documents/$name"),
        ("Documents", "rm ./$name"),
        ("", "rm Documents/$name"),
    ] {
        comes_back(cwd, line, "Documents/notes.txt", "plan");
    }
}

#[test]
fn a_name_from_a_command_copies_what_it_could_name() {
    for line in [
        "rm ~/Documents/$(cat list)",
        "rm \"$HOME/Documents/$(head -1 list)\"",
        "rm ~/Documents/`cat list`",
    ] {
        comes_back("project", line, "Documents/notes.txt", "plan");
    }
}

#[test]
fn a_folder_in_a_variable_is_followed_to_what_is_below_it() {
    comes_back(
        "project",
        "rm -rf ~/Documents/$year/drafts",
        "Documents/old/drafts/d.txt",
        "draft",
    );
}

#[test]
fn the_spelled_parts_of_the_name_narrow_the_copy() {
    let machine = documents();
    let said = hook(&machine, "project", "rm ~/Documents/$name.txt");
    assert!(said.contains("Flash copied 1 file there"), "{said}");
}

#[test]
fn a_variable_outside_the_home_folder_is_copied_too() {
    let machine = machine();
    let dir = machine.home.parent().expect("temp").join("elsewhere");
    fs::create_dir_all(&dir).expect("dir");
    fs::write(dir.join("data.csv"), "rows").expect("write");
    let said = hook(&machine, "project", &format!("rm {}/$name", dir.display()));
    assert!(said.contains("Flash copied 1 file there"), "{said}");
}

/// In the home folder or a system folder a bare variable could be anything,
/// and copying every folder there on each call would not be worth it.
#[test]
fn a_bare_variable_in_a_broad_folder_copies_no_subfolders() {
    for line in ["rm ~/$name", "rm -rf /tmp/$name"] {
        copies_no_subfolders(documents(), line);
    }
}

/// The shell may spell the home folder through a link, as with the temporary
/// folder on macOS. It is just as broad then.
#[test]
fn a_home_folder_behind_a_link_is_still_broad() {
    let mut machine = documents();
    let link = machine.home.with_file_name("home-link");
    std::os::unix::fs::symlink(&machine.home, &link).expect("link");
    machine.home = link;
    copies_no_subfolders(machine, "rm ~/$name");
}

fn copies_no_subfolders(machine: Machine, line: &str) {
    let said = hook(&machine, "project", line);
    assert!(
        said.contains("cannot be undone") || said.contains("flash home"),
        "{said}"
    );
    fs::remove_file(machine.home.join("Music/song")).expect("command");
    let listed = home_copies::flash(&machine, &["home"]);
    for id in listed.split_whitespace().filter(|word| word.len() == 64) {
        let shown = home_copies::flash(&machine, &["home", "show", id]);
        assert!(!shown.contains("song"), "{line}: {shown}");
    }
}

/// `$` at the end of a pattern is an anchor, not a variable.
#[test]
fn a_dollar_that_is_no_variable_copies_nothing_more() {
    let machine = documents();
    let said = hook(&machine, "project", "rm ~/Documents/photo$");
    assert!(!said.contains("Flash copied"), "{said}");
}

#[test]
fn a_link_a_variable_could_name_comes_back_as_a_link() {
    let machine = documents();
    let link = machine.home.join("Documents/latest");
    std::os::unix::fs::symlink("notes.txt", &link).expect("link");
    hook(&machine, "project", "rm ~/Documents/$name");
    fs::remove_file(&link).expect("the command");
    restore_all(&machine);
    assert_eq!(
        fs::read_link(&link).expect("a link"),
        std::path::Path::new("notes.txt")
    );
}

/// A value holding `/` can reach below a name that matches nothing here.
#[test]
fn a_variable_pattern_that_matches_nothing_is_still_said() {
    let machine = documents();
    let said = hook(&machine, "project", "rm ~/Documents/$x-gone");
    assert!(
        said.contains("no Flash snapshot covers ~/Documents"),
        "{said}"
    );
}
