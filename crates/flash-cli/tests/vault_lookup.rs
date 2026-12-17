#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use flash_cli::project::vault_path;
use flash_engine::Vault;
use flash_engine::watch::WatcherStatus;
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

fn git(dir: &Path, args: &[&str]) -> Output {
    Command::new(find_git())
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git")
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
    let on = flash(&home, &workspace, &["on"]);
    assert!(
        on.status.success(),
        "flash on failed: {}",
        String::from_utf8_lossy(&on.stderr)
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
        last_snapshot_ms: None,
        error: None,
        watch_error: None,
        skipped_files: Vec::new(),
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
