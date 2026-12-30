//! `flash undo` asks a person, even with `--yes`, before it removes a branch or
//! unlinks a worktree.

use std::path::PathBuf;
use std::process::Output;

mod common;

use common::linked::{commit_file, git_out, linked};
use common::{Machine, assert_success, git, machine, stderr, stdout};
use serde_json::Value;

const REFUSED: &str = "needs a person at a terminal";

fn said(output: &Output) -> String {
    format!("{}{}", stdout(output), stderr(output))
}

fn branches(m: &Machine) -> String {
    git_out(&m.workspace, &["branch", "--format=%(refname:short)"])
}

fn has_branch(m: &Machine, name: &str) -> bool {
    branches(m).lines().any(|line| line == name)
}

/// A guarded `worktree add` with a commit on its new branch.
fn added_worktree() -> (Machine, PathBuf) {
    let m = machine();
    assert_success(&m.guard(&["worktree", "add", "../feature"]));
    let worktree = m.workspace.with_file_name("feature");
    commit_file(&worktree, "new.txt", "work");
    (m, worktree)
}

fn assert_untouched(m: &Machine, worktree: &std::path::Path) {
    assert!(has_branch(m, "feature"), "{}", branches(m));
    assert_eq!(git_out(worktree, &["log", "-1", "--format=%s"]), "new.txt");
}

fn assert_refused(output: &Output) {
    assert!(!output.status.success(), "{}", said(output));
    assert!(said(output).contains(REFUSED), "{}", said(output));
}

#[test]
fn yes_does_not_skip_the_question() {
    let (m, worktree) = added_worktree();
    assert_refused(&m.flash("none", &["undo", "--yes"]));
    assert_untouched(&m, &worktree);
}

#[test]
fn answering_yes_goes_ahead() {
    let (m, worktree) = added_worktree();
    let output = m.flash("y\n", &["undo", "--yes"]);
    assert_success(&output);
    assert!(!has_branch(&m, "feature"), "{}", branches(&m));
    assert!(!m.path(".git/worktrees/feature").exists());
    assert!(worktree.join("new.txt").exists(), "its files stay");
}

#[test]
fn answering_no_changes_nothing() {
    let (m, worktree) = added_worktree();
    let output = m.flash("n\n", &["undo", "--yes"]);
    assert_success(&output);
    assert!(
        said(&output).contains("undo cancelled"),
        "{}",
        said(&output)
    );
    assert_untouched(&m, &worktree);
}

/// One question, answered at the terminal: piped stdin is not needed.
#[test]
fn without_yes_the_terminal_answer_is_enough() {
    let (m, _) = added_worktree();
    assert_success(&m.flash("y\n", &["undo"]));
    assert!(!has_branch(&m, "feature"));
}

#[test]
fn an_agent_session_is_refused() {
    let (m, worktree) = added_worktree();
    let output = m.flash_in_with(&m.workspace, "none", &["undo", "--yes"], |command| {
        command.env_remove("FLASH_TEST_TTY").env("CLAUDECODE", "1");
    });
    assert_refused(&output);
    assert!(said(&output).contains("CLAUDECODE"), "{}", said(&output));
    assert_untouched(&m, &worktree);
}

#[test]
fn json_asks_too_and_keeps_stdout_json() {
    let (m, worktree) = added_worktree();
    let refused = m.flash("none", &["undo", "--yes", "--json"]);
    assert!(!refused.status.success());
    assert!(said(&refused).contains(REFUSED), "{}", said(&refused));
    assert_untouched(&m, &worktree);

    let declined = m.flash("n\n", &["undo", "--yes", "--json"]);
    assert!(!declined.status.success());
    let value: Value = serde_json::from_str(stdout(&declined).trim()).expect("JSON");
    assert_eq!(value["ok"], false, "{value}");
    assert_untouched(&m, &worktree);

    let done = m.flash("y\n", &["undo", "--yes", "--json"]);
    assert_success(&done);
    let value: Value = serde_json::from_str(stdout(&done).trim()).expect("JSON");
    assert_eq!(value["ok"], true, "{value}");
    assert!(!has_branch(&m, "feature"));
}

#[test]
fn removing_only_a_branch_asks() {
    let m = machine();
    assert_success(&m.guard(&["branch", "team/topic"]));
    assert_refused(&m.flash("none", &["undo", "--yes"]));
    assert!(has_branch(&m, "team/topic"));
}

#[test]
fn unlinking_only_a_worktree_asks() {
    let m = machine();
    assert_success(&m.guard(&["worktree", "add", "--detach", "../spare"]));
    assert_refused(&m.flash("none", &["undo", "--yes"]));
    assert!(m.path(".git/worktrees/spare").exists());
}

/// The record stays but points somewhere else, so the folder in use loses it.
#[test]
fn repointing_a_worktree_record_asks() {
    let m = machine();
    let first = m.workspace.with_file_name("first");
    let second = m.workspace.with_file_name("second");
    git(&m.workspace, &["worktree", "add", "--detach", "../first"]);
    assert_success(&m.guard(&["checkout", "."]));
    git(&m.workspace, &["worktree", "move", "../first", "../second"]);
    assert!(!first.exists());
    let output = m.flash("none", &["undo", "--yes"]);
    assert_refused(&output);
    assert_eq!(
        git_out(&second, &["rev-parse", "--is-inside-work-tree"]),
        "true"
    );
}

#[test]
fn removing_a_packed_branch_asks() {
    let m = machine();
    assert_success(&m.guard(&["checkout", "."]));
    git(&m.workspace, &["branch", "team/later"]);
    git(&m.workspace, &["pack-refs", "--all"]);
    assert_refused(&m.flash("none", &["undo", "--yes"]));
    assert!(has_branch(&m, "team/later"));
}

/// The loose file goes but the packed entry keeps the branch: nothing is lost.
#[test]
fn moving_a_packed_branch_back_does_not_ask() {
    let m = machine();
    git(&m.workspace, &["pack-refs", "--all"]);
    assert_success(&m.guard(&["checkout", "."]));
    commit_file(&m.workspace, "later.txt", "work");
    assert_success(&m.flash("none", &["undo", "--yes"]));
    assert!(has_branch(&m, "main"));
}

#[test]
fn an_ordinary_undo_does_not_ask() {
    let m = machine();
    m.write("tracked.txt", "edited");
    assert_success(&m.guard(&["reset", "--hard"]));
    assert_success(&m.flash("none", &["undo", "--yes"]));
    assert_eq!(m.read("tracked.txt"), "edited");
}

/// From a linked worktree the branch lives in the main repository.
#[test]
fn removing_a_branch_from_a_linked_worktree_asks() {
    let m = machine();
    let worktree = linked(&m, "side");
    assert_success(&m.guard_in(&worktree, &["checkout", "-b", "topic"]));
    assert!(has_branch(&m, "topic"), "{}", branches(&m));
    assert_refused(&m.flash_in(&worktree, "none", &["undo", "--yes"]));
    assert!(has_branch(&m, "topic"));
    assert_success(&m.flash_in(&worktree, "y\n", &["undo", "--yes"]));
    assert!(!has_branch(&m, "topic"), "{}", branches(&m));
}
