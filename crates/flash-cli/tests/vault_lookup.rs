#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use flash_cli::project::vault_path;
use flash_engine::watch::WatcherStatus;
use flash_engine::{SnapshotKind, Vault, checkpoint};
use tempfile::{TempDir, tempdir};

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

fn git(dir: &Path, args: &[&str]) -> Output {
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

fn install_wrapper(home: &Path) {
    fs::create_dir_all(home.join("bin")).expect("create wrapper directory");
    let wrapper = home.join("bin/git");
    let _ = fs::remove_file(&wrapper);
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_flash"), wrapper).expect("install wrapper");
}

fn flash(home: &Path, dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(dir)
        .env("FLASH_HOME", home)
        .args(args)
        .output()
        .expect("run flash")
}

fn setup(temp: &TempDir) -> (PathBuf, PathBuf, String) {
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    assert!(git(&workspace, &["init", "-b", "main"]).status.success());
    assert!(
        git(&workspace, &["config", "user.email", "flash@example.com"])
            .status
            .success()
    );
    assert!(
        git(&workspace, &["config", "user.name", "Flash Test"])
            .status
            .success()
    );
    fs::write(workspace.join("file.txt"), b"v1").expect("write v1");
    assert!(git(&workspace, &["add", "-A"]).status.success());
    assert!(
        git(&workspace, &["commit", "-m", "initial"])
            .status
            .success()
    );
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    install_wrapper(&home);
    let on = flash(&home, &workspace, &["on"]);
    assert!(
        String::from_utf8_lossy(&on.stdout).contains("baseline saved"),
        "flash on output: {}",
        String::from_utf8_lossy(&on.stdout)
    );
    fs::write(workspace.join("file.txt"), b"v2").expect("write v2");
    let checkpoint = flash(&home, &workspace, &["checkpoint"]);
    assert!(
        checkpoint.status.success(),
        "checkpoint failed: {}",
        String::from_utf8_lossy(&checkpoint.stderr)
    );
    let stdout = String::from_utf8_lossy(&checkpoint.stdout);
    let id = stdout
        .split_whitespace()
        .last()
        .expect("checkpoint id")
        .to_string();
    (workspace, home, id)
}

fn write_fresh_watcher(vault_root: &Path) {
    let now = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_millis(),
    )
    .expect("millis fit u64");
    let status = WatcherStatus {
        pid: 1,
        updated_ms: now,
        last_check_ms: now,
        last_capture_ms: Some(now),
        last_reconcile_ms: Some(now),
        last_reconcile_started_ms: Some(now),
        ..WatcherStatus::default()
    };
    status.write(vault_root).expect("write watcher status");
}

#[test]
fn status_log_and_restore_work_after_git_directory_is_deleted() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home, checkpoint) = setup(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    write_fresh_watcher(&vault_root);
    let subdir = workspace.join("sub");
    fs::create_dir_all(&subdir).expect("create subdir");
    fs::remove_dir_all(workspace.join(".git")).expect("delete .git");

    let status = flash(&home, &subdir, &["status"]);
    assert!(
        status.status.success(),
        "status failed after .git deletion: {}",
        String::from_utf8_lossy(&status.stderr)
    );
    let stdout = String::from_utf8_lossy(&status.stdout);
    assert!(stdout.contains("flash: protected"), "{stdout}");

    let log = flash(&home, &subdir, &["log"]);
    assert!(
        log.status.success(),
        "log failed after .git deletion: {}",
        String::from_utf8_lossy(&log.stderr)
    );
    let stdout = String::from_utf8_lossy(&log.stdout);
    assert!(stdout.contains(&checkpoint), "{stdout}");

    let target = temp.path().join("restored");
    let restore_to = flash(
        &home,
        &workspace,
        &[
            "restore",
            &checkpoint,
            "--to",
            target.to_str().expect("utf-8"),
        ],
    );
    assert!(
        restore_to.status.success(),
        "restore --to failed after .git deletion: {}",
        String::from_utf8_lossy(&restore_to.stderr)
    );
    assert_eq!(
        fs::read(target.join("file.txt")).expect("read restored file"),
        b"v2"
    );

    let restore_in_place = flash(&home, &workspace, &["restore", &checkpoint, "--yes"]);
    assert!(
        restore_in_place.status.success(),
        "restore in place failed after .git deletion: {}",
        String::from_utf8_lossy(&restore_in_place.stderr)
    );
    assert!(workspace.join(".git/HEAD").is_file());
    assert!(
        git(&workspace, &["rev-parse", "--verify", "HEAD"])
            .status
            .success()
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read file"),
        b"v2"
    );
    let _ = Vault::open(&vault_root).expect("vault still opens");
}

