#![forbid(unsafe_code)]

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use flash_cli::project::{take_allow_once, vault_path, write_allow_once};
use flash_engine::Vault;
use tempfile::{TempDir, tempdir};

fn find_git() -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH is set");
    let wrapper_dir = std::env::var_os("FLASH_HOME").map(|home| PathBuf::from(home).join("bin"));
    let current_exe = std::env::current_exe()
        .ok()
        .and_then(|path| std::fs::canonicalize(path).ok());
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join("git");
        if !candidate.is_file() {
            continue;
        }
        if let Some(wrapper_dir) = &wrapper_dir
            && candidate.starts_with(wrapper_dir)
        {
            continue;
        }
        if let Ok(resolved) = std::fs::canonicalize(&candidate) {
            if resolved.file_stem().is_some_and(|name| name == "flash") {
                continue;
            }
            if current_exe.as_ref() == Some(&resolved) {
                continue;
            }
        }
        if candidate
            .parent()
            .and_then(Path::parent)
            .is_some_and(|home| home.join("real-git").is_file())
        {
            continue;
        }
        return fs::canonicalize(&candidate).unwrap_or(candidate);
    }
    panic!("real git not found on PATH");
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

fn break_vault(vault_root: &Path) {
    let blob = vault_root.join("objects/blob");
    let backup = vault_root.join("objects/blob.broken");
    fs::rename(&blob, &backup).expect("move blob dir");
    fs::write(&blob, b"not a directory").expect("replace blob dir");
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
    break_vault(&vault_root);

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

    assert!(!second.status.success());
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    // The caller has no terminal, so it must not be told how to switch the
    // guard off for itself; only a person at a terminal can approve that.
    assert!(!stderr.contains("allow-once"), "{stderr}");
    assert!(stderr.contains("tell the user"), "{stderr}");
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
        .env("FLASH_TEST_TTY", "none")
        .stdin(Stdio::null())
        .output()
        .expect("run allow-once");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("needs a person at a terminal"), "{stderr}");
    assert!(
        !vault_path(&home, &workspace)
            .expect("vault path")
            .join("ALLOW_ONCE")
            .exists()
    );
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

fn commit_file(workspace: &Path, contents: &[u8]) {
    fs::write(workspace.join("file.txt"), contents).expect("write committed");
    git(workspace, &["add", "-A"]);
    git(workspace, &["commit", "-m", "initial"]);
}

#[test]
fn allow_once_bypasses_git_lock_block() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home) = setup(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let lock = workspace.join(".git/index.lock");
    fs::write(&lock, b"locked").expect("write lock");
    write_allow_once(&vault_root).expect("write allow-once");

    let output = guarded(&home, &workspace, &["clean", "-fdx"]);
    let _ = fs::remove_file(&lock);
    assert!(
        output.status.success(),
        "allow-once should bypass the lock block: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!workspace.join("keep.txt").exists());
    assert!(!vault_root.join("ALLOW_ONCE").exists());
}

#[test]
fn allow_once_bypasses_linked_worktree_block() {
    let temp = tempdir().expect("temp dir");
    let main = temp.path().join("main");
    fs::create_dir_all(&main).expect("create main");
    git(&main, &["init", "-b", "main"]);
    git(&main, &["config", "user.email", "flash@example.com"]);
    git(&main, &["config", "user.name", "Flash Test"]);
    commit_file(&main, b"committed");
    let worktree = temp.path().join("worktree");
    let output = Command::new(find_git())
        .arg("-C")
        .arg(&main)
        .args([
            "worktree",
            "add",
            "-b",
            "wt",
            worktree.to_str().expect("utf-8 worktree path"),
        ])
        .output()
        .expect("add worktree");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::write(worktree.join("keep.txt"), b"keep").expect("write keep");
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    fs::write(home.join("real-git"), find_git().as_os_str().as_bytes()).expect("write real git");
    let vault_root = vault_path(&home, &worktree).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    write_allow_once(&vault_root).expect("write allow-once");

    let first = guarded(&home, &worktree, &["clean", "-fdx"]);
    assert!(
        first.status.success(),
        "allow-once should bypass linked worktree block: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(!worktree.join("keep.txt").exists());
    assert!(!vault_root.join("ALLOW_ONCE").exists());

    fs::write(worktree.join("keep.txt"), b"keep again").expect("rewrite keep");
    let second = guarded(&home, &worktree, &["clean", "-fdx"]);
    assert!(!second.status.success());
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert!(worktree.join("keep.txt").exists());
}

#[test]
fn allow_once_bypasses_unprotected_worktree_target() {
    let temp = tempdir().expect("temp dir");
    let main = temp.path().join("main");
    fs::create_dir_all(&main).expect("create main");
    git(&main, &["init", "-b", "main"]);
    git(&main, &["config", "user.email", "flash@example.com"]);
    git(&main, &["config", "user.name", "Flash Test"]);
    commit_file(&main, b"committed");
    let worktree = temp.path().join("worktree");
    let output = Command::new(find_git())
        .arg("-C")
        .arg(&main)
        .args([
            "worktree",
            "add",
            "-b",
            "wt",
            worktree.to_str().expect("utf-8 worktree path"),
        ])
        .output()
        .expect("add worktree");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::write(worktree.join("keep.txt"), b"keep").expect("write keep");
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    fs::write(home.join("real-git"), find_git().as_os_str().as_bytes()).expect("write real git");
    let main_vault = vault_path(&home, &main).expect("main vault path");
    Vault::create(&main_vault).expect("create main vault");
    write_allow_once(&main_vault).expect("write allow-once");

    let output = guarded(
        &home,
        &main,
        &[
            "worktree",
            "remove",
            "--force",
            worktree.to_str().expect("utf-8 worktree path"),
        ],
    );
    assert!(
        output.status.success(),
        "allow-once should bypass target worktree block: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!worktree.exists());
    assert!(!main_vault.join("ALLOW_ONCE").exists());
}
