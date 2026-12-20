//! `flash restore <id>` on a snapshot that is half of a pair (a guard snapshot
//! taken in a linked worktree) restores only that worktree's files. It must
//! say so, and point at `flash undo`, which does cover both sides.
//!
//! Everything here goes through the real binary and a real Git.

#![cfg(unix)]
#![forbid(unsafe_code)]

mod common;

use std::fs;
use std::path::Path;
use std::process::Output;

use flash_engine::latest_guard_snapshot;
use serde_json::Value;

use common::linked::{commit_file, git_out, linked, vault_of};
use common::{Machine, assert_success, git, machine, stderr, stdout};

fn all_text(output: &Output) -> String {
    stdout(output) + &stderr(output)
}

/// A worktree where `reset --hard HEAD~1` removed `f.txt`; returns the
/// worktree and the id of the paired guard snapshot.
fn reset_worktree(m: &Machine) -> (std::path::PathBuf, String) {
    let wt = linked(m, "feat");
    commit_file(&wt, "f.txt", "feature work");
    assert_success(&m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]));
    let id = latest_guard_snapshot(&vault_of(m, &wt))
        .expect("history")
        .expect("guard snapshot")
        .to_hex();
    (wt, id)
}

fn restore(m: &Machine, dir: &Path, args: &[&str]) -> Output {
    let mut all = vec!["restore"];
    all.extend_from_slice(args);
    m.flash_in(dir, "none", &all)
}

#[test]
fn restoring_a_paired_snapshot_says_it_restores_only_the_worktrees_files() {
    let m = machine();
    let (wt, id) = reset_worktree(&m);
    let after_reset = git_out(&wt, &["rev-parse", "feat"]);

    let out = restore(&m, &wt, &[&id, "--yes"]);
    assert_success(&out);
    let text = all_text(&out);
    assert!(
        text.contains("only this worktree's files"),
        "the output must say what is and is not restored: {text}"
    );
    assert!(text.contains("flash undo"), "{text}");
    assert!(text.contains("git reset --hard HEAD~1"), "{text}");
    // The note is true: files came back, the branch did not move.
    assert_eq!(
        fs::read_to_string(wt.join("f.txt")).expect("restored"),
        "feature work"
    );
    assert_eq!(git_out(&wt, &["rev-parse", "feat"]), after_reset);
}

#[test]
fn the_note_comes_before_the_files_are_changed() {
    let m = machine();
    let (wt, id) = reset_worktree(&m);

    let out = restore(&m, &wt, &[&id, "--yes"]);
    let text = stdout(&out);
    let note = text.find("only this worktree's files").expect("note");
    let restored = text.find("flash: restored").expect("restored line");
    assert!(note < restored, "{text}");
}

#[test]
fn the_newest_guard_snapshot_is_told_to_use_undo_and_an_older_one_is_told_it_cannot() {
    let m = machine();
    let (wt, first) = reset_worktree(&m);
    commit_file(&wt, "g.txt", "more work");
    assert_success(&m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]));
    let second = latest_guard_snapshot(&vault_of(&m, &wt))
        .expect("history")
        .expect("guard snapshot")
        .to_hex();
    assert_ne!(first, second);

    let newest = all_text(&restore(&m, &wt, &[&second, "--to", &to_dir(&m, "n")]));
    assert!(newest.contains("flash undo"), "{newest}");
    assert!(!newest.contains("not the latest"), "{newest}");

    let older = all_text(&restore(&m, &wt, &[&first, "--to", &to_dir(&m, "o")]));
    assert!(older.contains("only this worktree's files"), "{older}");
    assert!(
        older.contains("not the latest guarded command"),
        "an older pair cannot be undone completely: {older}"
    );
}

fn to_dir(m: &Machine, name: &str) -> String {
    m.temp
        .path()
        .join(name)
        .to_str()
        .expect("UTF-8")
        .to_string()
}

#[test]
fn restoring_into_a_new_directory_carries_the_note_too() {
    let m = machine();
    let (wt, id) = reset_worktree(&m);
    let target = to_dir(&m, "copy");

    let out = restore(&m, &wt, &[&id, "--to", &target]);
    assert_success(&out);
    assert!(all_text(&out).contains("only this worktree's files"));
    assert!(Path::new(&target).join("f.txt").exists());
}

#[test]
fn json_restore_reports_the_pair_and_the_note() {
    let m = machine();
    let (wt, id) = reset_worktree(&m);

    let out = restore(&m, &wt, &[&id, "--yes", "--json"]);
    assert_success(&out);
    let value: Value = serde_json::from_str(stdout(&out).trim()).expect("one JSON object");
    assert_eq!(value["version"], 1);
    assert_eq!(value["paired"], true, "{value}");
    let note = value["note"].as_str().expect("note text");
    assert!(note.contains("only this worktree's files"), "{note}");
    assert!(note.contains("flash undo"), "{note}");
}

#[test]
fn an_ordinary_snapshot_gets_no_note() {
    let m = machine();
    m.write("scratch.txt", "untracked work");
    assert_success(&m.guard(&["clean", "-fd"]));
    let id = latest_guard_snapshot(&vault_of(&m, &m.workspace))
        .expect("history")
        .expect("guard snapshot")
        .to_hex();

    let out = restore(&m, &m.workspace, &[&id, "--yes"]);
    assert_success(&out);
    assert!(!all_text(&out).contains("worktree"), "{}", all_text(&out));
    assert_eq!(m.read("scratch.txt"), "untracked work");

    let json = restore(&m, &m.workspace, &[&id, "--yes", "--json"]);
    let value: Value = serde_json::from_str(stdout(&json).trim()).expect("JSON");
    assert_eq!(value["paired"], false, "{value}");
    assert!(value["note"].is_null(), "{value}");
}

#[test]
fn a_main_repositorys_own_restore_of_its_snapshot_is_not_called_paired() {
    // The partner snapshot lives in the main repository's vault and is a whole
    // snapshot of the main repository; restoring it is an ordinary restore.
    let m = machine();
    let (_wt, _id) = reset_worktree(&m);
    git(&m.workspace, &["status", "--short"]);
    let main_vault = vault_of(&m, &m.workspace);
    let partner = flash_engine::history(&main_vault)
        .expect("history")
        .into_iter()
        .find(|entry| {
            entry
                .snapshot
                .label
                .as_deref()
                .is_some_and(|label| label.starts_with("pair partner: "))
        })
        .expect("partner snapshot")
        .id
        .to_hex();

    let out = restore(&m, &m.workspace, &[&partner, "--yes", "--json"]);
    assert_success(&out);
    let value: Value = serde_json::from_str(stdout(&out).trim()).expect("JSON");
    assert_eq!(value["paired"], false, "{value}");
}
