#![forbid(unsafe_code)]

//! A `flash` command that weakens protection is refused when the line builds
//! the word as it runs, not only when the word is written out.

use std::fs;

#[allow(dead_code)]
mod agent_hook_machine;
mod agent_hook_util;
mod common;

use agent_hook_machine::{assert_all_blocked, assert_all_run, machine};

#[test]
fn a_weakening_word_built_while_the_line_runs_is_refused() {
    let machine = machine();
    assert_all_blocked(
        &machine,
        &[
            "F=off; flash $F",
            "F=off; flash \"${F}\"",
            "export F=off; flash $F",
            "C=allow-once; flash \"$C\"",
            "F=flash; $F off",
            "F={exe}; \"$F\" off",
            "flash $(echo off)",
            "flash `echo off`",
            "echo off | xargs flash",
            "bash -c 'F=off; flash $F'",
            "F='flash off'; $F",
            "echo off | xargs -I{} flash {}",
        ],
    );
}

#[test]
fn an_agent_may_not_set_a_size_limit() {
    let machine = machine();
    assert_all_blocked(
        &machine,
        &[
            "flash limit 1KiB",
            "flash limit 500GiB",
            "F=limit; flash $F 1",
            "flash limit --remove",
        ],
    );
}

#[test]
fn ordinary_flash_commands_still_run() {
    let machine = machine();
    fs::write(machine.project.join("notes"), "n").expect("write");
    assert_all_run(
        &machine,
        &[
            "flash status",
            "flash --version",
            "flash limit",
            "flash limit --help",
            "flash checkpoint",
            "flash log \"$FILE\"",
            "flash restore \"$ID\" --to /tmp/out",
            "F=log; flash $F",
            "$SERVICE off",
            "echo off | xargs echo",
        ],
    );
}
