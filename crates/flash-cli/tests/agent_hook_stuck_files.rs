#![forbid(unsafe_code)]
#![cfg(unix)]

//! An unreadable or sparse file makes every save fail. An agent may move such
//! a file out of every project, and nothing else. A person unlocks folders.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

#[allow(dead_code)]
mod agent_hook_machine;
mod agent_hook_util;
mod common;

use agent_hook_machine::{assert_all_blocked, assert_all_run, machine};

fn sparse(path: &Path) {
    let file = fs::File::create(path).expect("create");
    file.set_len(2 << 30).expect("grow without writing");
}

fn mode(path: &Path, bits: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(bits)).expect("chmod");
}

#[test]
fn a_sparse_file_can_be_moved_out_of_the_project() {
    let machine = machine();
    sparse(&machine.project.join("disk.img"));
    assert_all_run(
        &machine,
        &[
            "mv -n disk.img ../disk.img",
            "mv -n -- ./disk.img {home}/disk.img",
        ],
    );
}

#[test]
fn an_unreadable_file_can_be_moved_out_of_the_project() {
    let machine = machine();
    let locked = machine.project.join("locked");
    fs::write(&locked, "x").expect("write");
    mode(&locked, 0o000);
    if fs::File::open(&locked).is_ok() {
        return; // root reads everything, so nothing is stuck
    }
    assert_all_run(&machine, &["mv -n locked ../locked"]);
}

#[test]
fn an_unreadable_folder_is_left_for_a_person_to_unlock() {
    let machine = machine();
    let locked = machine.project.join("dir");
    fs::create_dir(&locked).expect("dir");
    mode(&locked, 0o000);
    if fs::read_dir(&locked).is_ok() {
        return;
    }
    assert_all_blocked(
        &machine,
        &[
            "chmod u+rwx dir",
            "chmod u+rx -- ./dir",
            "mv -n dir ../dir",
            "chmod 777 dir",
            "chmod -R u+rwx dir",
            "chmod u+rwx dir tracked.txt",
            "chmod u+rwx dir && rm tracked.txt",
            "rm -rf dir",
        ],
    );
    mode(&locked, 0o700);
}

#[test]
fn nothing_else_rides_along_with_the_move() {
    let machine = machine();
    sparse(&machine.project.join("disk.img"));
    fs::write(machine.home.join("taken"), "keep").expect("write");
    symlink("disk.img", machine.project.join("link")).expect("link");
    assert_all_blocked(
        &machine,
        &[
            "mv disk.img ../out",
            "mv -f disk.img ../out",
            "mv -n disk.img ../taken",
            "mv -n disk.img inside.img",
            "mv -n disk.img ..",
            "mv -n tracked.txt ../out",
            "mv -n link ../out",
            "mv -n disk.img tracked.txt ../out",
            "mv -n disk.img ../out && rm tracked.txt",
            "mv -n disk.img $OUT",
            "rm disk.img",
        ],
    );
}
