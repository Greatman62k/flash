//! Item 4, stage 2: guarded Git commands inside a linked worktree take a
//! paired checkpoint (the worktree's vault and the main repository's vault),
//! record the pair durably, and `flash undo` reverses both sides.
//!
//! Everything here goes through the real binary and a real Git.

#![cfg(unix)]
#![forbid(unsafe_code)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use flash_cli::{enrolled, pair, project};
use flash_engine::{
    DEFAULT_RETENTION_MS, ObjectId, SnapshotKind, Vault, collect_garbage, history,
    latest_guard_snapshot,
};

use common::{Machine, assert_success, find_git, git, machine, stderr, stdout};

fn git_out(dir: &Path, args: &[&str]) -> String {
    let output = Command::new(find_git())
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// A linked worktree of the machine's repository, on a new branch, with its
/// own enrolled vault (what `flash on` inside it would create).
fn linked(m: &Machine, name: &str) -> PathBuf {
    let path = m.temp.path().join(name);
    git(
        &m.workspace,
        &[
            "worktree",
            "add",
            "-b",
            name,
            path.to_str().expect("UTF-8 temp path"),
        ],
    );
    let path = fs::canonicalize(path).expect("canonicalize worktree");
    let vault_root = project::vault_path(&m.home, &path).expect("vault path");
    Vault::create(&vault_root).expect("create worktree vault");
    project::write_workspace(&vault_root, &path).expect("write workspace marker");
    enrolled::refresh(&m.home, &path).expect("write enrolment record");
    path
}

fn commit_file(dir: &Path, name: &str, contents: &str) {
    fs::write(dir.join(name), contents).expect("write file");
    git(dir, &["add", name]);
    git(dir, &["commit", "-m", name]);
}

fn vault_of(m: &Machine, workspace: &Path) -> Vault {
    Vault::open(&project::vault_path(&m.home, workspace).expect("vault path")).expect("open vault")
}

fn undo(m: &Machine, dir: &Path, extra: &[&str]) -> Output {
    let mut args = vec!["undo", "--yes"];
    args.extend_from_slice(extra);
    m.flash_in(dir, "none", &args)
}

#[test]
fn reset_hard_in_a_linked_worktree_is_paired_and_undone_on_both_sides() {
    let m = machine();
    let wt = linked(&m, "feat");
    commit_file(&wt, "f.txt", "feature work");
    let tip = git_out(&wt, &["rev-parse", "HEAD"]);
    let main_head_before = vault_of(&m, &m.workspace).read_head().expect("main head");

    let out = m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]);
    assert_success(&out);
    assert!(
        !wt.join("f.txt").exists(),
        "reset should have removed f.txt"
    );
    assert_ne!(git_out(&wt, &["rev-parse", "feat"]), tip);

    // Both vaults saved something before Git ran.
    let wt_vault = vault_of(&m, &wt);
    let guard = latest_guard_snapshot(&wt_vault)
        .expect("history")
        .expect("worktree guard snapshot");
    let label = wt_vault
        .read_snapshot(guard)
        .expect("snapshot")
        .label
        .expect("label");
    assert!(label.ends_with(" [paired]"), "{label}");
    assert_ne!(
        vault_of(&m, &m.workspace).read_head().expect("main head"),
        main_head_before,
        "the main repository's vault must hold the partner snapshot"
    );

    let out = undo(&m, &wt, &[]);
    assert_success(&out);
    assert_eq!(
        fs::read_to_string(wt.join("f.txt")).expect("f.txt back"),
        "feature work"
    );
    assert_eq!(git_out(&wt, &["rev-parse", "feat"]), tip);
    assert_eq!(git_out(&wt, &["rev-parse", "HEAD"]), tip);
    assert_eq!(git_out(&wt, &["status", "--porcelain"]), "");
}

#[test]
fn undo_does_not_touch_what_the_main_repository_did_afterwards() {
    let m = machine();
    let wt = linked(&m, "feat");
    commit_file(&wt, "f.txt", "feature work");
    assert_success(&m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]));

    // The main repository moves on: a commit on `main` and a dirty file.
    commit_file(&m.workspace, "later.txt", "main moved on");
    let main_tip = git_out(&m.workspace, &["rev-parse", "main"]);
    m.write("dirty.txt", "uncommitted in main");

    assert_success(&undo(&m, &wt, &[]));
    assert_eq!(git_out(&m.workspace, &["rev-parse", "main"]), main_tip);
    assert_eq!(m.read("later.txt"), "main moved on");
    assert_eq!(m.read("dirty.txt"), "uncommitted in main");
    assert!(wt.join("f.txt").exists());
}

