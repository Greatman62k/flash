#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use flash_engine::SnapshotKind;
use flash_engine::checkpoint::checkpoint;
use flash_engine::restore::undo_in_place;
use flash_engine::vault::Vault;
use tempfile::tempdir;

fn real_git() -> PathBuf {
    let mut candidates = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            candidates.push(dir.join("git"));
        }
    }
    for fallback in [
        "/usr/bin/git",
        "/usr/local/bin/git",
        "/bin/git",
        "/opt/homebrew/bin/git",
    ] {
        candidates.push(PathBuf::from(fallback));
    }
    for candidate in candidates {
        if is_flash_wrapper(&candidate) || !is_executable(&candidate) {
            continue;
        }
        return candidate;
    }
    panic!("could not find a real git executable");
}

fn is_flash_wrapper(path: &Path) -> bool {
    let text = path.to_string_lossy();
    if text.ends_with("/flash/bin/git") {
        return true;
    }
    match fs::canonicalize(path) {
        Ok(canonical) => canonical
            .file_name()
            .is_some_and(|name| name == std::ffi::OsStr::new("flash")),
        Err(_) => false,
    }
}

fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn git_output(dir: &Path, args: &[&str]) -> std::process::Output {
    let flash_home = tempfile::tempdir().expect("temp flash home");
    Command::new(real_git())
        .env("FLASH_HOME", flash_home.path())
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git")
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = git_output(dir, args);
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn init_repo(dir: &Path) {
    fs::create_dir_all(dir).expect("create repo");
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "user.email", "flash@example.com"]);
    git(dir, &["config", "user.name", "Flash Test"]);
}

fn commit_all(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-m", message]);
}

fn guard_snapshot(vault: &Vault, workspace: &Path) {
    checkpoint(
        vault,
        workspace,
        SnapshotKind::Guard,
        Some("guard: test".to_string()),
    )
    .expect("guard checkpoint");
}

#[test]
fn s8_reset_hard_is_undone() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("file.txt"), b"committed").expect("write committed");
    commit_all(&workspace, "initial");
    fs::write(workspace.join("file.txt"), b"uncommitted work").expect("write work");

    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    guard_snapshot(&vault, &workspace);
    git(&workspace, &["reset", "--hard", "HEAD"]);
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read reset file"),
        b"committed"
    );

    undo_in_place(&vault, &workspace).expect("undo reset");
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read undone file"),
        b"uncommitted work"
    );
}

#[test]
fn s8_clean_fdx_is_undone() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join(".gitignore"), b"ignored.log\n").expect("write gitignore");
    commit_all(&workspace, "initial");
    fs::write(workspace.join("untracked.txt"), b"untracked").expect("write untracked");
    fs::write(workspace.join("ignored.log"), b"ignored").expect("write ignored");

    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    guard_snapshot(&vault, &workspace);
    git(&workspace, &["clean", "-fdx"]);
    assert!(!workspace.join("untracked.txt").exists());
    assert!(!workspace.join("ignored.log").exists());

    undo_in_place(&vault, &workspace).expect("undo clean");
    assert_eq!(
        fs::read(workspace.join("untracked.txt")).expect("read untracked"),
        b"untracked"
    );
    assert_eq!(
        fs::read(workspace.join("ignored.log")).expect("read ignored"),
        b"ignored"
    );
}

#[test]
fn s8_checkout_dot_is_undone() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("file.txt"), b"committed").expect("write committed");
    commit_all(&workspace, "initial");
    fs::write(workspace.join("file.txt"), b"changed").expect("write changed");

    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    guard_snapshot(&vault, &workspace);
    git(&workspace, &["checkout", "--", "."]);
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read checked out"),
        b"committed"
    );

    undo_in_place(&vault, &workspace).expect("undo checkout");
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read undone"),
        b"changed"
    );
}

#[test]
fn s8_restore_dot_is_undone() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("file.txt"), b"committed").expect("write committed");
    commit_all(&workspace, "initial");
    fs::write(workspace.join("file.txt"), b"changed").expect("write changed");

    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    guard_snapshot(&vault, &workspace);
    git(&workspace, &["restore", "."]);
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read restored"),
        b"committed"
    );

    undo_in_place(&vault, &workspace).expect("undo restore");
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read undone"),
        b"changed"
    );
}

#[test]
fn s8_branch_delete_is_undone() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("file.txt"), b"main").expect("write main");
    commit_all(&workspace, "main");
    git(&workspace, &["checkout", "-b", "feature"]);
    fs::write(workspace.join("feature.txt"), b"feature").expect("write feature");
    commit_all(&workspace, "feature");
    git(&workspace, &["checkout", "main"]);

    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    guard_snapshot(&vault, &workspace);
    git(&workspace, &["branch", "-D", "feature"]);
    assert!(!git(&workspace, &["branch", "--list", "feature"]).contains("feature"));

    undo_in_place(&vault, &workspace).expect("undo branch delete");
    assert!(git(&workspace, &["branch", "--list", "feature"]).contains("feature"));
}

#[test]
fn s8_conflicted_rebase_leaves_no_rebase_state() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("file.txt"), b"base").expect("write base");
    commit_all(&workspace, "base");
    git(&workspace, &["checkout", "-b", "feature"]);
    fs::write(workspace.join("file.txt"), b"feature").expect("write feature");
    commit_all(&workspace, "feature");
    git(&workspace, &["checkout", "main"]);
    fs::write(workspace.join("file.txt"), b"main").expect("write main");
    commit_all(&workspace, "main");
    git(&workspace, &["checkout", "feature"]);

    let vault = Vault::create(&temp.path().join("vault")).expect("create vault");
    guard_snapshot(&vault, &workspace);
    let rebase = git_output(&workspace, &["rebase", "main"]);
    assert!(!rebase.status.success(), "rebase should conflict");
    assert!(
        workspace.join(".git/rebase-merge").is_dir(),
        "expected a conflicted rebase"
    );

    undo_in_place(&vault, &workspace).expect("undo conflicted rebase");
    let rebase_dir = workspace.join(".git/rebase-merge");
    let contents: Vec<_> = fs::read_dir(&rebase_dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        !rebase_dir.exists(),
        "empty .git/rebase-merge left behind; contents: {contents:?}"
    );
    assert!(!workspace.join(".git/rebase-apply").exists());
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read undone"),
        b"feature"
    );
    assert!(
        git(&workspace, &["status", "--porcelain"]).is_empty(),
        "working tree should be clean after undo"
    );
}
