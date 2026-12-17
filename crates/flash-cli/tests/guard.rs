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
use std::time::{Duration, Instant};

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

#[test]
fn s6_git_lock_blocks_after_timeout() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");
    let lock = workspace.join(".git/index.lock");
    fs::write(&lock, b"locked").expect("write lock");

    let started = Instant::now();
    let output = guarded_command(&home, &workspace)
        .args(["clean", "-fdx"])
        .output()
        .expect("run guarded git");
    let elapsed = started.elapsed();
    let _ = fs::remove_file(&lock);

    assert!(elapsed >= Duration::from_secs(5), "elapsed {elapsed:?}");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert!(stderr.contains("Git lock file"), "{stderr}");
    assert!(workspace.join("keep.txt").exists());
}

#[test]
fn s6_git_lock_that_clears_is_waited_for() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");
    let lock = workspace.join(".git/index.lock");
    fs::write(&lock, b"locked").expect("write lock");
    let lock_path = lock.clone();
    let clearer = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        let _ = fs::remove_file(lock_path);
    });

    let started = Instant::now();
    let output = guarded_command(&home, &workspace)
        .args(["clean", "-fdx"])
        .output()
        .expect("run guarded git");
    clearer.join().expect("join lock clearer");

    assert!(started.elapsed() >= Duration::from_millis(300));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!workspace.join("keep.txt").exists());
}

#[test]
fn s6_linked_worktree_is_blocked() {
    let temp = tempdir().expect("temp dir");
    let main = temp.path().join("main");
    init_repo(&main);
    fs::write(main.join("tracked.txt"), b"tracked").expect("write tracked");
    assert!(git(&main, &["add", "-A"]).status.success());
    assert!(git(&main, &["commit", "-m", "initial"]).status.success());
    let worktree = temp.path().join("worktree");
    let output = git(
        &main,
        &[
            "worktree",
            "add",
            "-b",
            "wt",
            worktree.to_str().expect("utf-8 worktree path"),
        ],
    );
    assert!(
        output.status.success(),
        "git worktree add failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::write(worktree.join("keep.txt"), b"keep").expect("write keep");
    let (home, _git_path) = setup_home(&temp);

    let output = guarded_command(&home, &worktree)
        .args(["clean", "-fdx"])
        .output()
        .expect("run guarded git");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert!(stderr.contains("outside the project"), "{stderr}");
    assert!(worktree.join("keep.txt").exists());
}

#[test]
fn command_line_alias_is_guarded_and_undoable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("file.txt"), b"committed").expect("write committed");
    assert!(git(&workspace, &["add", "-A"]).status.success());
    assert!(
        git(&workspace, &["commit", "-m", "initial"])
            .status
            .success()
    );
    fs::write(workspace.join("file.txt"), b"uncommitted").expect("write uncommitted");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    let output = guarded_command(&home, &workspace)
        .args(["-c", "alias.co=checkout", "co", "--", "."])
        .output()
        .expect("run guarded git");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read reset file"),
        b"committed"
    );

    let undo = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["undo", "--yes"])
        .output()
        .expect("run undo");
    assert!(
        undo.status.success(),
        "{}",
        String::from_utf8_lossy(&undo.stderr)
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read restored file"),
        b"uncommitted"
    );
}

#[test]
fn command_line_alias_never_overrides_builtin_reset() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("file.txt"), b"committed").expect("write committed");
    assert!(git(&workspace, &["add", "-A"]).status.success());
    assert!(
        git(&workspace, &["commit", "-m", "initial"])
            .status
            .success()
    );
    fs::write(workspace.join("file.txt"), b"uncommitted").expect("write uncommitted");
    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    let blob_dir = vault_root.join("objects/blob");
    fs::set_permissions(&blob_dir, fs::Permissions::from_mode(0o500)).expect("lock blob dir");

    let output = guarded_command(&home, &workspace)
        .args(["-c", "alias.reset=status", "reset", "--hard"])
        .output()
        .expect("run guarded git");
    let _ = fs::set_permissions(&blob_dir, fs::Permissions::from_mode(0o700));

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read uncommitted file"),
        b"uncommitted"
    );
}

#[test]
fn repo_alias_names_match_regardless_of_case() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("file.txt"), b"committed").expect("write committed");
    assert!(git(&workspace, &["add", "-A"]).status.success());
    assert!(
        git(&workspace, &["commit", "-m", "initial"])
            .status
            .success()
    );
    assert!(
        git(&workspace, &["config", "alias.Co", "checkout"])
            .status
            .success()
    );
    fs::write(workspace.join("file.txt"), b"uncommitted").expect("write uncommitted");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    let output = guarded_command(&home, &workspace)
        .args(["CO", "--", "."])
        .output()
        .expect("run guarded git");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read reset file"),
        b"committed"
    );
    let undo = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["undo", "--yes"])
        .output()
        .expect("run undo");
    assert!(
        undo.status.success(),
        "{}",
        String::from_utf8_lossy(&undo.stderr)
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read restored file"),
        b"uncommitted"
    );
}
