use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::{TempDir, tempdir};

use super::*;

fn git(directory: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(args)
        .output()
        .expect("run git")
}

fn successful_git(directory: &Path, args: &[&str]) {
    let output = git(directory, args);
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn repository(temp: &TempDir, name: &str) -> PathBuf {
    let root = temp.path().join(name);
    fs::create_dir_all(&root).expect("create repository root");
    successful_git(&root, &["init", "-b", "main"]);
    successful_git(&root, &["config", "user.email", "flash@example.com"]);
    successful_git(&root, &["config", "user.name", "Flash Test"]);
    fs::write(root.join("tracked.txt"), b"tracked").expect("write tracked file");
    successful_git(&root, &["add", "tracked.txt"]);
    successful_git(&root, &["commit", "-m", "initial"]);
    fs::canonicalize(root).expect("canonicalize repository")
}

fn globals(directory: &Path) -> Vec<OsString> {
    vec![OsString::from("-C"), directory.as_os_str().to_os_string()]
}

#[test]
fn identifies_a_normal_main_worktree_as_project_local() {
    let temp = tempdir().expect("temp dir");
    let main = repository(&temp, "main");
    let layout = inspect(Path::new("git"), &globals(&main), &main).expect("inspect Git");
    assert!(
        matches!(layout, GitMetadataLayout::InProject { .. }),
        "{layout:?}"
    );
}

#[test]
fn an_external_common_directory_is_not_covered_by_the_project_vault() {
    let workspace_git = Path::new("/workspace/.git");
    assert!(metadata_is_inside_project(
        &workspace_git.join("objects"),
        workspace_git,
        workspace_git
    ));
    assert!(!metadata_is_inside_project(
        &workspace_git.join("objects"),
        Path::new("/shared/repository.git"),
        workspace_git
    ));
}

#[test]
fn identifies_a_linked_worktree_and_its_main_repository() {
    let temp = tempdir().expect("temp dir");
    let main = repository(&temp, "main");
    let worktree = temp.path().join("linked");
    successful_git(
        &main,
        &[
            "worktree",
            "add",
            "--detach",
            worktree.to_str().expect("UTF-8 temp path"),
        ],
    );
    let worktree = fs::canonicalize(worktree).expect("canonicalize worktree");

    let layout =
        inspect(Path::new("git"), &globals(&worktree), &worktree).expect("inspect linked worktree");
    match layout {
        GitMetadataLayout::LinkedWorktree {
            worktree_root,
            main_workspace,
            common_dir,
            git_dir,
        } => {
            assert_eq!(worktree_root, worktree);
            assert_eq!(main_workspace, main);
            assert_eq!(common_dir, main.join(".git"));
            assert!(git_dir.starts_with(common_dir.join("worktrees")));
        }
        other => panic!("expected linked-worktree metadata, got {other:?}"),
    }
}

#[test]
fn resolves_linked_common_metadata_from_a_worktree_subdirectory() {
    let temp = tempdir().expect("temp dir");
    let main = repository(&temp, "main");
    let worktree = temp.path().join("linked");
    successful_git(
        &main,
        &[
            "worktree",
            "add",
            "--detach",
            worktree.to_str().expect("UTF-8 temp path"),
        ],
    );
    let worktree = fs::canonicalize(worktree).expect("canonicalize worktree");
    let subdirectory = worktree.join("src");
    fs::create_dir(&subdirectory).expect("create worktree subdirectory");

    let layout = inspect(Path::new("git"), &globals(&subdirectory), &worktree)
        .expect("inspect linked worktree from subdirectory");
    assert!(
        matches!(layout, GitMetadataLayout::LinkedWorktree { .. }),
        "{layout:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_symlinked_common_worktrees_directory_is_not_treated_as_protected() {
    use std::os::unix::fs::symlink;

    let temp = tempdir().expect("temp dir");
    let main = repository(&temp, "main");
    let worktree = temp.path().join("linked");
    successful_git(
        &main,
        &[
            "worktree",
            "add",
            "--detach",
            worktree.to_str().expect("UTF-8 temp path"),
        ],
    );
    let worktree = fs::canonicalize(worktree).expect("canonicalize worktree");
    let git_dir_output = git(&worktree, &["rev-parse", "--absolute-git-dir"]);
    assert!(git_dir_output.status.success());
    let git_dir = PathBuf::from(
        String::from_utf8(git_dir_output.stdout)
            .expect("UTF-8 Git directory")
            .trim(),
    );
    let common_dir_output = git(&worktree, &["rev-parse", "--git-common-dir"]);
    assert!(common_dir_output.status.success());
    let common_dir = PathBuf::from(
        String::from_utf8(common_dir_output.stdout)
            .expect("UTF-8 Git common directory")
            .trim(),
    );
    let worktrees_dir = main.join(".git/worktrees");
    let moved_worktrees_dir = temp.path().join("external-worktrees");
    fs::rename(&worktrees_dir, &moved_worktrees_dir).expect("move admin directory");
    symlink(&moved_worktrees_dir, &worktrees_dir).expect("link external admin directory");

    let canonical_git_dir = fs::canonicalize(git_dir).expect("canonicalize private Git dir");
    let canonical_common_dir = fs::canonicalize(common_dir).expect("canonicalize common Git dir");
    assert!(linked_main_workspace(&worktree, &canonical_git_dir, &canonical_common_dir).is_none());
}

#[test]
fn a_linked_admin_directory_must_point_back_to_the_current_worktree() {
    let temp = tempdir().expect("temp dir");
    let main = repository(&temp, "main");
    let worktree = temp.path().join("linked");
    successful_git(
        &main,
        &[
            "worktree",
            "add",
            "--detach",
            worktree.to_str().expect("UTF-8 temp path"),
        ],
    );
    let worktree = fs::canonicalize(worktree).expect("canonicalize worktree");
    let output = git(&worktree, &["rev-parse", "--absolute-git-dir"]);
    assert!(output.status.success());
    let admin = PathBuf::from(
        String::from_utf8(output.stdout)
            .expect("UTF-8 Git metadata path")
            .trim(),
    );
    fs::write(admin.join("gitdir"), "/not-the-worktree/.git\n")
        .expect("corrupt reciprocal pointer");

    let layout = inspect(Path::new("git"), &globals(&worktree), &worktree)
        .expect("inspect malformed linked metadata");
    assert!(
        matches!(layout, GitMetadataLayout::External { .. }),
        "{layout:?}"
    );
}

#[test]
fn a_separate_git_directory_is_not_misidentified_as_a_linked_worktree() {
    let temp = tempdir().expect("temp dir");
    let root = temp.path().join("separate");
    let metadata = temp.path().join("metadata.git");
    fs::create_dir_all(&root).expect("create worktree root");
    successful_git(
        &root,
        &[
            "init",
            "--separate-git-dir",
            metadata.to_str().expect("UTF-8 temp path"),
        ],
    );
    let root = fs::canonicalize(root).expect("canonicalize worktree");

    let layout = inspect(Path::new("git"), &globals(&root), &root).expect("inspect Git");
    assert!(
        matches!(layout, GitMetadataLayout::External { .. }),
        "{layout:?}"
    );
}

#[test]
fn core_bare_is_read_the_way_git_reads_it() {
    assert_eq!(core_bare_setting("[core]\n\tbare = true\n"), Some(true));
    assert_eq!(core_bare_setting("[Core]\n\tBare = YES\n"), Some(true));
    assert_eq!(core_bare_setting("[core] bare = on\n"), Some(true));
    assert_eq!(core_bare_setting("[core]\n\tbare\n"), Some(true));
    assert_eq!(core_bare_setting("[core]\n\tbare = false\n"), Some(false));
    assert_eq!(
        core_bare_setting("[core]\n\tbare = 0 # not bare\n"),
        Some(false)
    );
    // The last value wins, and other sections do not count.
    assert_eq!(
        core_bare_setting("[core]\n\tbare = true\n[core]\n\tbare = false\n"),
        Some(false)
    );
    assert_eq!(core_bare_setting("[core]\n\tbare = 2\n"), Some(true));
    assert_eq!(core_bare_setting("[core]\n\tbare = 00\n"), Some(false));
    assert_eq!(core_bare_setting("[other]\n\tbare = true\n"), None);
    assert_eq!(core_bare_setting("[core \"x\"]\n\tbare = true\n"), None);
    assert_eq!(
        core_bare_setting("[core]\n\trepositoryformatversion = 0\n"),
        None
    );
    assert_eq!(core_bare_setting("[core]\n\t# bare = true\n"), None);
}

#[test]
fn a_main_repository_that_is_bare_is_not_a_supported_main_workspace() {
    let temp = tempdir().expect("temp dir");
    let main = repository(&temp, "main");
    let worktree = temp.path().join("linked");
    successful_git(
        &main,
        &[
            "worktree",
            "add",
            "--detach",
            worktree.to_str().expect("UTF-8"),
        ],
    );
    let worktree = fs::canonicalize(worktree).expect("canonicalize worktree");
    assert_eq!(main_workspace_of(&worktree), Some(main.clone()));

    successful_git(&main, &["config", "core.bare", "true"]);
    assert_eq!(main_workspace_of(&worktree), None);

    // With per-worktree config, Git keeps the setting in config.worktree and
    // the shared file says false: still bare, as the main checkout sees it.
    successful_git(&main, &["config", "core.bare", "false"]);
    assert_eq!(main_workspace_of(&worktree), Some(main.clone()));
    fs::write(
        main.join(".git").join("config.worktree"),
        "[core]\n\tbare = true\n",
    )
    .expect("write config.worktree");
    assert_eq!(main_workspace_of(&worktree), None);
}
