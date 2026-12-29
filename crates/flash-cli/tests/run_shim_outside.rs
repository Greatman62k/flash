#![forbid(unsafe_code)]
#![cfg(unix)]

//! Under `flash run`, `rm` copies a file that is in no project before it goes,
//! as the agent hooks do.

use std::fs;
use std::os::unix::process::CommandExt;
use std::process::{Command, Output};

mod common;

use common::{Machine, assert_success, machine, make_fifo, stdout};

fn shim(m: &Machine, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .arg0("rm")
        .current_dir(&m.workspace)
        .env_clear()
        .env("HOME", m.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_TRUST_DIR", &m.home)
        .args(args)
        .output()
        .expect("run rm shim")
}

#[test]
fn a_home_file_outside_every_project_can_be_put_back() {
    let m = machine();
    // `flash setup` leaves this; nothing is copied without it.
    fs::write(m.home.join("SETUP"), "test\n").expect("setup marker");
    let loose = m.temp.path().join("loose.txt");
    fs::write(&loose, "keep me").expect("write");

    assert_success(&shim(&m, &[loose.to_str().expect("utf8")]));
    assert!(!loose.exists());

    let list = m.flash("none", &["home"]);
    let id = stdout(&list)
        .split_whitespace()
        .next()
        .expect("a copy is listed")
        .to_string();
    assert_success(&m.flash("y", &["home", "restore", &id, "--yes"]));
    assert_eq!(fs::read_to_string(&loose).expect("restored"), "keep me");
}

#[test]
fn a_fifo_in_a_project_can_be_removed() {
    let m = machine();
    let pipe = m.path("pipe");
    make_fifo(&pipe);
    assert_success(&shim(&m, &["pipe"]));
    assert!(!pipe.exists());
}