#[test]
fn nested_enrolled_workspace_wins_after_child_git_is_deleted() {
    let temp = tempdir().expect("temp dir");
    let parent = temp.path().join("parent");
    fs::create_dir_all(&parent).expect("create parent");
    assert!(git(&parent, &["init", "-b", "main"]).status.success());
    let child = parent.join("child");
    fs::create_dir_all(&child).expect("create child");
    assert!(git(&child, &["init", "-b", "main"]).status.success());
    assert!(
        git(&child, &["config", "user.email", "flash@example.com"])
            .status
            .success()
    );
    assert!(
        git(&child, &["config", "user.name", "Flash Test"])
            .status
            .success()
    );
    fs::write(child.join("file.txt"), b"v1").expect("write file");
    assert!(git(&child, &["add", "-A"]).status.success());
    assert!(git(&child, &["commit", "-m", "initial"]).status.success());
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    install_wrapper(&home);
    let on = flash(&home, &child, &["on"]);
    assert!(
        String::from_utf8_lossy(&on.stdout).contains("baseline saved"),
        "{}",
        String::from_utf8_lossy(&on.stdout)
    );
    let child_vault = vault_path(&home, &child).expect("vault path");
    write_fresh_watcher(&child_vault);
    fs::remove_dir_all(child.join(".git")).expect("delete child .git");

    let status = flash(&home, &child, &["status"]);
    assert!(
        status.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&status.stdout),
        String::from_utf8_lossy(&status.stderr)
    );
    assert!(
        String::from_utf8_lossy(&status.stdout).contains("flash: protected"),
        "{}",
        String::from_utf8_lossy(&status.stdout)
    );
}

#[test]
fn undo_works_after_git_directory_is_deleted() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home, _) = setup(&temp);
    let vault = Vault::open(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: test".to_string()),
    )
    .expect("guard checkpoint");
    fs::write(workspace.join("file.txt"), b"v3").expect("write v3");
    fs::remove_dir_all(workspace.join(".git")).expect("delete .git");

    let undo = flash(&home, &workspace, &["undo", "--yes"]);
    assert!(
        undo.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&undo.stdout),
        String::from_utf8_lossy(&undo.stderr)
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read file"),
        b"v2"
    );
}

#[test]
fn checkpoint_off_and_allow_once_work_after_git_directory_is_deleted() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home, _) = setup(&temp);
    fs::remove_dir_all(workspace.join(".git")).expect("delete .git");

    let checkpoint_output = flash(&home, &workspace, &["checkpoint"]);
    assert!(
        checkpoint_output.status.success(),
        "{}",
        String::from_utf8_lossy(&checkpoint_output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&checkpoint_output.stdout).contains("flash: checkpoint"),
        "{}",
        String::from_utf8_lossy(&checkpoint_output.stdout)
    );

    let allow_once = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .env("FLASH_TEST_TTY", "none")
        .arg("allow-once")
        .output()
        .expect("run allow-once");
    assert!(!allow_once.status.success());
    let stderr = String::from_utf8_lossy(&allow_once.stderr);
    assert!(stderr.contains("needs a person at a terminal"), "{stderr}");
    assert!(!stderr.contains("not inside a Git repository"), "{stderr}");

    let yes = temp.path().join("yes");
    fs::write(&yes, b"y\n").expect("write answer");
    let off = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .env("FLASH_TEST_TTY", &yes)
        .arg("off")
        .output()
        .expect("run off");
    assert!(
        off.status.success(),
        "{}",
        String::from_utf8_lossy(&off.stderr)
    );
    assert!(!workspace.join(".git").exists());
    assert!(
        vault_path(&home, &workspace)
            .expect("vault path")
            .join("DISABLED")
            .is_file()
    );
}

#[test]
fn flash_home_must_be_absolute_and_outside_the_workspace() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    assert!(git(&workspace, &["init", "-b", "main"]).status.success());

    let relative = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", "relative-home")
        .arg("status")
        .output()
        .expect("run flash");
    assert!(!relative.status.success());
    assert!(
        String::from_utf8_lossy(&relative.stderr).contains("absolute path"),
        "{}",
        String::from_utf8_lossy(&relative.stderr)
    );

    let inside = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", workspace.join(".flash"))
        .arg("on")
        .output()
        .expect("run flash");
    assert!(!inside.status.success());
    assert!(
        String::from_utf8_lossy(&inside.stderr).contains("inside or around workspace"),
        "{}",
        String::from_utf8_lossy(&inside.stderr)
    );
}

#[test]
fn huge_on_wait_does_not_panic() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home, _) = setup(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    flash_cli::project::write_daemon_heartbeat(&home).expect("daemon heartbeat");
    let status = WatcherStatus {
        pid: 999_999,
        updated_ms: u64::MAX,
        last_check_ms: u64::MAX,
        last_capture_ms: Some(u64::MAX),
        last_reconcile_ms: Some(u64::MAX),
        last_reconcile_started_ms: Some(u64::MAX),
        ..WatcherStatus::default()
    };
    status.write(&vault_root).expect("write status");
    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .env("FLASH_ON_WAIT_MS", "18446744073709551615")
        .arg("on")
        .output()
        .expect("run flash on");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("panicked"), "{stderr}");
}
