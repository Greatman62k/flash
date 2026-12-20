mod common;

use std::fs;

use common::{machine, stderr, stdout};

#[test]
fn stale_real_git_path_falls_back_for_safe_and_guarded_commands() {
    let m = machine();
    fs::write(m.home.join("real-git"), b"/definitely/missing/git\n").expect("replace real-git");

    let status = m.guard(&["status"]);
    assert!(
        status.status.success(),
        "safe status failed: {}",
        stderr(&status)
    );
    assert!(stderr(&status).contains("saved real Git path"));
    let saved_after_repair = fs::read_to_string(m.home.join("real-git")).expect("repaired record");
    assert!(std::path::Path::new(saved_after_repair.trim()).is_file());

    fs::write(m.workspace.join("tracked.txt"), b"modified before reset").expect("modify file");
    let before = m.snapshots().len();
    let reset = m.guard(&["reset", "--hard"]);
    assert!(
        reset.status.success(),
        "guarded reset failed: {}",
        stderr(&reset)
    );
    assert!(
        m.snapshots().len() > before,
        "fallback bypassed the guard checkpoint"
    );
    let undo = m.flash("none", &["undo", "--yes"]);
    assert!(undo.status.success(), "undo failed: {}", stderr(&undo));
    assert_eq!(
        fs::read(m.workspace.join("tracked.txt")).expect("restored file"),
        b"modified before reset"
    );
    let events = fs::read_to_string(m.home.join("events.log")).expect("events log");
    assert!(events.contains("real-git-fallback"));
}

#[test]
fn non_git_executable_in_real_git_record_is_detected_and_recovered() {
    let m = machine();
    fs::write(m.home.join("real-git"), b"/bin/false\n")
        .expect("replace saved Git path with non-Git executable");
    let status = m.guard(&["status"]);
    assert!(status.status.success(), "{}", stderr(&status));
    let repaired = fs::read_to_string(m.home.join("real-git")).expect("read repaired Git path");
    assert_ne!(repaired.trim(), "/bin/false");
    let events = fs::read_to_string(m.home.join("events.log")).expect("read Flash event log");
    assert!(
        events.contains("real-git-fallback"),
        "stale Git fallback was not recorded"
    );
}

#[test]
fn submodule_git_is_still_blocked_after_on_repro() {
    let m = machine();
    let source = m.temp.path().join("source");
    common::new_repo(&source);
    let add = std::process::Command::new(common::find_git())
        .current_dir(&m.workspace)
        .args(["-c", "protocol.file.allow=always", "submodule", "add"])
        .arg(&source)
        .arg("nested")
        .output()
        .expect("submodule add");
    assert!(
        add.status.success(),
        "{}",
        String::from_utf8_lossy(&add.stderr)
    );
    common::git(&m.workspace, &["commit", "-am", "submodule"]);
    let sub = m.workspace.join("nested");
    let _ = m.flash_in(&sub, "none", &["on"]);
    let guard = m.guard_in(&sub, &["reset", "--hard"]);
    assert!(
        !guard.status.success(),
        "expected unsupported submodule to be blocked"
    );
    assert!(stderr(&guard).contains("BLOCKED"), "{}", stderr(&guard));
}

#[test]
fn plumbing_output_commands_are_checkpointed_end_to_end() {
    let cases: &[(&[&str], &str)] = &[
        (
            &["diff-tree", "--output=out.txt", "--root", "-r", "HEAD"],
            "out.txt",
        ),
        (&["diff-files", "--output=out.txt"], "out.txt"),
        (
            &[
                "range-diff",
                "--output=out.txt",
                "HEAD~1..HEAD",
                "HEAD~1..HEAD",
            ],
            "out.txt",
        ),
        (&["diff-index", "--output=out.txt", "HEAD"], "out.txt"),
        (&["whatchanged", "--output=out.txt"], "out.txt"),
        (&["shortlog", "--output=out.txt", "HEAD"], "out.txt"),
        (&["blame", "--output=out.txt", "tracked.txt"], "out.txt"),
        (&["annotate", "--output=out.txt", "tracked.txt"], "out.txt"),
        (&["rev-list", "--output=out.txt", "HEAD"], "out.txt"),
        (&["reflog", "show", "--output=out.txt"], "out.txt"),
        (&["stash", "list", "--output=out.txt"], "out.txt"),
        (&["stash", "show", "--output=out.txt"], "out.txt"),
        (&["diff", "--output=out.txt"], "out.txt"),
        (&["log", "--output=out.txt"], "out.txt"),
        (&["log", "--output", "out.txt"], "out.txt"),
        (&["show", "--output=out.txt", "HEAD"], "out.txt"),
    ];
    for (i, (args, output_file)) in cases.iter().enumerate() {
        let m = machine();
        if args.first() == Some(&"stash") {
            fs::write(m.workspace.join("stash-me.txt"), b"stash content")
                .expect("write stash file");
            common::git(&m.workspace, &["stash", "push", "-u", "-m", "audit"]);
        }
        if args.first() == Some(&"range-diff") {
            common::git(
                &m.workspace,
                &["commit", "--allow-empty", "-m", "second commit"],
            );
        }
        let before = m.snapshots().len();
        let adapted;
        let effective_args: &[&str] =
            if args.first() == Some(&"whatchanged") && whatchanged_needs_flag(&m.workspace) {
                adapted = vec!["whatchanged", "--i-still-use-this", "--output=out.txt"];
                &adapted
            } else {
                args
            };
        let output = m.guard(effective_args);
        let after = m.snapshots().len();
        eprintln!(
            "OUTPUT CASE {i} {args:?}: success={} snapshots={before}->{after} stdout={} stderr={}",
            output.status.success(),
            stdout(&output),
            stderr(&output)
        );
        assert!(
            after > before,
            "no pre-command snapshot for {effective_args:?}"
        );
        assert!(
            output.status.success(),
            "real Git failed for {effective_args:?}: {}",
            stderr(&output)
        );
        assert!(
            m.workspace.join(output_file).is_file(),
            "no output file for {effective_args:?}"
        );
    }
}