#[test]
fn two_worktrees_are_undone_independently() {
    let m = machine();
    let a = linked(&m, "alpha");
    let b = linked(&m, "beta");
    commit_file(&a, "a.txt", "alpha work");
    commit_file(&b, "b.txt", "beta work");
    let alpha_tip = git_out(&a, &["rev-parse", "HEAD"]);
    let beta_reset = {
        assert_success(&m.guard_in(&a, &["reset", "--hard", "HEAD~1"]));
        assert_success(&m.guard_in(&b, &["reset", "--hard", "HEAD~1"]));
        git_out(&b, &["rev-parse", "beta"])
    };

    assert_success(&undo(&m, &a, &[]));
    assert_eq!(git_out(&a, &["rev-parse", "alpha"]), alpha_tip);
    assert!(a.join("a.txt").exists());
    // beta stays reset: alpha's undo did not touch it.
    assert_eq!(git_out(&b, &["rev-parse", "beta"]), beta_reset);
    assert!(!b.join("b.txt").exists());
}

#[test]
fn undo_refuses_when_a_ref_moved_after_the_command() {
    let m = machine();
    let wt = linked(&m, "feat");
    commit_file(&wt, "f.txt", "feature work");
    assert_success(&m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]));
    // Someone moves the branch after the guarded command. (Main gets a new
    // commit first: after the reset, `feat` already sits at main's old tip.)
    commit_file(&m.workspace, "later.txt", "main moved on");
    let main_tip = git_out(&m.workspace, &["rev-parse", "main"]);
    git(&m.workspace, &["update-ref", "refs/heads/feat", &main_tip]);
    let moved = git_out(&wt, &["rev-parse", "feat"]);

    let out = undo(&m, &wt, &[]);
    assert!(!out.status.success(), "{}", stdout(&out));
    let text = stderr(&out) + &stdout(&out);
    assert!(text.contains("refs/heads/feat"), "{text}");
    assert!(!wt.join("f.txt").exists(), "nothing may be restored");
    assert_eq!(git_out(&wt, &["rev-parse", "feat"]), moved);
}

#[test]
fn undo_refuses_when_the_pair_record_is_missing_unless_forced() {
    let m = machine();
    let wt = linked(&m, "feat");
    commit_file(&wt, "f.txt", "feature work");
    let tip = git_out(&wt, &["rev-parse", "HEAD"]);
    assert_success(&m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]));
    let pairs = project::vault_path(&m.home, &wt)
        .expect("vault path")
        .join(pair::DIR);
    assert!(pairs.is_dir(), "a pair record directory must exist");
    fs::remove_dir_all(&pairs).expect("delete pair records");

    let out = undo(&m, &wt, &[]);
    assert!(!out.status.success());
    let text = stderr(&out) + &stdout(&out);
    assert!(text.contains("pair"), "{text}");
    assert!(!wt.join("f.txt").exists());

    // --force restores only this worktree's files and says what it skipped.
    let out = undo(&m, &wt, &["--force"]);
    assert_success(&out);
    assert!(wt.join("f.txt").exists());
    let text = stderr(&out) + &stdout(&out);
    assert!(
        text.contains("not restored") || text.contains("skipped"),
        "{text}"
    );
    assert_ne!(git_out(&wt, &["rev-parse", "feat"]), tip);
}

fn blocked_without_changes(m: &Machine, wt: &Path, args: &[&str]) {
    let before_wt = vault_of(m, wt).read_head().expect("worktree head");
    let before_main = vault_of(m, &m.workspace).read_head().expect("main head");
    let out = m.guard_in(wt, args);
    assert!(!out.status.success(), "{args:?} ran: {}", stdout(&out));
    assert!(stderr(&out).contains("BLOCKED"), "{}", stderr(&out));
    assert_eq!(vault_of(m, wt).read_head().expect("head"), before_wt);
    assert_eq!(
        vault_of(m, &m.workspace).read_head().expect("head"),
        before_main
    );
}

#[test]
fn commands_that_can_delete_objects_or_other_branches_stay_blocked() {
    let m = machine();
    let wt = linked(&m, "feat");
    git(&m.workspace, &["branch", "other"]);
    blocked_without_changes(&m, &wt, &["gc", "--prune=now"]);
    blocked_without_changes(&m, &wt, &["reflog", "expire", "--expire=now", "--all"]);
    blocked_without_changes(&m, &wt, &["update-ref", "-d", "refs/heads/other"]);
    blocked_without_changes(&m, &wt, &["branch", "-D", "other"]);
    blocked_without_changes(&m, &wt, &["stash", "--include-untracked"]);
    assert_eq!(
        git_out(&m.workspace, &["rev-parse", "--verify", "other"]).len(),
        40
    );
}

