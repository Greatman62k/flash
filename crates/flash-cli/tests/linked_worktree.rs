#![cfg(unix)]
#![forbid(unsafe_code)]

mod common;

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use flash_cli::{enrolled, project::vault_path};
use flash_engine::{SnapshotKind, Vault, checkpoint};
use tempfile::{TempDir, tempdir};

use common::find_git;

fn git(directory: &Path, args: &[&str]) -> Output {
    Command::new(find_git())
        .arg("-C")
        .arg(directory)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .expect("run git")
}

fn successful_git(directory: &Path, args: &[&str]) {
    let output = git(directory, args);
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn init_repo(directory: &Path) {
    fs::create_dir_all(directory).expect("create repository");
    successful_git(directory, &["init", "-b", "main"]);
    successful_git(directory, &["config", "user.email", "flash@example.com"]);
    successful_git(directory, &["config", "user.name", "Flash Test"]);
    fs::write(directory.join("tracked.txt"), b"tracked").expect("write tracked file");
    successful_git(directory, &["add", "tracked.txt"]);
    successful_git(directory, &["commit", "-m", "initial"]);
}

fn setup_home(temp: &TempDir) -> PathBuf {
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create Flash home");
    fs::write(home.join("real-git"), find_git().as_os_str().as_bytes())
        .expect("write real Git path");
    home
}

fn enroll(home: &Path, workspace: &Path) -> Vault {
    let root = vault_path(home, workspace).expect("vault path");
    let vault = Vault::create(&root).expect("create vault");
    flash_cli::project::write_workspace(&root, workspace).expect("write workspace marker");
    enrolled::refresh(home, workspace).expect("write enrolment record");
    checkpoint(
        &vault,
        workspace,
        SnapshotKind::Baseline,
        Some("test baseline".to_string()),
    )
    .expect("save baseline");
    vault
}

#[test]
fn a_command_flash_cannot_undo_in_a_linked_worktree_stays_blocked_even_when_both_sides_are_enrolled()
 {
    let temp = tempdir().expect("temp dir");
    let main = temp.path().join("main");
    init_repo(&main);
    let linked = temp.path().join("linked");
    successful_git(
        &main,
        &[
            "worktree",
            "add",
            "--detach",
            linked.to_str().expect("UTF-8 test path"),
        ],
    );
    let linked = fs::canonicalize(linked).expect("canonicalize linked worktree");
    let home = setup_home(&temp);
    let main_vault = enroll(&home, &main);
    let linked_vault = enroll(&home, &linked);
    let main_head = main_vault.read_head().expect("main HEAD");
    let linked_head = linked_vault.read_head().expect("linked HEAD");
    fs::write(linked.join("keep.txt"), b"do not delete").expect("write untracked file");

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .arg0("git")
        .current_dir(&linked)
        .env_clear()
        .env("HOME", temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_TRUST_DIR", &home)
        .args(["gc", "--prune=now"])
        .output()
        .expect("run guarded Git command");

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert!(
        stderr.contains("linked-worktree command blocked"),
        "{stderr}"
    );
    assert!(
        stderr.contains("outside the linked-worktree paired-operation allowlist"),
        "{stderr}"
    );
    assert!(stderr.contains("Git was not run"), "{stderr}");
    assert!(stderr.contains(&main.display().to_string()), "{stderr}");
    assert!(linked.join("keep.txt").is_file());
    assert_eq!(
        main_vault.read_head().expect("main HEAD after block"),
        main_head
    );
    assert_eq!(
        linked_vault.read_head().expect("linked HEAD after block"),
        linked_head
    );
}
