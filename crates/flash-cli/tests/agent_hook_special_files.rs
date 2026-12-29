#![forbid(unsafe_code)]
#![cfg(unix)]

//! A FIFO or socket makes every save fail. The block message says to remove
//! it, so a command that does only that must be able to run.

use std::os::unix::net::UnixListener;

#[allow(dead_code)]
mod agent_hook_machine;
mod agent_hook_util;
mod common;

use agent_hook_machine::{assert_all_blocked, assert_all_run, machine};

#[test]
fn a_fifo_can_be_removed_by_a_plain_rm() {
    let machine = machine();
    common::make_fifo(&machine.project.join("pipe"));
    assert_all_run(
        &machine,
        &[
            "rm pipe",
            "rm -f ./pipe",
            "rm -- pipe",
            "/bin/rm {home}/project/pipe",
            "unlink pipe",
        ],
    );
}

#[test]
fn a_socket_can_be_removed_by_a_plain_rm() {
    let machine = machine();
    let _socket = UnixListener::bind(machine.project.join("s.sock")).expect("socket");
    assert_all_run(&machine, &["rm s.sock"]);
}

#[test]
fn nothing_else_rides_along_with_the_removal() {
    let machine = machine();
    common::make_fifo(&machine.project.join("pipe"));
    assert_all_blocked(
        &machine,
        &[
            "rm pipe tracked.txt",
            "rm -r pipe",
            "rm pipe && rm tracked.txt",
            "rm pipe; : > tracked.txt",
            "rm pipe > tracked.txt",
            "rm pipe $(cat tracked.txt)",
            "rm pip*",
            "rm $P",
            "mv pipe tracked.txt",
        ],
    );
}
