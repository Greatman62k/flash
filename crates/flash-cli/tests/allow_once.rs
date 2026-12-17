#![forbid(unsafe_code)]

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use flash_cli::project::{take_allow_once, vault_path, write_allow_once};
use flash_engine::Vault;
use tempfile::{TempDir, tempdir};

fn find_git() -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH is set");
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join("git");
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!("git not found on PATH");
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new(find_git())
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn setup(temp: &TempDir) -> (PathBuf, PathBuf) {
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    git(&workspace, &["config", "user.email", "flash@example.com"]);
    git(&workspace, &["config", "user.name", "Flash Test"]);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    fs::write(home.join("real-git"), find_git().as_os_str().as_bytes()).expect("write real git");
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    (workspace, home)
}

fn guarded(home: &Path, workspace: &Path, args: &[&str]) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
    command
        .arg0("git")
        .current_dir(workspace)
        .env("FLASH_HOME", home)
        .args(args);
    command.output().expect("run guarded git")
}

#[test]
fn allow_once_is_consumed_by_one_blocked_guarded_command() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home) = setup(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let blob_dir = vault_root.join("objects/blob");
    fs::set_permissions(&blob_dir, fs::Permissions::from_mode(0o500)).expect("lock blob dir");

    write_allow_once(&vault_root).expect("write allow-once");
    let first = guarded(&home, &workspace, &["clean", "-fdx"]);
    assert!(
        first.status.success(),
        "first guarded command should be allowed: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(!workspace.join("keep.txt").exists());

    fs::write(workspace.join("keep.txt"), b"keep again").expect("rewrite keep");
    let second = guarded(&home, &workspace, &["clean", "-fdx"]);
    let _ = fs::set_permissions(&blob_dir, fs::Permissions::from_mode(0o700));

    assert!(!second.status.success());
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert!(stderr.contains("allow-once"), "{stderr}");
    assert!(workspace.join("keep.txt").exists());
}

#[test]
fn allow_once_command_refuses_a_non_interactive_terminal() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home) = setup(&temp);
    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .arg("allow-once")
        .stdin(Stdio::null())
        .output()
        .expect("run allow-once");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("interactive terminal"), "{stderr}");
}

#[test]
fn allow_once_marker_is_one_time_and_expires() {
    let temp = tempdir().expect("temp dir");
    let vault_root = temp.path().join("vault");
    fs::create_dir_all(&vault_root).expect("create vault dir");
    write_allow_once(&vault_root).expect("write allow-once");
    assert!(take_allow_once(&vault_root).expect("take first"));
    assert!(!take_allow_once(&vault_root).expect("take second"));

    fs::write(vault_root.join("ALLOW_ONCE"), b"0\n").expect("write stale marker");
    assert!(!take_allow_once(&vault_root).expect("take stale"));
    assert!(!vault_root.join("ALLOW_ONCE").exists());
}
