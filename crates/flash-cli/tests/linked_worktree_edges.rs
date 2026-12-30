//! Item 4 stage 2, the cases that were reasoned about but never run: two
//! worktrees at once, sha256 repositories, `extensions.worktreeConfig`, a bare
//! main repository, and Git pruning the commit an undo would bring back.
//!
//! Everything here goes through the real binary and a real Git.

#![cfg(unix)]
#![forbid(unsafe_code)]

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::Barrier;

use flash_cli::{pair, project};
use flash_engine::{history, latest_guard_snapshot};

use common::linked::{commit_file, enrol, git_out, linked, undo, vault_of};
use common::{Machine, assert_success, find_git, git, machine, machine_with, stderr, stdout};

fn text(output: &Output) -> String {
    stderr(output) + &stdout(output)
}

// ---- two worktrees at once -------------------------------------------------

/// A `post-checkout` hook that parks the command in worktree `alpha` until
/// `beta-done` exists, so another worktree's whole guarded command runs inside
/// alpha's command window.
fn park_alpha_until_beta_is_done(m: &Machine) -> PathBuf {
    let sync = m.temp.path().join("sync");
    fs::create_dir_all(&sync).expect("sync dir");
    let hook = m.workspace.join(".git").join("hooks").join("post-checkout");
    let script = format!(
        "#!/bin/sh\ncase \"$(pwd)\" in\n  */alpha)\n    touch '{sync}/alpha-started'\n    i=0\n    while [ ! -e '{sync}/beta-done' ] && [ $i -lt 300 ]; do sleep 0.1; i=$((i+1)); done\n    ;;\nesac\nexit 0\n",
        sync = sync.display()
    );
    fs::write(&hook, script).expect("write hook");
    let mut permissions = fs::metadata(&hook).expect("hook metadata").permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    fs::set_permissions(&hook, permissions).expect("chmod hook");
    sync
}

