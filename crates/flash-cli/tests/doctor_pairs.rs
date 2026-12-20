//! `flash doctor` and paired checkpoints: it warns about a pair record whose
//! partner snapshot or main vault is gone (the paired undo would fail), and
//! about a damaged record (garbage collection of the other vaults would
//! collect nothing). Each warning is checked against what `flash undo` and
//! `pair::partner_snapshots_for` really do, so the doctor cannot drift from
//! them.
//!
//! Everything here goes through the real binary and a real Git.

#![cfg(unix)]
#![forbid(unsafe_code)]

mod common;

use std::fs;
use std::path::PathBuf;

use flash_cli::pair::{self, PairRecord};
use flash_engine::{ObjectKind, Vault, latest_guard_snapshot};
use serde_json::Value;

use common::linked::{commit_file, linked, undo, vault_of};
use common::{Machine, assert_success, machine, stdout};

const CHECK: &str = "Worktree pairs";

/// What the doctor says about pairs: `None` when it adds no row.
fn pair_check(m: &Machine) -> Option<(String, Vec<String>)> {
    let output = m.flash_in(&m.workspace, "none", &["doctor", "--json"]);
    let report: Value = serde_json::from_str(stdout(&output).trim())
        .unwrap_or_else(|error| panic!("doctor --json is not JSON ({error}): {output:?}"));
    let check = report["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|check| check["name"] == CHECK)?;
    let problems = check["problems"]
        .as_array()
        .expect("problems")
        .iter()
        .map(|problem| problem.as_str().expect("text").to_string())
        .collect();
    Some((
        check["state"].as_str().expect("state").to_string(),
        problems,
    ))
}

struct Paired {
    worktree: PathBuf,
    vault: Vault,
    record: PairRecord,
}

/// A worktree with one guarded command run in it, so one pair exists.
fn paired(m: &Machine) -> Paired {
    let worktree = linked(m, "feat");
    commit_file(&worktree, "f.txt", "feature work");
    assert_success(&m.guard_in(&worktree, &["reset", "--hard", "HEAD~1"]));
    let vault = vault_of(m, &worktree);
    let guard = latest_guard_snapshot(&vault)
        .expect("history")
        .expect("guard snapshot");
    let record = pair::read(vault.root(), guard)
        .expect("read record")
        .expect("a pair record");
    Paired {
        worktree,
        vault,
        record,
    }
}

fn main_vault(m: &Machine) -> Vault {
    vault_of(m, &m.workspace)
}

fn remove_snapshot(vault: &Vault, id: flash_engine::ObjectId) {
    fs::remove_file(vault.object_path(ObjectKind::Snapshot, id)).expect("remove snapshot object");
}

fn warning(m: &Machine) -> Vec<String> {
    let (state, problems) = pair_check(m).expect("a Worktree pairs row");
    assert_eq!(state, "warn", "{problems:?}");
    problems
}

#[test]
fn without_any_pair_record_the_doctor_adds_no_row() {
    let m = machine();
    assert_eq!(pair_check(&m), None);
}

#[test]
fn a_healthy_pair_is_ok() {
    let m = machine();
    let _pair = paired(&m);
    assert_eq!(pair_check(&m), Some(("ok".to_string(), Vec::new())));
}

#[test]
fn a_missing_partner_snapshot_is_reported_and_the_undo_does_fail() {
    let m = machine();
    let pair = paired(&m);
    remove_snapshot(&main_vault(&m), pair.record.partner_snapshot);

    let problems = warning(&m);
    assert_eq!(problems.len(), 1, "{problems:?}");
    let line = &problems[0];
    assert!(
        line.contains(&pair.worktree.display().to_string()),
        "{line}"
    );
    assert!(line.contains("reset"), "{line}");
    assert!(line.contains("snapshot"), "{line}");
    assert!(
        !undo(&m, &pair.worktree).status.success(),
        "the doctor warned about an undo that works"
    );
}

#[test]
fn a_missing_main_vault_is_reported_and_the_undo_does_fail() {
    let m = machine();
    let pair = paired(&m);
    fs::remove_dir_all(m.vault_root()).expect("remove the main vault");

    let problems = warning(&m);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("is gone"), "{}", problems[0]);
    assert!(!undo(&m, &pair.worktree).status.success());
}

#[test]
fn a_main_vault_with_protection_off_is_reported_and_the_undo_does_fail() {
    let m = machine();
    let pair = paired(&m);
    fs::write(m.vault_root().join("DISABLED"), b"").expect("switch protection off");

    let problems = warning(&m);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("protection is off"), "{}", problems[0]);
    assert!(!undo(&m, &pair.worktree).status.success());
}

#[test]
fn a_record_whose_worktree_snapshot_is_gone_is_not_reported() {
    // Nothing can undo it and garbage collection already ignores it, so its
    // partner being gone is not a problem.
    let m = machine();
    let pair = paired(&m);
    remove_snapshot(&main_vault(&m), pair.record.partner_snapshot);
    remove_snapshot(&pair.vault, pair.record.worktree_snapshot);
    assert_eq!(pair_check(&m), Some(("ok".to_string(), Vec::new())));
}

fn damage(pair: &Paired, name: &str) -> PathBuf {
    let path = pair.vault.root().join(pair::DIR).join(name);
    fs::write(&path, b"{ this is not a pair record").expect("write a damaged record");
    path
}

fn assert_gc_is_blocked_for_the_other_vaults(m: &Machine, pair: &Paired) {
    let blocked = pair::partner_snapshots_for(&m.home, main_vault(m).root());
    assert!(
        blocked.is_err(),
        "the pass must refuse to collect: {blocked:?}"
    );
    // The vault holding the damaged record is not read for its own pass.
    assert!(pair::partner_snapshots_for(&m.home, pair.vault.root()).is_ok());
}

#[test]
fn a_damaged_record_is_reported_and_garbage_collection_really_stops() {
    let m = machine();
    let pair = paired(&m);
    let damaged = damage(&pair, &"ab".repeat(32));
    assert_gc_is_blocked_for_the_other_vaults(&m, &pair);

    let problems = warning(&m);
    assert_eq!(problems.len(), 1, "{problems:?}");
    let line = &problems[0];
    assert!(line.contains(&damaged.display().to_string()), "{line}");
    assert!(line.contains("garbage collection"), "{line}");
}

#[test]
fn a_stray_file_in_the_records_directory_counts_as_damaged() {
    // A crash between creating and renaming a record leaves a hidden temp
    // file; the garbage collection pass reads every entry, so it stops there.
    let m = machine();
    let pair = paired(&m);
    let stray = damage(&pair, ".record-123-0");
    assert_gc_is_blocked_for_the_other_vaults(&m, &pair);

    let problems = warning(&m);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains(&stray.display().to_string()));
}

#[test]
fn a_healthy_pair_alongside_a_damaged_one_still_gets_its_own_check() {
    let m = machine();
    let pair = paired(&m);
    damage(&pair, &"cd".repeat(32));
    remove_snapshot(&main_vault(&m), pair.record.partner_snapshot);

    let problems = warning(&m);
    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(
        problems
            .iter()
            .any(|line| line.contains("garbage collection"))
    );
    assert!(problems.iter().any(|line| line.contains("reset")));
}
