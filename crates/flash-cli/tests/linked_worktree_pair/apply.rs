//! `git apply` in a linked worktree: it is paired like the other allowlisted
//! commands, `flash undo` reverses it, and the options that write outside the
//! worktree stay blocked.

use super::*;

/// A worktree with two committed files, and a patch outside it that changes
/// one, deletes the other and adds a third.
fn worktree_and_patch(m: &Machine) -> (PathBuf, String) {
    let wt = linked(m, "feat");
    commit_file(&wt, "keep.txt", "one\ntwo\nthree\n");
    commit_file(&wt, "gone.txt", "to be deleted\n");
    fs::write(wt.join("keep.txt"), "one\nTWO\nthree\n").expect("modify");
    fs::remove_file(wt.join("gone.txt")).expect("delete");
    fs::write(wt.join("new.txt"), "added\n").expect("add");
    git(&wt, &["add", "-A"]);
    let patch = m.temp.path().join("change.patch");
    let patch = patch.to_str().expect("UTF-8 temp path").to_string();
    git(&wt, &["diff", "--cached", "--output", &patch]);
    git(&wt, &["reset", "--hard"]);
    (wt, patch)
}

fn state(wt: &Path) -> (String, String, String, bool) {
    (
        fs::read_to_string(wt.join("keep.txt")).expect("keep.txt"),
        fs::read_to_string(wt.join("gone.txt")).unwrap_or_default(),
        git_out(wt, &["status", "--porcelain"]),
        wt.join("new.txt").exists(),
    )
}

#[test]
fn apply_is_undone_with_and_without_the_index() {
    for mode in [&[][..], &["--index"], &["--cached"], &["--3way"]] {
        let m = machine();
        let (wt, patch) = worktree_and_patch(&m);
        // Work that was never committed must survive the undo.
        fs::write(wt.join("notes.txt"), "mine\n").expect("untracked");
        let before = state(&wt);
        let head = git_out(&wt, &["rev-parse", "HEAD"]);

        let mut args = vec!["apply"];
        args.extend_from_slice(mode);
        args.push(&patch);
        assert_success(&m.guard_in(&wt, &args));
        assert_ne!(state(&wt), before, "{mode:?}: the patch did nothing");

        assert_success(&undo(&m, &wt, &[]));
        assert_eq!(state(&wt), before, "{mode:?}");
        assert_eq!(git_out(&wt, &["rev-parse", "HEAD"]), head, "{mode:?}");
        assert_eq!(
            fs::read_to_string(wt.join("notes.txt")).expect("notes"),
            "mine\n"
        );
    }
}

#[test]
fn a_conflicted_three_way_apply_is_undone() {
    let m = machine();
    let (wt, patch) = worktree_and_patch(&m);
    commit_file(&wt, "keep.txt", "one\nelse\nthree\n");
    let before = state(&wt);

    let out = m.guard_in(&wt, &["apply", "--3way", &patch]);
    assert!(
        !out.status.success(),
        "expected a conflict: {}",
        stdout(&out)
    );
    assert!(!git_out(&wt, &["ls-files", "--unmerged"]).is_empty());

    assert_success(&undo(&m, &wt, &[]));
    assert_eq!(state(&wt), before);
    assert_eq!(git_out(&wt, &["ls-files", "--unmerged"]), "");
}

#[test]
fn rejected_hunks_are_removed_by_undo() {
    let m = machine();
    let (wt, patch) = worktree_and_patch(&m);
    commit_file(&wt, "keep.txt", "one\nelse\nthree\n");
    let before = state(&wt);

    let out = m.guard_in(&wt, &["apply", "--reject", &patch]);
    assert!(!out.status.success(), "expected a reject: {}", stdout(&out));
    assert!(wt.join("keep.txt.rej").exists());

    assert_success(&undo(&m, &wt, &[]));
    assert!(!wt.join("keep.txt.rej").exists());
    assert_eq!(state(&wt), before);
}

#[test]
fn apply_that_overwrites_a_file_in_a_skipped_folder_is_undone() {
    let m = machine();
    let wt = linked(&m, "feat");
    commit_file(&wt, ".gitignore", "node_modules/\n");
    let file = wt.join("node_modules/pkg/index.js");
    fs::create_dir_all(file.parent().expect("parent")).expect("dirs");
    fs::write(&file, "original\n").expect("ignored file");
    let patch = m.temp.path().join("deps.patch");
    fs::write(
        &patch,
        "--- a/node_modules/pkg/index.js\n+++ b/node_modules/pkg/index.js\n@@ -1 +1 @@\n-original\n+patched\n",
    )
    .expect("patch");

    assert_success(&m.guard_in(&wt, &["apply", patch.to_str().expect("UTF-8")]));
    assert_eq!(fs::read_to_string(&file).expect("patched"), "patched\n");

    assert_success(&undo(&m, &wt, &[]));
    assert_eq!(fs::read_to_string(&file).expect("restored"), "original\n");
}

#[test]
fn apply_options_that_write_outside_the_worktree_stay_blocked() {
    let m = machine();
    let (wt, patch) = worktree_and_patch(&m);
    let before = state(&wt);
    let outside = m.temp.path().join("fake-ancestor");
    let ancestor = format!("--build-fake-ancestor={}", outside.display());
    for args in [
        &["apply", "--unsafe-paths", &patch][..],
        &["apply", "--unsafe", &patch],
        &["apply", &patch, "--unsafe-paths"],
        &["apply", &ancestor, &patch],
        &[
            "apply",
            "--build-fake",
            outside.to_str().expect("UTF-8"),
            &patch,
        ],
    ] {
        blocked_without_changes(&m, &wt, args);
    }
    assert!(!outside.exists());
    assert_eq!(state(&wt), before);
}

#[test]
fn a_patch_naming_a_path_outside_the_worktree_is_refused_by_git() {
    let m = machine();
    let wt = linked(&m, "feat");
    let patch = m.temp.path().join("escape.patch");
    fs::write(
        &patch,
        "--- /dev/null\n+++ b/x.txt\n@@ -0,0 +1 @@\n+escaped\n",
    )
    .expect("patch");
    let patch = patch.to_str().expect("UTF-8");

    let out = m.guard_in(&wt, &["apply", "--directory=..", patch]);
    assert!(!out.status.success(), "ran: {}", stdout(&out));
    assert!(!m.temp.path().join("x.txt").exists());
}

#[test]
fn a_read_only_apply_afterwards_does_not_hide_the_real_one() {
    for option in ["--stat", "--numstat", "--summary", "--check"] {
        let m = machine();
        let (wt, patch) = worktree_and_patch(&m);
        let before = state(&wt);
        assert_success(&m.guard_in(&wt, &["apply", &patch]));
        // `--check` fails here, since the patch is already in; it changes
        // nothing either way.
        m.guard_in(&wt, &["apply", option, &patch]);

        assert_success(&undo(&m, &wt, &[]));
        assert_eq!(state(&wt), before, "{option}");
    }
}
