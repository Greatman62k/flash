use std::fs;
use std::path::{Path, PathBuf};

use tempfile::{TempDir, tempdir};

use super::git_state::whole_git_dirs;
use super::{WatchConfig, save_if_changed_events};
use crate::restore::restore_to_new_dir;
use crate::vault::Vault;

fn saved_workspace() -> (TempDir, PathBuf, Vault) {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("ws");
    fs::create_dir_all(workspace.join(".git")).expect("git dir");
    fs::write(workspace.join(".git/HEAD"), "old head").expect("head");
    fs::write(workspace.join("work.txt"), "old").expect("work");
    let vault = Vault::create(&temp.path().join("vault")).expect("vault");
    save_if_changed_events(&vault, &workspace, &WatchConfig::default(), true, &[])
        .expect("first save");
    (temp, workspace, vault)
}

/// A file Flash refuses to store, so that `.git` cannot be saved.
fn break_git(workspace: &Path) {
    fs::File::create(workspace.join(".git/huge"))
        .and_then(|file| file.set_len(2 * 1024 * 1024 * 1024))
        .expect("sparse file");
}

#[test]
fn files_are_still_saved_when_the_git_directory_cannot_be() {
    for full in [false, true] {
        let (temp, workspace, vault) = saved_workspace();
        break_git(&workspace);
        fs::write(workspace.join("work.txt"), "new").expect("edit");
        let events = [PathBuf::from(".git/huge"), PathBuf::from("work.txt")];

        let result =
            save_if_changed_events(&vault, &workspace, &WatchConfig::default(), full, &events);

        assert!(result.is_err(), "the problem is still reported");
        let head = vault.read_head().expect("head").expect("snapshot");
        let out = temp.path().join("out");
        restore_to_new_dir(&vault, head, &out).expect("restore");
        assert_eq!(
            fs::read_to_string(out.join("work.txt")).expect("work"),
            "new"
        );
        assert_eq!(
            fs::read_to_string(out.join(".git/HEAD")).expect("head"),
            "old head"
        );
        assert!(!out.join(".git/huge").exists());
    }
}

#[test]
fn a_change_inside_a_git_directory_covers_all_of_it() {
    let paths = [".git/refs/heads/main", "a/.git/index", "src/.github/x", "f"];
    let widened = whole_git_dirs(&paths.map(PathBuf::from));
    assert_eq!(
        widened,
        [".git", "a/.git", "src/.github/x", "f"].map(PathBuf::from)
    );
}