#[test]
fn undo_does_not_move_a_branch_another_worktree_moved_during_the_command() {
    let m = machine();
    let alpha = linked(&m, "alpha");
    let beta = linked(&m, "beta");
    commit_file(&beta, "b.txt", "beta work");
    let beta_tip = git_out(&beta, &["rev-parse", "HEAD"]);
    let sync = park_alpha_until_beta_is_done(&m);

    let (a_out, b_out) = std::thread::scope(|scope| {
        let a = scope.spawn(|| m.guard_in(&alpha, &["checkout", "-b", "alpha-topic"]));
        // Wait until alpha's command is inside its window.
        for _ in 0..300 {
            if sync.join("alpha-started").exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(sync.join("alpha-started").exists(), "alpha never started");
        let b_out = m.guard_in(&beta, &["reset", "--hard", "HEAD~1"]);
        fs::write(sync.join("beta-done"), "").expect("signal");
        (a.join().expect("alpha thread"), b_out)
    });
    assert_success(&a_out);
    assert_success(&b_out);
    let beta_after_reset = git_out(&beta, &["rev-parse", "beta"]);
    assert_ne!(beta_after_reset, beta_tip, "beta's reset must have run");

    // Undoing alpha's command puts alpha's own change back and nothing else.
    // Removing the branch created by alpha's command now requires an explicit
    // person at a terminal, even with --yes.
    let out = m.flash_in(&alpha, "y\n", &["undo", "--yes"]);
    assert_success(&out);
    assert_eq!(
        git_out(&alpha, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "alpha"
    );
    assert_eq!(
        git_out(&m.workspace, &["branch", "--list", "alpha-topic"]),
        "",
        "the branch alpha's command created must go"
    );
    assert_eq!(
        git_out(&beta, &["rev-parse", "beta"]),
        beta_after_reset,
        "beta was moved by beta's command, not alpha's: {}",
        text(&out)
    );
    assert!(!beta.join("b.txt").exists());
}

#[test]
fn two_worktrees_running_guarded_commands_at_the_same_time_both_succeed_and_undo() {
    let m = machine();
    let a = linked(&m, "alpha");
    let b = linked(&m, "beta");
    for round in 0..4 {
        commit_file(&a, &format!("a{round}.txt"), "alpha work");
        commit_file(&b, &format!("b{round}.txt"), "beta work");
        let a_tip = git_out(&a, &["rev-parse", "HEAD"]);
        let b_tip = git_out(&b, &["rev-parse", "HEAD"]);
        let barrier = Barrier::new(2);
        let (a_out, b_out) = std::thread::scope(|scope| {
            let ta = scope.spawn(|| {
                barrier.wait();
                m.guard_in(&a, &["reset", "--hard", "HEAD~1"])
            });
            let tb = scope.spawn(|| {
                barrier.wait();
                m.guard_in(&b, &["reset", "--hard", "HEAD~1"])
            });
            (ta.join().expect("a"), tb.join().expect("b"))
        });
        assert_success(&a_out);
        assert_success(&b_out);
        assert_ne!(git_out(&a, &["rev-parse", "alpha"]), a_tip);
        assert_ne!(git_out(&b, &["rev-parse", "beta"]), b_tip);

        assert_success(&undo(&m, &a));
        assert_success(&undo(&m, &b));
        assert_eq!(git_out(&a, &["rev-parse", "alpha"]), a_tip, "round {round}");
        assert_eq!(git_out(&b, &["rev-parse", "beta"]), b_tip, "round {round}");
        assert_eq!(git_out(&a, &["status", "--porcelain"]), "");
        assert_eq!(git_out(&b, &["status", "--porcelain"]), "");
    }
}

// ---- sha256 repositories ---------------------------------------------------

#[test]
fn a_sha256_repository_gets_paired_checkpoints_and_undo() {
    let m = machine_with(&["--object-format=sha256"]);
    assert_eq!(git_out(&m.workspace, &["rev-parse", "HEAD"]).len(), 64);
    let wt = linked(&m, "feat");
    commit_file(&wt, "f.txt", "feature work");
    let tip = git_out(&wt, &["rev-parse", "HEAD"]);
    assert_eq!(tip.len(), 64);

    assert_success(&m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]));
    let wt_vault = vault_of(&m, &wt);
    let guard = latest_guard_snapshot(&wt_vault)
        .expect("history")
        .expect("guard snapshot");
    let record = pair::read(wt_vault.root(), guard)
        .expect("read record")
        .expect("pair record");
    assert!(
        record.refs_before.values().all(|oid| oid.len() == 64),
        "{:?}",
        record.refs_before
    );
    assert!(record.refs_after.is_some());

    assert_success(&undo(&m, &wt));
    assert_eq!(git_out(&wt, &["rev-parse", "feat"]), tip);
    assert_eq!(
        fs::read_to_string(wt.join("f.txt")).expect("restored"),
        "feature work"
    );
}

#[test]
fn a_sha256_repository_without_a_worktree_still_checkpoints_and_undoes() {
    let m = machine_with(&["--object-format=sha256"]);
    m.write("scratch.txt", "untracked work");
    assert_success(&m.guard(&["clean", "-fd"]));
    assert!(!m.path("scratch.txt").exists());
    assert_success(&undo(&m, &m.workspace));
    assert_eq!(m.read("scratch.txt"), "untracked work");
}

// ---- extensions.worktreeConfig ---------------------------------------------

#[test]
fn a_clean_filter_in_config_worktree_makes_a_read_only_command_guarded() {
    // Git does not read aliases from config.worktree, but it does run a
    // `filter.*.clean` program from there. A command that would otherwise pass
    // straight through must be treated as guarded when only this worktree has
    // one. `status` is not a command Flash can undo in a linked worktree, so
    // guarded means blocked, and Git must not run.
    let m = machine();
    git(
        &m.workspace,
        &["config", "extensions.worktreeConfig", "true"],
    );
    let wt = linked(&m, "feat");
    let wt_vault = vault_of(&m, &wt);

    assert_success(&m.guard_in(&wt, &["status", "--short"]));
    assert!(
        latest_guard_snapshot(&wt_vault).expect("history").is_none(),
        "with no filter, status must pass through without a snapshot"
    );

    let marker = m.temp.path().join("filter-ran");
    let filter = format!("touch '{}'; cat", marker.display());
    git(&wt, &["config", "--worktree", "filter.keep.clean", &filter]);
    fs::write(wt.join(".gitattributes"), "*.txt filter=keep\n").expect("attributes");
    fs::write(wt.join("note.txt"), "needs the filter").expect("write");
    let admin = PathBuf::from(git_out(&wt, &["rev-parse", "--absolute-git-dir"]));
    assert!(admin.join("config.worktree").is_file(), "{admin:?}");

    let out = m.guard_in(&wt, &["status", "--short"]);
    assert!(!out.status.success(), "{}", stdout(&out));
    assert!(stderr(&out).contains("BLOCKED"), "{}", stderr(&out));
    assert!(!marker.exists(), "the filter program must not have run");
    assert!(
        latest_guard_snapshot(&wt_vault).expect("history").is_none(),
        "a blocked command leaves no snapshot"
    );
}

