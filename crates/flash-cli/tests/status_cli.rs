#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use flash_cli::project;
use flash_cli::project::vault_path;
use flash_engine::Vault;
use flash_engine::watch::WatcherStatus;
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
    panic!("real git not found on PATH");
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
    assert!(output.status.success());
}

#[test]
fn status_lists_skipped_timeline_files() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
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
        skipped_files: vec![std::path::PathBuf::from("big.bin")],
        ..WatcherStatus::default()
    };
    status.write(&vault_root).expect("write status");

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .arg("status")
        .output()
        .expect("run status");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("flash: protected"), "{stdout}");
    assert!(stdout.contains("last check age:"), "{stdout}");
    assert!(stdout.contains("skipped files: 1"), "{stdout}");
    assert!(stdout.contains("big.bin"), "{stdout}");
    assert!(
        !stdout.contains('\x1b'),
        "piped output must stay plain: {stdout}"
    );
}

#[test]
fn status_prints_capture_lag_when_changes_are_pending() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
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
        pending: true,
        oldest_pending_ms: Some(now.saturating_sub(1_500)),
        ..WatcherStatus::default()
    };
    status.write(&vault_root).expect("write status");

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .arg("status")
        .output()
        .expect("run status");
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("flash: not protected"), "{stdout}");
    assert!(stdout.contains("capture lag: 1.5s (pending)"), "{stdout}");
}

#[test]
fn status_reports_watcher_degradation_and_errors() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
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
        degraded: true,
        reconciling: true,
        event_error: Some("backend event queue failed".to_string()),
        error: Some("save failed".to_string()),
        ..WatcherStatus::default()
    };
    status.write(&vault_root).expect("write status");

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .arg("status")
        .output()
        .expect("run status");
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("flash: not protected"), "{stdout}");
    assert!(
        stdout.contains("watcher degraded and reconciling"),
        "{stdout}"
    );
    assert!(
        stdout.contains("last watcher error: backend event queue failed"),
        "{stdout}"
    );
    assert!(stdout.contains("last save error: save failed"), "{stdout}");
}

#[test]
fn status_reports_not_protected_after_flash_off() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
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
    status.write(&vault_root).expect("write status");
    project::disable(&vault_root).expect("disable project");

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .arg("status")
        .output()
        .expect("run status");
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("flash: not protected"), "{stdout}");
    assert!(stdout.contains("protection is off"), "{stdout}");
}

#[test]
fn status_without_completed_reconciliation_is_not_protected() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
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
        ..WatcherStatus::default()
    };
    status.write(&vault_root).expect("write status");

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .arg("status")
        .output()
        .expect("run status");
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("not completed a reconciliation"),
        "{stdout}"
    );
}
