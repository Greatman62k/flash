//! A paired undo that cannot take its safety copies must change nothing: the
//! branch heads move first, so a refusal after that would leave it half done.

use super::*;

#[test]
fn undo_changes_nothing_when_either_vault_has_no_room() {
    for full in ["worktree", "main repository"] {
        let m = machine();
        let wt = linked(&m, "feat");
        commit_file(&wt, "f.txt", "feature work");
        assert_success(&m.guard_in(&wt, &["reset", "--hard", "HEAD~1"]));
        let tip = git_out(&wt, &["rev-parse", "feat"]);
        let workspace = if full == "worktree" {
            &wt
        } else {
            &m.workspace
        };
        let limit = project::vault_path(&m.home, workspace)
            .expect("vault path")
            .join("MAX_BYTES");
        fs::write(&limit, "1").expect("size limit");

        let out = undo(&m, &wt, &[]);
        assert!(!out.status.success(), "{full}: {}", stdout(&out));
        assert!(
            stderr(&out).contains("size limit"),
            "{full}: {}",
            stderr(&out)
        );
        assert_eq!(git_out(&wt, &["rev-parse", "feat"]), tip, "{full}");
        assert_eq!(git_out(&wt, &["status", "--porcelain"]), "", "{full}");

        // With room again the same undo works.
        fs::remove_file(&limit).expect("remove limit");
        assert_success(&undo(&m, &wt, &[]));
        assert!(wt.join("f.txt").exists(), "{full}");
    }
}