/// Git 2.53 started refusing `git whatchanged` without `--i-still-use-this`.
fn whatchanged_needs_flag(workspace: &std::path::Path) -> bool {
    let probe = std::process::Command::new(common::find_git())
        .arg("-C")
        .arg(workspace)
        .args(["whatchanged", "--output=out.txt"])
        .output()
        .expect("probe whatchanged");
    let _ = fs::remove_file(workspace.join("out.txt"));
    String::from_utf8_lossy(&probe.stderr).contains("i-still-use-this")
}

#[test]
fn clean_no_dry_run_overrides_dry_run_and_is_checkpointed() {
    let m = machine();
    let untracked = m.workspace.join("dangerous-untracked.txt");
    fs::write(&untracked, b"must survive undo").expect("create untracked file");
    let before = m.snapshots().len();
    let output = m.guard(&["clean", "-fdn", "--no-dry-run"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        !untracked.exists(),
        "test command must actually delete the untracked file"
    );
    assert!(
        m.snapshots().len() > before,
        "destructive clean ran without a checkpoint"
    );
    let undo = m.flash("none", &["undo", "--yes"]);
    assert!(undo.status.success(), "{}", stderr(&undo));
    assert_eq!(
        fs::read(untracked).expect("restored untracked file"),
        b"must survive undo"
    );
}

#[test]
fn configured_external_diff_helper_forces_a_checkpoint_before_execution() {
    use std::os::unix::fs::PermissionsExt;

    let m = machine();
    let helper = m.workspace.join("external-diff-helper.sh");
    let sentinel = m.workspace.join("external-diff-helper-ran");
    fs::write(
        &helper,
        format!("#!/bin/sh\n: > '{}'\nexit 0\n", sentinel.display()),
    )
    .expect("write external diff helper");
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755))
        .expect("make helper executable");
    fs::write(
        m.workspace.join("tracked.txt"),
        b"changed for external diff",
    )
    .expect("modify tracked file");
    let before = m.snapshots().len();
    let config = format!("diff.external={}", helper.display());
    let output = m.guard(&["-c", &config, "diff"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(sentinel.is_file(), "external diff helper did not execute");
    assert!(
        m.snapshots().len() > before,
        "external helper ran without a pre-command checkpoint"
    );
    let undo = m.flash("none", &["undo", "--yes"]);
    assert!(undo.status.success(), "{}", stderr(&undo));
    assert!(
        !sentinel.exists(),
        "undo did not restore state from before the external helper ran"
    );
}

#[test]
fn worktree_move_from_the_main_repository_is_checkpointed() {
    let m = machine();
    let wt = common::linked::linked(&m, "feat");
    let user_file = wt.join("move-user-work.txt");
    fs::write(&user_file, b"preserve through move").expect("create worktree file");
    let moved = m.temp.path().join("moved-feature-worktree");
    let before = m.snapshots().len();
    let output = m.guard(&[
        "worktree",
        "move",
        wt.to_str().expect("old worktree path"),
        moved.to_str().expect("new worktree path"),
    ]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(
        m.snapshots().len() > before,
        "move ran without a checkpoint"
    );
    assert_eq!(
        fs::read(moved.join("move-user-work.txt")).expect("file moved with worktree"),
        b"preserve through move"
    );
}
