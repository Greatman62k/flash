mod common;

use std::fs;
use std::os::unix::process::CommandExt;

use common::{machine, stderr, stdout};

#[test]
fn rebase_update_refs_is_blocked_in_a_linked_worktree() {
    let m = machine();
    let wt = common::linked::linked(&m, "feat");
    common::linked::commit_file(&wt, "one.txt", "one");
    common::git(&wt, &["branch", "topic"]);
    common::linked::commit_file(&wt, "two.txt", "two");
    common::linked::commit_file(&m.workspace, "main-only.txt", "main moved");

    let topic_before = common::linked::git_out(&wt, &["rev-parse", "topic"]);
    let output = m.guard_in(&wt, &["rebase", "--update-refs", "main"]);
    eprintln!(
        "REBASE UPDATE-REFS: success={} stdout={} stderr={}",
        output.status.success(),
        stdout(&output),
        stderr(&output)
    );
    assert!(
        !output.status.success(),
        "rebase --update-refs must be blocked until every changed branch can be paired"
    );
    assert_eq!(
        common::linked::git_out(&wt, &["rev-parse", "topic"]),
        topic_before
    );
}

#[test]
fn rebase_update_refs_configuration_is_blocked_in_a_linked_worktree() {
    let m = machine();
    let wt = common::linked::linked(&m, "feat");
    common::git(&m.workspace, &["config", "rebase.updateRefs", "true"]);
    let out = m.guard_in(&wt, &["rebase", "main"]);
    assert!(!out.status.success(), "{}", stdout(&out));
    assert!(stderr(&out).contains("BLOCKED"), "{}", stderr(&out));
}

#[test]
fn git_long_option_abbreviation_for_update_refs_is_blocked() {
    let m = machine();
    let wt = common::linked::linked(&m, "feat");
    common::linked::commit_file(&wt, "one.txt", "one");
    common::git(&wt, &["branch", "topic"]);
    common::linked::commit_file(&wt, "two.txt", "two");
    common::linked::commit_file(&m.workspace, "main-only.txt", "main moved");
    let before = common::linked::git_out(&wt, &["rev-parse", "topic"]);
    let output = m.guard_in(&wt, &["rebase", "--update", "main"]);
    assert!(
        !output.status.success(),
        "Git option abbreviation --update must be blocked"
    );
    assert!(
        stderr(&output).contains("beyond the branch"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        common::linked::git_out(&wt, &["rev-parse", "topic"]),
        before
    );
}

#[test]
fn submodule_recurse_configuration_is_blocked_in_a_linked_worktree() {
    let m = machine();
    let wt = common::linked::linked(&m, "feat");
    common::git(&m.workspace, &["config", "submodule.recurse", "true"]);
    let out = m.guard_in(&wt, &["reset", "--hard"]);
    assert!(
        !out.status.success(),
        "reset with submodule.recurse=true must stay blocked"
    );
    assert!(stderr(&out).contains("BLOCKED"), "{}", stderr(&out));
}

#[test]
fn worktree_remove_from_inside_a_linked_worktree_is_blocked() {
    let m = machine();
    let wt = common::linked::linked(&m, "feat");
    let user_file = wt.join("uncommitted-user-work.txt");
    fs::write(&user_file, b"keep this work").expect("create worktree user file");
    let remove = m.guard_in(&wt, &["worktree", "remove", "--force", ".."]);
    assert!(
        !remove.status.success(),
        "a linked-worktree context must not remove a worktree outside its paired checkpoint"
    );
    assert!(
        stderr(&remove).contains("outside the linked-worktree paired-operation allowlist"),
        "{}",
        stderr(&remove)
    );
    assert!(wt.is_dir(), "blocked worktree remove deleted the target");
    assert_eq!(
        fs::read(user_file).expect("worktree file remains"),
        b"keep this work"
    );
}

#[test]
fn git_namespace_is_blocked_in_linked_worktrees_until_pair_records_it() {
    let m = machine();
    let wt = common::linked::linked(&m, "feat");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_flash"))
        .arg0("git")
        .current_dir(&wt)
        .env_clear()
        .env("HOME", m.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("FLASH_TRUST_DIR", &m.home)
        .env("GIT_NAMESPACE", "audit-test")
        .args(["reset", "--hard"])
        .output()
        .expect("run namespace-scoped guarded Git");
    assert!(
        !output.status.success(),
        "namespaced refs must not bypass paired recovery"
    );
    assert!(
        stderr(&output).contains("GIT_NAMESPACE"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn git_namespace_option_is_blocked_in_linked_worktrees() {
    let m = machine();
    let wt = common::linked::linked(&m, "feat");
    let output = m.guard_in(&wt, &["--namespace=audit-test", "reset", "--hard"]);
    assert!(
        !output.status.success(),
        "--namespace must not bypass the namespace block"
    );
    assert!(
        stderr(&output).contains("--namespace"),
        "{}",
        stderr(&output)
    );
    let spaced = m.guard_in(&wt, &["--namespace", "audit-test", "reset", "--hard"]);
    assert!(!spaced.status.success());
}

#[test]
fn relative_git_index_file_is_checked_from_the_worktree_top_too() {
    let m = machine();
    let sub = m.workspace.join("sub");
    fs::create_dir_all(&sub).expect("create subdirectory");
    // From `sub`, "../x" is inside the workspace by the current directory but
    // one level outside it when Git resolves it from the work tree's top.
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_flash"))
        .arg0("git")
        .current_dir(&sub)
        .env_clear()
        .env("HOME", m.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("FLASH_TRUST_DIR", &m.home)
        .env("GIT_INDEX_FILE", "../x")
        .args(["reset", "--hard"])
        .output()
        .expect("run guarded reset with relative index");
    assert!(!output.status.success(), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("GIT_INDEX_FILE points outside Flash's checkpoint coverage"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn worktree_move_from_a_linked_worktree_is_blocked() {
    let m = machine();
    let wt = common::linked::linked(&m, "feat");
    let moved = m.temp.path().join("moved-feature-worktree");
    let output = m.guard_in(
        &wt,
        &[
            "worktree",
            "move",
            wt.to_str().expect("old worktree path"),
            moved.to_str().expect("new worktree path"),
        ],
    );
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("outside the linked-worktree paired-operation allowlist"),
        "{}",
        stderr(&output)
    );
    assert!(wt.is_dir() && !moved.exists());
}
