#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread;
use std::time::Duration;

use flash_cli::project::vault_path;
use flash_cli::time::format_utc_ms;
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

fn flash_terminal(home: &Path, workspace: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(workspace)
        .env("FLASH_HOME", home)
        .env("FLASH_TEST_UI_TTY", "1")
        .env("NO_COLOR", "1")
        .args(args)
        .output()
        .expect("run flash")
}

#[test]
fn terminal_log_shows_short_ids_and_ages() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home) = setup(&temp);
    let piped = flash(&home, &workspace, &["log"]);
    let full = String::from_utf8_lossy(&piped.stdout)[..64].to_string();

    for args in [&["log"][..], &["log", "a.txt"][..]] {
        let output = flash_terminal(&home, &workspace, args);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let line = stdout.lines().next().expect("one entry");
        assert!(line.starts_with(&full[..12]), "{stdout}");
        assert!(!stdout.contains(&full), "{stdout}");
        assert!(line.contains("s ago"), "{stdout}");
        assert!(!line.contains("Z "), "{stdout}");
        assert!(line.contains("baseline"), "{stdout}");
        assert!(stdout.contains("flash restore ID"), "{stdout}");
    }
}

#[test]
fn piped_log_keeps_full_ids_and_raw_milliseconds() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home) = setup(&temp);
    let output = flash(&home, &workspace, &["log"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let fields: Vec<&str> = stdout.lines().next().expect("line").split(' ').collect();
    assert_eq!(fields[0].len(), 64, "{stdout}");
    assert!(fields[2].parse::<u64>().is_ok(), "{stdout}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
}

#[test]
fn restore_accepts_a_unique_short_id() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home) = setup(&temp);
    let vault = Vault::open(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    let first = vault.read_head().expect("head").expect("snapshot").to_hex();
    fs::write(workspace.join("a.txt"), b"a2").expect("write a2");

    let short = first[..8].to_uppercase();
    let output = flash(&home, &workspace, &["restore", &short, "a.txt", "--yes"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(workspace.join("a.txt")).expect("a"), b"a1");
}

#[test]
fn restore_refuses_short_ids_that_are_too_short_or_unknown() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home) = setup(&temp);
    fs::write(workspace.join("a.txt"), b"a2").expect("write a2");
    let vault = Vault::open(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    let head = vault.read_head().expect("head").expect("snapshot").to_hex();
    let unknown = if head.starts_with("00000000") {
        "11111111"
    } else {
        "00000000"
    };

    for (id, expected) in [
        (&head[..7], "at least 8"),
        (unknown, "no snapshot starts with"),
        ("not-an-id", "not a snapshot id"),
    ] {
        let output = flash(&home, &workspace, &["restore", id, "--yes"]);
        assert!(!output.status.success(), "{id}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(expected), "{id}: {stderr}");
        assert_eq!(fs::read(workspace.join("a.txt")).expect("a"), b"a2");
    }
}

#[test]
fn restore_at_the_displayed_second_picks_that_snapshot_for_one_file() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home) = setup(&temp);
    thread::sleep(Duration::from_millis(1100));
    fs::write(workspace.join("a.txt"), b"a2").expect("write a2");
    fs::write(workspace.join("b.txt"), b"b2").expect("write b2");
    assert!(flash(&home, &workspace, &["checkpoint"]).status.success());
    let vault = Vault::open(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    let head = vault.read_head().expect("head").expect("snapshot");
    let shown = format_utc_ms(vault.read_snapshot(head).expect("read").time_ms);
    fs::write(workspace.join("a.txt"), b"a3").expect("write a3");
    fs::write(workspace.join("b.txt"), b"b3").expect("write b3");

    let output = flash(
        &home,
        &workspace,
        &["restore", "--at", &shown, "a.txt", "--yes"],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(workspace.join("a.txt")).expect("a"), b"a2");
    assert_eq!(fs::read(workspace.join("b.txt")).expect("b"), b"b3");
}
