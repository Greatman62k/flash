//! Every `flash undo` says what it will change and points at `flash log` for a
//! different choice, before anything changes.

use std::process::Output;

mod common;

use common::linked::{commit_file, undo};
use common::{Machine, assert_success, machine, stderr};
use serde_json::Value;

const WARNING: &str = "warning: undo will";
const OTHER: &str = "flash log";

fn said(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        stderr(output)
    )
}

/// An edit that `reset --hard` threw away.
fn lost_edit() -> Machine {
    let m = machine();
    m.write("tracked.txt", "edited");
    assert_success(&m.guard(&["reset", "--hard"]));
    m
}

#[test]
fn undo_with_yes_warns_before_it_restores() {
    let m = lost_edit();
    let output = undo(&m, &m.workspace);
    assert_success(&output);
    let text = said(&output);
    let warned = text.find(WARNING).expect("a warning");
    let restored = text.find("flash: restored").expect("restored");
    assert!(warned < restored, "{text}");
    assert!(text.contains("overwrite 1"), "{text}");
    assert!(text.contains(OTHER), "{text}");
}

#[test]
fn undo_that_cannot_ask_still_warns_and_changes_nothing() {
    let m = lost_edit();
    let output = m.flash("none", &["undo"]);
    assert!(!output.status.success());
    let text = said(&output);
    assert!(text.contains(WARNING) && text.contains(OTHER), "{text}");
    assert_eq!(m.read("tracked.txt"), "tracked");
}

#[test]
fn json_undo_carries_the_warnings() {
    let m = lost_edit();
    let output = m.flash("none", &["undo", "--yes", "--json"]);
    assert_success(&output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value: Value = serde_json::from_str(stdout.trim()).expect("one JSON object");
    let warnings = value["warnings"].to_string();
    assert!(warnings.contains("undo will"), "{value}");
    assert!(warnings.contains(OTHER), "{value}");
}

#[test]
fn nothing_to_undo_points_at_the_log() {
    let m = lost_edit();
    assert_success(&undo(&m, &m.workspace));
    let again = undo(&m, &m.workspace);
    assert_success(&again);
    let text = said(&again);
    assert!(text.contains("nothing to undo"), "{text}");
    assert!(text.contains(OTHER), "{text}");

    let json = m.flash("none", &["undo", "--yes", "--json"]);
    let stdout = String::from_utf8_lossy(&json.stdout);
    assert!(
        stdout.contains("\"warnings\"") && stdout.contains(OTHER),
        "{stdout}"
    );
}

#[test]
fn removing_a_branch_and_a_worktree_is_named() {
    let m = machine();
    assert_success(&m.guard(&["worktree", "add", "../feature"]));
    let worktree = m.workspace.with_file_name("feature");
    commit_file(&worktree, "new.txt", "work");
    let text = said(&undo(&m, &m.workspace));
    assert!(text.contains("remove branch feature"), "{text}");
    assert!(text.contains("commits made on it"), "{text}");
    let unlinked = format!("unlink the worktree at {}", worktree.display());
    assert!(text.contains(&unlinked), "{text}");
}

#[test]
fn moving_a_branch_back_is_named() {
    let m = machine();
    assert_success(&m.guard(&["checkout", "."]));
    commit_file(&m.workspace, "later.txt", "work");
    let text = said(&undo(&m, &m.workspace));
    assert!(text.contains("move branch main back"), "{text}");
}
