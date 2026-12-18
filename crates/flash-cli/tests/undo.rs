#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use flash_cli::project::vault_path;
use flash_engine::vault::Vault;
use flash_engine::{SnapshotKind, checkpoint};
use tempfile::tempdir;

fn find_git() -> PathBuf {
    let current = fs::canonicalize(env!("CARGO_BIN_EXE_flash")).ok();
    let path = std::env::var_os("PATH").expect("PATH is set");
    for dir in std::env::split_paths(&path) {
        if !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join("git");
        if !candidate.is_file() {
            continue;
        }
        if let Some(current) = &current
            && fs::canonicalize(&candidate).ok().as_ref() == Some(current)
        {
            continue;
        }
        if let Ok(target) = fs::read_link(&candidate)
            && target.file_stem() == Some(OsStr::new("flash"))
        {
            continue;
        }
        return candidate;
    }
    panic!("git not found on PATH");
}

fn git_output(dir: &Path, args: &[&str]) -> std::process::Output {
    let flash_home = dir
        .parent()
        .map(|parent| parent.join("flash-home"))
        .unwrap_or_else(|| dir.join(".flash-home"));
    Command::new(find_git())
        .env("FLASH_HOME", flash_home)
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git")
}

fn git(dir: &Path, args: &[&str]) {
    let output = git_output(dir, args);
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn flash_undo_yes_restores_the_guard_snapshot() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    git(&workspace, &["config", "user.email", "flash@example.com"]);
    git(&workspace, &["config", "user.name", "Flash Test"]);
    fs::write(workspace.join("file.txt"), b"committed").expect("write committed");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "initial"]);
    fs::write(workspace.join("file.txt"), b"uncommitted").expect("write uncommitted");

    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault = Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: test".to_string()),
    )
    .expect("guard checkpoint");
    git(&workspace, &["reset", "--hard", "HEAD"]);

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["undo", "--yes"])
        .output()
        .expect("run flash undo");
    assert!(
        output.status.success(),
        "flash undo failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read file"),
        b"uncommitted"
    );
}

#[test]
fn flash_undo_yes_removes_files_created_by_the_guarded_command() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    git(&workspace, &["config", "user.email", "flash@example.com"]);
    git(&workspace, &["config", "user.name", "Flash Test"]);
    fs::write(workspace.join("file.txt"), b"before").expect("write before");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "initial"]);

    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault = Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: before guarded command".to_string()),
    )
    .expect("guard checkpoint");
    fs::write(workspace.join("created-by-guard.txt"), b"extra").expect("create extra file");

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["undo", "--yes"])
        .output()
        .expect("run flash undo");
    assert!(
        output.status.success(),
        "flash undo failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !workspace.join("created-by-guard.txt").exists(),
        "exact undo must remove files created after the guard snapshot"
    );
}

#[test]
fn flash_undo_yes_removes_rebase_state_directory() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    git(&workspace, &["config", "user.email", "flash@example.com"]);
    git(&workspace, &["config", "user.name", "Flash Test"]);
    fs::write(workspace.join("file.txt"), b"base").expect("write base");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "base"]);
    git(&workspace, &["checkout", "-b", "feature"]);
    fs::write(workspace.join("file.txt"), b"feature").expect("write feature");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "feature"]);
    git(&workspace, &["checkout", "main"]);
    fs::write(workspace.join("file.txt"), b"main").expect("write main");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "main"]);
    git(&workspace, &["checkout", "feature"]);

    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault = Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: before rebase".to_string()),
    )
    .expect("guard checkpoint");
    let rebase = git_output(&workspace, &["rebase", "main"]);
    assert!(!rebase.status.success(), "rebase should conflict");
    assert!(workspace.join(".git/rebase-merge").is_dir());

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["undo", "--yes"])
        .output()
        .expect("run flash undo");
    assert!(
        output.status.success(),
        "flash undo failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !workspace.join(".git/rebase-merge").exists(),
        "undo left .git/rebase-merge behind"
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read file"),
        b"feature"
    );
    let status = git_output(&workspace, &["status", "--porcelain"]);
    assert!(status.status.success());
    assert!(status.stdout.is_empty(), "working tree should be clean");
}
