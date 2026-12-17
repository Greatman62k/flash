#![forbid(unsafe_code)]

use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use flash_cli::project::vault_path;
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

fn git(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(find_git())
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git")
}

fn init_repo(dir: &Path) {
    fs::create_dir_all(dir).expect("create repo");
    assert!(git(dir, &["init"]).status.success());
    assert!(
        git(dir, &["config", "user.email", "flash@example.com"])
            .status
            .success()
    );
    assert!(
        git(dir, &["config", "user.name", "Flash Test"])
            .status
            .success()
    );
}

fn setup_home(temp: &TempDir) -> (PathBuf, PathBuf) {
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create flash home");
    let git_path = find_git();
    fs::write(home.join("real-git"), git_path.as_os_str().as_bytes()).expect("write real git");
    (home, git_path)
}

fn guarded_command(home: &Path, workspace: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
    command
        .arg0("git")
        .current_dir(workspace)
        .env("FLASH_HOME", home);
    command
}

#[test]
fn s7_safe_commands_pass_through_with_same_output_and_exit_code() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("file.txt"), b"x").expect("write file");
    let (home, git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    for args in [
        &["status", "--short"][..],
        &["rev-parse", "--verify", "missing"][..],
    ] {
        let direct = Command::new(&git_path)
            .arg("-C")
            .arg(&workspace)
            .args(args)
            .output()
            .expect("run real git");
        let guarded = guarded_command(&home, &workspace)
            .args(args)
            .output()
            .expect("run guarded git");
        assert_eq!(guarded.status.code(), direct.status.code(), "{args:?}");
        assert_eq!(guarded.stdout, direct.stdout, "{args:?}");
        assert_eq!(guarded.stderr, direct.stderr, "{args:?}");
    }
}

#[cfg(unix)]
#[test]
fn s6_unreadable_file_blocks_guarded_command() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let secret = workspace.join("secret.txt");
    fs::write(&secret, b"secret").expect("write secret");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).expect("make unreadable");
    let output = guarded_command(&home, &workspace)
        .args(["clean", "-fdx"])
        .output()
        .expect("run guarded git");
    let _ = fs::set_permissions(&secret, fs::Permissions::from_mode(0o600));

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("BLOCKED"));
    assert!(workspace.join("keep.txt").exists());
}

#[cfg(unix)]
#[test]
fn s6_vault_write_failure_blocks_guarded_command() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    let blob_dir = vault_root.join("objects/blob");
    fs::set_permissions(&blob_dir, fs::Permissions::from_mode(0o500)).expect("lock blob dir");

    let output = guarded_command(&home, &workspace)
        .args(["clean", "-fdx"])
        .output()
        .expect("run guarded git");
    let _ = fs::set_permissions(&blob_dir, fs::Permissions::from_mode(0o700));

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("BLOCKED"));
    assert!(workspace.join("keep.txt").exists());
}

#[test]
fn s6_unstable_file_blocks_guarded_command() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let churn = workspace.join("churn.bin");
    const SIZE: usize = 8 * 1024 * 1024;
    fs::write(&churn, vec![b'A'; SIZE]).expect("write churn");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    let stop = Arc::new(AtomicBool::new(false));
    let writer_stop = Arc::clone(&stop);
    let writer_path = churn.clone();
    let writer = thread::spawn(move || {
        let mut file = OpenOptions::new()
            .write(true)
            .open(&writer_path)
            .expect("open churn");
        let mut value = b'B';
        while !writer_stop.load(Ordering::Relaxed) {
            let block = vec![value; 64 * 1024];
            file.seek(SeekFrom::Start(0)).expect("seek churn");
            for _ in 0..(SIZE / block.len()) {
                file.write_all(&block).expect("rewrite churn");
            }
            value = if value == b'B' { b'C' } else { b'B' };
        }
    });

    let output = guarded_command(&home, &workspace)
        .args(["clean", "-fdx"])
        .output()
        .expect("run guarded git");
    stop.store(true, Ordering::Relaxed);
    writer.join().expect("join writer");

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("BLOCKED"));
    assert!(workspace.join("keep.txt").exists());
}
