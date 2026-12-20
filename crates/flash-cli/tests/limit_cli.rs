#![forbid(unsafe_code)]
#![cfg(unix)]

//! `flash limit` shows, sets and removes a vault's size limit. Setting a limit
//! where there was none, or a lower one, only makes Flash stricter and needs no
//! confirmation. Raising or removing a limit lifts a block, so like
//! `flash allow-once` it needs a person at a terminal and is logged.

mod common;

use std::fs;

use common::{assert_success, machine, stderr, stdout};

const GIB: u64 = 1024 * 1024 * 1024;

fn limit_file(m: &common::Machine) -> std::path::PathBuf {
    m.vault_root().join("MAX_BYTES")
}

fn text(output: &std::process::Output) -> String {
    format!("{}{}", stdout(output), stderr(output))
}

#[test]
fn setting_a_first_limit_needs_no_confirmation_and_is_enforced() {
    let m = machine();
    let scratch = m.write("scratch.txt", "scratch");

    assert_success(&m.flash("none", &["limit", "1"]));

    assert_eq!(fs::read_to_string(limit_file(&m)).expect("limit"), "1\n");
    let output = m.guard(&["clean", "-fd"]);
    assert!(!output.status.success(), "{}", stderr(&output));
    assert!(scratch.exists(), "Git must not have run");
}

#[test]
fn sizes_take_binary_units_and_plain_bytes() {
    let m = machine();
    for (arg, bytes) in [
        ("5368709120", 5 * GIB),
        ("5GiB", 5 * GIB),
        ("5g", 5 * GIB),
        ("5 GiB", 5 * GIB),
        ("512MiB", 512 * 1024 * 1024),
        ("64k", 64 * 1024),
        ("2TiB", 2 * 1024 * GIB),
    ] {
        // Lowering needs no confirmation, so go through a very large value first.
        fs::write(limit_file(&m), "99999999999999999").expect("reset");
        let output = m.flash("none", &["limit", arg]);
        assert_success(&output);
        assert_eq!(
            fs::read_to_string(limit_file(&m)).expect("limit"),
            format!("{bytes}\n"),
            "{arg}"
        );
    }
}

#[test]
fn sizes_that_are_not_clear_are_refused_and_change_nothing() {
    let m = machine();
    fs::write(limit_file(&m), "1000\n").expect("existing limit");
    for arg in [
        "0",
        "abc",
        "-1",
        "10GB",
        "10MB",
        "1.5G",
        "",
        "G",
        "99999999999999999999TiB",
    ] {
        let output = m.flash("y", &["limit", arg]);
        assert!(!output.status.success(), "{arg:?} should fail");
        assert_eq!(
            fs::read_to_string(limit_file(&m)).expect("limit"),
            "1000\n",
            "{arg:?} must change nothing"
        );
    }
}

#[test]
fn a_size_in_decimal_units_is_explained_not_guessed() {
    let m = machine();
    let output = m.flash("y", &["limit", "10GB"]);
    let message = text(&output);
    assert!(message.contains("GiB"), "{message}");
    assert!(!limit_file(&m).exists());
}

#[test]
fn showing_the_limit_says_when_there_is_none_and_what_it_is_when_there_is() {
    let m = machine();
    let none = m.flash("none", &["limit"]);
    assert_success(&none);
    assert!(text(&none).contains("no size limit"), "{}", text(&none));

    fs::write(limit_file(&m), "5368709120\n").expect("set");
    let set = m.flash("none", &["limit"]);
    assert_success(&set);
    let shown = text(&set);
    assert!(shown.contains("5368709120"), "{shown}");
    assert!(
        shown.contains("5.0 GiB") || shown.contains("5 GiB"),
        "{shown}"
    );
}

#[test]
fn showing_an_unreadable_limit_says_so_and_fails() {
    let m = machine();
    fs::write(limit_file(&m), "lots").expect("typo");
    let output = m.flash("none", &["limit"]);
    assert!(!output.status.success());
    assert!(text(&output).contains("MAX_BYTES"), "{}", text(&output));
}