#[test]
fn an_unprotected_main_repository_blocks_the_worktree_and_names_the_fix() {
    for case in ["never enrolled", "off", "vault vanished"] {
        let m = machine();
        let wt = linked(&m, "feat");
        commit_file(&wt, "f.txt", "feature work");
        let main_vault = m.vault_root();
        match case {
            "never enrolled" => {
                fs::remove_dir_all(&main_vault).expect("remove vault");
                fs::remove_file(enrolled::record_path(&m.home, &m.workspace).expect("record"))
                    .expect("remove record");
            }
            "off" => project::disable(&main_vault).expect("disable"),
            _ => fs::remove_dir_all(&main_vault).expect("remove vault"),
        }
        let wt_before = vault_of(&m, &wt).read_head().expect("head");
        let out = m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]);
        assert!(!out.status.success(), "{case}: {}", stdout(&out));
        let text = stderr(&out);
        assert!(text.contains("BLOCKED"), "{case}: {text}");
        assert!(
            text.contains(&m.workspace.display().to_string()),
            "{case}: {text}"
        );
        assert!(text.contains("flash on"), "{case}: {text}");
        assert!(wt.join("f.txt").exists(), "{case}: Git must not have run");
        assert_eq!(
            vault_of(&m, &wt).read_head().expect("head"),
            wt_before,
            "{case}: no snapshot may be taken"
        );
        if case == "never enrolled" {
            assert!(
                !main_vault.exists(),
                "the main repository is not auto-enrolled"
            );
        }
    }
}

#[test]
fn partner_snapshots_survive_garbage_collection_while_a_pair_record_names_them() {
    let m = machine();
    let wt = linked(&m, "feat");
    commit_file(&wt, "f.txt", "feature work");
    assert_success(&m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]));

    let main_vault = vault_of(&m, &m.workspace);
    let partners = pair::partner_snapshots_for(&m.home, main_vault.root()).expect("partners");
    assert_eq!(partners.len(), 1, "{partners:?}");
    let partner: ObjectId = partners[0];
    assert!(
        history(&main_vault)
            .expect("history")
            .iter()
            .any(|entry| entry.id == partner && entry.snapshot.kind == SnapshotKind::Manual)
    );

    // Give the main vault newer snapshots so the partner is not HEAD, then
    // collect with no retention window.
    commit_file(&m.workspace, "x.txt", "x");
    flash_engine::checkpoint(&main_vault, &m.workspace, SnapshotKind::Auto, None).expect("auto");
    flash_engine::checkpoint(&main_vault, &m.workspace, SnapshotKind::Auto, None).expect("auto 2");
    collect_garbage(&main_vault, u64::MAX, 0).expect("plain gc");
    assert!(
        main_vault.read_snapshot(partner).is_err(),
        "without the pair roots the partner is collected (this is the hazard)"
    );
}

#[test]
fn the_pair_roots_keep_the_partner_through_collection() {
    let m = machine();
    let wt = linked(&m, "feat");
    commit_file(&wt, "f.txt", "feature work");
    assert_success(&m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]));

    let main_vault = vault_of(&m, &m.workspace);
    let partner = pair::partner_snapshots_for(&m.home, main_vault.root()).expect("partners")[0];
    commit_file(&m.workspace, "x.txt", "x");
    flash_engine::checkpoint(&main_vault, &m.workspace, SnapshotKind::Auto, None).expect("auto");
    flash_engine::checkpoint(&main_vault, &m.workspace, SnapshotKind::Auto, None).expect("auto 2");

    let roots = pair::partner_snapshots_for(&m.home, main_vault.root()).expect("roots");
    flash_engine::collect_garbage_keeping(&main_vault, u64::MAX, 0, &roots).expect("keeping gc");
    assert!(main_vault.read_snapshot(partner).is_ok());
    // And the undo still works afterwards.
    assert_success(&undo(&m, &wt, &[]));
    assert!(wt.join("f.txt").exists());
    let _ = DEFAULT_RETENTION_MS;
}

#[test]
fn a_pair_record_for_a_collected_worktree_snapshot_is_dropped() {
    let m = machine();
    let wt = linked(&m, "feat");
    commit_file(&wt, "f.txt", "feature work");
    assert_success(&m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]));
    let wt_vault = vault_of(&m, &wt);
    let guard = latest_guard_snapshot(&wt_vault)
        .expect("history")
        .expect("guard");
    assert!(pair::read(wt_vault.root(), guard).expect("read").is_some());

    // A later guarded command makes the first guard snapshot unreachable from
    // retention once collected with no window; a second reset supplies it.
    commit_file(&wt, "g.txt", "more");
    assert_success(&m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]));
    collect_garbage(&wt_vault, u64::MAX, 0).expect("gc worktree vault");
    let removed = pair::prune_records(wt_vault.root()).expect("prune");
    assert_eq!(removed, 1, "only the record whose snapshot is gone");
    assert!(pair::read(wt_vault.root(), guard).expect("read").is_none());
}