#[test]
fn reset_and_undo_work_when_the_repository_uses_worktree_config() {
    let m = machine();
    git(
        &m.workspace,
        &["config", "extensions.worktreeConfig", "true"],
    );
    let wt = linked(&m, "feat");
    git(&wt, &["config", "--worktree", "core.abbrev", "12"]);
    commit_file(&wt, "f.txt", "feature work");
    let tip = git_out(&wt, &["rev-parse", "HEAD"]);

    assert_success(&m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]));
    assert!(!wt.join("f.txt").exists());
    assert_success(&undo(&m, &wt));
    assert_eq!(git_out(&wt, &["rev-parse", "feat"]), tip);
    assert!(wt.join("f.txt").exists());
}

#[test]
fn undo_restores_a_config_worktree_the_command_changed() {
    let m = machine();
    git(
        &m.workspace,
        &["config", "extensions.worktreeConfig", "true"],
    );
    let wt = linked(&m, "feat");
    git(&wt, &["config", "--worktree", "user.name", "Before"]);
    let admin = PathBuf::from(git_out(&wt, &["rev-parse", "--absolute-git-dir"]));
    let before = fs::read_to_string(admin.join("config.worktree")).expect("config.worktree");

    assert_success(&m.guard_in(&wt, &["clean", "-fdx"]));
    git(&wt, &["config", "--worktree", "user.name", "After"]);
    assert_success(&undo(&m, &wt));
    assert_eq!(
        fs::read_to_string(admin.join("config.worktree")).expect("config.worktree"),
        before
    );
}

// ---- a bare main repository ------------------------------------------------

/// A bare repository with one commit and a linked worktree of it that has its
/// own vault. There is no main working tree to protect.
fn bare_with_worktree(m: &Machine) -> (PathBuf, PathBuf) {
    let bare = m.temp.path().join("bare.git");
    git(
        m.temp.path(),
        &[
            "clone",
            "--bare",
            m.workspace.to_str().expect("UTF-8"),
            "bare.git",
        ],
    );
    let wt = m.temp.path().join("bare-wt");
    git(
        &bare,
        &["worktree", "add", "-b", "feat", wt.to_str().expect("UTF-8")],
    );
    git(&wt, &["config", "user.email", "flash@example.com"]);
    git(&wt, &["config", "user.name", "Flash Test"]);
    (bare, enrol(m, &wt))
}

#[test]
fn a_worktree_of_a_bare_repository_stays_blocked_and_nothing_changes() {
    let m = machine();
    let (bare, wt) = bare_with_worktree(&m);
    commit_file(&wt, "f.txt", "feature work");
    let tip = git_out(&wt, &["rev-parse", "HEAD"]);
    let wt_history = history(&vault_of(&m, &wt)).expect("history").len();

    for args in [
        &["reset", "--hard", "HEAD~1"][..],
        &["clean", "-fdx"][..],
        &["checkout", "-b", "other"][..],
    ] {
        let out = m.guard_in(&wt, args);
        assert!(!out.status.success(), "{args:?} ran: {}", stdout(&out));
        assert!(stderr(&out).contains("BLOCKED"), "{}", stderr(&out));
    }
    assert!(wt.join("f.txt").exists(), "Git must not have run");
    assert_eq!(git_out(&wt, &["rev-parse", "feat"]), tip);
    assert_eq!(
        git_out(&bare, &["branch", "--list", "other"]),
        "",
        "no branch may be created"
    );
    assert_eq!(
        history(&vault_of(&m, &wt)).expect("history").len(),
        wt_history,
        "no snapshot may be taken for a command that is blocked"
    );
    assert!(
        !project::vault_path(&m.home, &bare)
            .expect("vault path")
            .exists(),
        "a bare repository is never auto-enrolled"
    );
}