#[test]
fn lowering_a_limit_needs_no_confirmation() {
    let m = machine();
    fs::write(limit_file(&m), format!("{}\n", 5 * GIB)).expect("set");

    assert_success(&m.flash("none", &["limit", "1GiB"]));

    assert_eq!(
        fs::read_to_string(limit_file(&m)).expect("limit"),
        format!("{GIB}\n")
    );
}

#[test]
fn raising_a_limit_needs_a_person_and_changes_nothing_without_one() {
    let m = machine();
    fs::write(limit_file(&m), "1\n").expect("set");

    let output = m.flash("none", &["limit", "1GiB"]);

    assert!(!output.status.success());
    assert!(text(&output).contains("terminal"), "{}", text(&output));
    assert_eq!(fs::read_to_string(limit_file(&m)).expect("limit"), "1\n");
}

#[test]
fn a_person_can_raise_the_limit_and_it_is_logged() {
    let m = machine();
    fs::write(limit_file(&m), "1\n").expect("set");
    let scratch = m.write("scratch.txt", "scratch");
    assert!(!m.guard(&["clean", "-fd"]).status.success());

    assert_success(&m.flash("y", &["limit", "1TiB"]));

    assert_success(&m.guard(&["clean", "-fd"]));
    assert!(
        !scratch.exists(),
        "the command ran once the limit allowed it"
    );
    let events = fs::read_to_string(m.home.join("events.log")).expect("events log");
    assert!(
        events.lines().any(|line| line.contains("\tlimit\t")),
        "{events}"
    );
}

#[test]
fn answering_no_leaves_the_limit_alone() {
    let m = machine();
    fs::write(limit_file(&m), "1\n").expect("set");

    let output = m.flash("n", &["limit", "1GiB"]);

    assert_success(&output);
    assert_eq!(fs::read_to_string(limit_file(&m)).expect("limit"), "1\n");
}

#[test]
fn removing_a_limit_needs_a_person_and_then_removes_it() {
    let m = machine();
    fs::write(limit_file(&m), "1\n").expect("set");

    let refused = m.flash("none", &["limit", "--remove"]);
    assert!(!refused.status.success());
    assert!(limit_file(&m).exists());

    assert_success(&m.flash("y", &["limit", "--remove"]));
    assert!(!limit_file(&m).exists());
    let events = fs::read_to_string(m.home.join("events.log")).expect("events log");
    assert!(
        events.lines().any(|line| line.contains("\tlimit\t")),
        "{events}"
    );
}

#[test]
fn removing_when_there_is_no_limit_is_not_an_error_and_asks_nothing() {
    let m = machine();
    let output = m.flash("none", &["limit", "--remove"]);
    assert_success(&output);
    assert!(text(&output).contains("no size limit"), "{}", text(&output));
}

#[test]
fn replacing_an_unreadable_limit_counts_as_lifting_a_block() {
    let m = machine();
    fs::write(limit_file(&m), "lots").expect("typo");

    assert!(!m.flash("none", &["limit", "1GiB"]).status.success());
    assert_eq!(fs::read_to_string(limit_file(&m)).expect("limit"), "lots");

    assert_success(&m.flash("y", &["limit", "1GiB"]));
    assert_eq!(
        fs::read_to_string(limit_file(&m)).expect("limit"),
        format!("{GIB}\n")
    );
}

#[test]
fn a_size_and_remove_together_are_a_usage_error() {
    let m = machine();
    let output = m.flash("y", &["limit", "1GiB", "--remove"]);
    assert!(!output.status.success());
    assert!(!limit_file(&m).exists());
}

#[test]
fn outside_a_protected_project_it_says_to_run_flash_on() {
    let m = machine();
    fs::remove_dir_all(m.vault_root()).expect("remove vault");
    let output = m.flash("none", &["limit", "1GiB"]);
    assert!(!output.status.success());
    assert!(text(&output).contains("flash on"), "{}", text(&output));
}

#[test]
fn the_block_message_names_the_command_that_lifts_the_limit() {
    let m = machine();
    assert_success(&m.flash("none", &["limit", "1"]));
    m.write("scratch.txt", "scratch");

    let output = m.guard(&["clean", "-fd"]);

    let message = stderr(&output);
    assert!(message.contains("flash limit"), "{message}");
    assert!(message.contains("MAX_BYTES"), "{message}");
}