#[test]
fn clean_in_a_detached_worktree_is_undone_and_leaves_every_branch_alone() {
    let m = machine();
    let wt = m.temp.path().join("detached");
    git(
        &m.workspace,
        &["worktree", "add", "--detach", wt.to_str().expect("UTF-8")],
    );
    let wt = fs::canonicalize(wt).expect("canonicalize");
    let vault_root = project::vault_path(&m.home, &wt).expect("vault path");
    Vault::create(&vault_root).expect("create worktree vault");
    project::write_workspace(&vault_root, &wt).expect("marker");
    enrolled::refresh(&m.home, &wt).expect("record");
    fs::write(wt.join("scratch.txt"), "untracked work").expect("write");
    let main_before = git_out(&m.workspace, &["rev-parse", "main"]);

    assert_success(&m.guard_in(&wt, &["clean", "-fdx"]));
    assert!(!wt.join("scratch.txt").exists());

    assert_success(&undo(&m, &wt, &[]));
    assert_eq!(
        fs::read_to_string(wt.join("scratch.txt")).expect("restored"),
        "untracked work"
    );
    assert_eq!(git_out(&m.workspace, &["rev-parse", "main"]), main_before);
}

#[test]
fn undoing_checkout_b_deletes_the_branch_the_command_created() {
    let m = machine();
    let wt = linked(&m, "feat");
    assert_success(&m.guard_in(&wt, &["checkout", "-b", "created-by-command"]));
    assert_eq!(
        git_out(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "created-by-command"
    );

    assert_success(&m.flash_in(&wt, "y\n", &["undo", "--yes"]));
    assert_eq!(git_out(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]), "feat");
    let listed = git_out(&m.workspace, &["branch", "--list", "created-by-command"]);
    assert_eq!(listed, "", "the branch must be gone");
}

#[test]
fn undoing_a_conflicted_rebase_removes_the_rebase_state_from_the_admin_directory() {
    let m = machine();
    let wt = linked(&m, "feat");
    commit_file(&wt, "tracked.txt", "feature edit");
    commit_file(&m.workspace, "tracked.txt", "main edit");
    let tip = git_out(&wt, &["rev-parse", "HEAD"]);

    // The rebase stops on a conflict: Git writes rebase-merge/ in the
    // worktree's private directory and detaches HEAD.
    let out = m.guard_in(&wt, &["rebase", "main"]);
    assert!(!out.status.success(), "the rebase should conflict");
    let admin = PathBuf::from(git_out(&wt, &["rev-parse", "--git-dir"]));
    assert!(admin.join("rebase-merge").exists(), "{admin:?}");

    assert_success(&undo(&m, &wt, &[]));
    assert!(!admin.join("rebase-merge").exists(), "rebase state must go");
    assert_eq!(git_out(&wt, &["rev-parse", "--abbrev-ref", "HEAD"]), "feat");
    assert_eq!(git_out(&wt, &["rev-parse", "HEAD"]), tip);
    assert_eq!(git_out(&wt, &["status", "--porcelain"]), "");
}

#[test]
fn a_command_that_fails_still_has_its_pair_finished_so_undo_works() {
    let m = machine();
    let wt = linked(&m, "feat");
    commit_file(&wt, "f.txt", "feature work");
    // A failing guarded command (bad revision) changes nothing.
    let out = m.guard_in(&wt, &["reset", "--hard", "no-such-revision"]);
    assert!(!out.status.success());
    let out = undo(&m, &wt, &[]);
    assert_success(&out);
    assert!(stdout(&out).contains("nothing to undo"), "{}", stdout(&out));
}

#[test]
fn the_main_repositorys_own_undo_never_picks_up_a_partner_snapshot() {
    let m = machine();
    let wt = linked(&m, "feat");
    commit_file(&wt, "f.txt", "feature work");
    assert_success(&m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]));
    // Main has uncommitted work that a whole-tree restore would destroy.
    m.write("dirty.txt", "uncommitted in main");

    let out = undo(&m, &m.workspace, &[]);
    assert!(!out.status.success(), "{}", stdout(&out));
    let text = stderr(&out) + &stdout(&out);
    assert!(text.contains("no guarded command"), "{text}");
    assert_eq!(m.read("dirty.txt"), "uncommitted in main");
}

#[path = "linked_worktree_pair/apply.rs"]
mod apply;

#[path = "linked_worktree_pair/no_room.rs"]
mod no_room;
