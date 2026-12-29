//! A vault over its size limit must not stop a paired undo: the limit refuses
//! new saves, not the use of saves already made.

use super::*;

#[test]
fn a_size_limit_on_either_vault_does_not_stop_a_paired_undo() {
    for full in ["worktree", "main repository"] {
        let m = machine();
        let wt = linked(&m, "feat");
        commit_file(&wt, "f.txt", "feature work");
        assert_success(&m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]));
        let workspace = if full == "worktree" {
            &wt
        } else {
            &m.workspace
        };
        let limit = project::vault_path(&m.home, workspace)
            .expect("vault path")
            .join("MAX_BYTES");
        fs::write(&limit, "1").expect("size limit");

        assert_success(&undo(&m, &wt, &[]));
        assert!(wt.join("f.txt").exists(), "{full}");
        assert_eq!(git_out(&wt, &["status", "--porcelain"]), "", "{full}");
    }
}

#[test]
fn git_does_not_run_when_the_save_of_the_main_repository_fills_its_vault() {
    let m = machine();
    let wt = linked(&m, "feat");
    commit_file(&wt, "f.txt", "feature work");
    let limit = m.vault_root().join("MAX_BYTES");
    // Room for nothing but the start of the save.
    fs::write(&limit, "1").expect("size limit");
    let said = stderr(&m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]));
    let used: u64 = said
        .split(" uses ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .and_then(|number| number.parse().ok())
        .unwrap_or_else(|| panic!("no size in {said}"));
    fs::write(&limit, (used + 1).to_string()).expect("size limit");

    let out = m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]);

    assert!(!out.status.success(), "{}", stderr(&out));
    assert!(stderr(&out).contains("size limit"), "{}", stderr(&out));
    assert!(wt.join("f.txt").exists());
}
