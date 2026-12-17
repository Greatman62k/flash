#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread;
use std::time::Duration;

use flash_cli::project::vault_path;
use flash_engine::Vault;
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

fn git(dir: &Path, args: &[&str]) {
    let flash_home = dir
        .parent()
        .map(|parent| parent.join("flash-home"))
        .unwrap_or_else(|| dir.join(".flash-home"));
    let output = Command::new(find_git())
        .env("FLASH_HOME", flash_home)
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

fn flash(home: &Path, workspace: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(workspace)
        .env("FLASH_HOME", home)
        .args(args)
        .output()
        .expect("run flash")
}

fn setup(temp: &TempDir) -> (PathBuf, PathBuf) {
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    git(&workspace, &["config", "user.email", "flash@example.com"]);
    git(&workspace, &["config", "user.name", "Flash Test"]);
    fs::write(workspace.join("a.txt"), b"a1").expect("write a1");
    fs::write(workspace.join("b.txt"), b"b1").expect("write b1");
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let on = flash(&home, &workspace, &["on"]);
    assert!(
        String::from_utf8_lossy(&on.stdout).contains("baseline saved"),
        "flash on output: {}",
        String::from_utf8_lossy(&on.stdout)
    );
    (workspace, home)
}

#[test]
fn log_with_path_lists_file_versions() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home) = setup(&temp);
    fs::write(workspace.join("a.txt"), b"a2").expect("write a2");
    let checkpoint = flash(&home, &workspace, &["checkpoint"]);
    assert!(checkpoint.status.success());

    let log = flash(&home, &workspace, &["log"]);
    assert!(log.status.success());
    let stdout = String::from_utf8_lossy(&log.stdout);
    assert_eq!(stdout.lines().count(), 2, "{stdout}");

    let path_log = flash(&home, &workspace, &["log", "a.txt"]);
    assert!(
        path_log.status.success(),
        "{}",
        String::from_utf8_lossy(&path_log.stderr)
    );
    let stdout = String::from_utf8_lossy(&path_log.stdout);
    assert_eq!(stdout.lines().count(), 2, "{stdout}");
    assert!(
        stdout.lines().all(|line| line.contains("a.txt")),
        "{stdout}"
    );
    assert!(
        stdout.lines().all(|line| line.contains("file:")),
        "{stdout}"
    );

    let unchanged = flash(&home, &workspace, &["log", "b.txt"]);
    assert!(unchanged.status.success());
    let stdout = String::from_utf8_lossy(&unchanged.stdout);
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
}

#[test]
fn restore_at_and_path_filters_select_the_requested_state() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home) = setup(&temp);
    let vault = Vault::open(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    let first = vault.read_head().expect("head").expect("first snapshot");
    let first_time = vault.read_snapshot(first).expect("snapshot").time_ms;

    thread::sleep(Duration::from_millis(10));
    fs::write(workspace.join("a.txt"), b"a2").expect("write a2");
    fs::write(workspace.join("b.txt"), b"b2").expect("write b2");
    let checkpoint = flash(&home, &workspace, &["checkpoint"]);
    assert!(checkpoint.status.success());

    let target = temp.path().join("only-a");
    let restore = flash(
        &home,
        &workspace,
        &[
            "restore",
            "--at",
            &first_time.to_string(),
            "a.txt",
            "--to",
            target.to_str().expect("utf-8 target"),
        ],
    );
    assert!(
        restore.status.success(),
        "{}",
        String::from_utf8_lossy(&restore.stderr)
    );
    assert_eq!(fs::read(target.join("a.txt")).expect("read a"), b"a1");
    assert!(!target.join("b.txt").exists());

    let target_all = temp.path().join("all");
    let restore_all = flash(
        &home,
        &workspace,
        &[
            "restore",
            &first.to_hex(),
            "--to",
            target_all.to_str().expect("utf-8 target"),
        ],
    );
    assert!(restore_all.status.success());
    assert_eq!(fs::read(target_all.join("a.txt")).expect("read a"), b"a1");
    assert_eq!(fs::read(target_all.join("b.txt")).expect("read b"), b"b1");

    let in_place = flash(&home, &workspace, &["restore", &first.to_hex(), "--yes"]);
    assert!(
        in_place.status.success(),
        "{}",
        String::from_utf8_lossy(&in_place.stderr)
    );
    assert_eq!(fs::read(workspace.join("a.txt")).expect("read a"), b"a1");
    assert_eq!(fs::read(workspace.join("b.txt")).expect("read b"), b"b1");

    let missing_time = flash(
        &home,
        &workspace,
        &[
            "restore",
            "--at",
            "0",
            "--to",
            temp.path().join("none").to_str().expect("utf-8"),
        ],
    );
    assert!(!missing_time.status.success());
    assert!(
        String::from_utf8_lossy(&missing_time.stderr).contains("no snapshot at or before"),
        "{}",
        String::from_utf8_lossy(&missing_time.stderr)
    );

    let missing_path = flash(
        &home,
        &workspace,
        &[
            "restore",
            &first.to_hex(),
            "missing.txt",
            "--to",
            temp.path().join("missing").to_str().expect("utf-8"),
        ],
    );
    assert!(!missing_path.status.success());
    assert!(
        String::from_utf8_lossy(&missing_path.stderr).contains("does not contain"),
        "{}",
        String::from_utf8_lossy(&missing_path.stderr)
    );
}