// ---- Git pruned the commit an undo needs -----------------------------------

#[test]
fn undo_fails_and_moves_no_branch_when_git_pruned_the_commit_it_would_restore() {
    let m = machine();
    let wt = linked(&m, "feat");
    commit_file(&wt, "f.txt", "feature work");
    let tip = git_out(&wt, &["rev-parse", "HEAD"]);
    assert_success(&m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]));
    let after_reset = git_out(&wt, &["rev-parse", "feat"]);
    let main_tip = git_out(&m.workspace, &["rev-parse", "main"]);

    // Someone expires every reflog and prunes: the commit is gone for good.
    let admin = PathBuf::from(git_out(&wt, &["rev-parse", "--absolute-git-dir"]));
    let _ = fs::remove_file(admin.join("ORIG_HEAD"));
    git(&m.workspace, &["reflog", "expire", "--expire=now", "--all"]);
    git(&m.workspace, &["gc", "--prune=now", "--quiet"]);
    let probe = Command::new(find_git())
        .arg("-C")
        .arg(&m.workspace)
        .args(["cat-file", "-e", &tip])
        .output()
        .expect("cat-file");
    assert!(
        !probe.status.success(),
        "the commit should have been pruned"
    );
    let wt_history = history(&vault_of(&m, &wt)).expect("history").len();
    let main_history = history(&vault_of(&m, &m.workspace)).expect("history").len();

    let out = undo(&m, &wt);
    assert!(!out.status.success(), "{}", text(&out));
    let message = text(&out);
    assert!(message.contains("refs/heads/feat"), "{message}");
    assert!(message.contains("nothing was restored"), "{message}");
    assert_eq!(git_out(&wt, &["rev-parse", "feat"]), after_reset);
    assert_eq!(git_out(&m.workspace, &["rev-parse", "main"]), main_tip);
    assert!(!wt.join("f.txt").exists(), "no file may be restored either");
    assert_eq!(
        git_out(&wt, &["status", "--porcelain"]),
        "",
        "the worktree must be left as it was"
    );
    // A refused undo takes no snapshot of its own in either vault.
    assert_eq!(
        history(&vault_of(&m, &wt)).expect("history").len(),
        wt_history
    );
    assert_eq!(
        history(&vault_of(&m, &m.workspace)).expect("history").len(),
        main_history
    );
}

#[test]
fn a_dot_bare_layout_with_a_git_pointer_file_stays_blocked() {
    // The popular `git clone --bare url proj/.bare` layout: `proj/.git` is a
    // file pointing at `.bare`, and worktrees sit beside it.
    let m = machine();
    let project_dir = m.temp.path().join("proj");
    fs::create_dir_all(&project_dir).expect("proj dir");
    git(
        &project_dir,
        &[
            "clone",
            "--bare",
            m.workspace.to_str().expect("UTF-8"),
            ".bare",
        ],
    );
    fs::write(project_dir.join(".git"), "gitdir: ./.bare\n").expect("pointer file");
    let wt = project_dir.join("feat");
    git(
        &project_dir,
        &["worktree", "add", "-b", "feat", wt.to_str().expect("UTF-8")],
    );
    let wt = enrol(&m, &wt);
    git(&wt, &["config", "user.email", "flash@example.com"]);
    git(&wt, &["config", "user.name", "Flash Test"]);
    commit_file(&wt, "f.txt", "feature work");

    let out = m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]);
    assert!(!out.status.success(), "{}", stdout(&out));
    assert!(stderr(&out).contains("BLOCKED"), "{}", stderr(&out));
    assert!(wt.join("f.txt").exists(), "Git must not have run");
}

#[test]
fn a_main_repository_marked_core_bare_stays_blocked() {
    let m = machine();
    let wt = linked(&m, "feat");
    commit_file(&wt, "f.txt", "feature work");
    git(&m.workspace, &["config", "core.bare", "true"]);

    let out = m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]);
    assert!(
        !out.status.success(),
        "a bare main repository must block; it ran: {}",
        text(&out)
    );
    assert!(stderr(&out).contains("BLOCKED"), "{}", stderr(&out));
    assert!(wt.join("f.txt").exists(), "Git must not have run");
}
