#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use flash_cli::project;
use flash_cli::project::vault_path;
use flash_cli::time::parse_time_ms;
use flash_engine::watch::WatcherStatus;
use flash_engine::{SnapshotKind, Vault, checkpoint};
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

fn install_wrapper(home: &Path) {
    fs::create_dir_all(home.join("bin")).expect("create bin");
    let wrapper = home.join("bin/git");
    let _ = fs::remove_file(&wrapper);
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_flash"), wrapper).expect("install wrapper");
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
    install_wrapper(&home);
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
    assert!(
        stdout.contains(&format!("flash home: {}", home.display())),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!("vault: {}", vault_root.display())),
        "{stdout}"
    );
    assert!(stdout.contains("last check age:"), "{stdout}");
    assert!(stdout.contains("skipped files: 1"), "{stdout}");
    assert!(stdout.contains("big.bin"), "{stdout}");
    assert!(
        !stdout.contains('\x1b'),
        "piped output must stay plain: {stdout}"
    );
}

#[test]
fn status_without_a_vault_shows_flash_home_and_expected_vault_paths() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault_root = vault_path(&home, &workspace).expect("vault path");

    let text = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .arg("status")
        .output()
        .expect("run status");
    assert_eq!(text.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&text.stdout);
    assert!(
        stdout.contains(&format!("flash home: {}", home.display())),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!("vault: {}", vault_root.display())),
        "{stdout}"
    );

    let json = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["status", "--json"])
        .output()
        .expect("run status json");
    assert_eq!(json.status.code(), Some(1));
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).expect("status json");
    assert_eq!(value["flash_home"], home.display().to_string());
    assert_eq!(value["vault"], vault_root.display().to_string());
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
    assert_eq!(output.status.code(), Some(1));
    let lag_line = stdout
        .lines()
        .find(|line| line.trim_start().starts_with("capture lag:"))
        .unwrap_or_else(|| panic!("capture lag line missing: {stdout}"));
    assert!(lag_line.contains("(pending)"), "{stdout}");
    let seconds: f64 = lag_line
        .trim_start()
        .trim_start_matches("capture lag:")
        .trim()
        .trim_end_matches("(pending)")
        .trim()
        .trim_end_matches('s')
        .parse()
        .expect("capture lag seconds");
    assert!(
        (1.4..5.0).contains(&seconds),
        "capture lag should be about 1.5s: {stdout}"
    );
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
    assert!(stdout.contains("flash: degraded"), "{stdout}");
    assert_eq!(output.status.code(), Some(3));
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

#[cfg(unix)]
#[test]
fn status_reports_guard_only_when_the_git_wrapper_is_installed_without_a_watcher() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    let home = temp.path().join("flash-home");
    fs::create_dir_all(home.join("bin")).expect("create wrapper directory");
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_flash"), home.join("bin/git"))
        .expect("install test wrapper");

    let text = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["status"])
        .output()
        .expect("run status");
    assert_eq!(text.status.code(), Some(4), "{text:?}");
    let stdout = String::from_utf8_lossy(&text.stdout);
    assert!(stdout.contains("flash: guard only"), "{stdout}");
    assert!(
        stdout.contains("guarded Git commands still checkpoint"),
        "{stdout}"
    );

    let json = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["status", "--json"])
        .output()
        .expect("run status json");
    assert_eq!(json.status.code(), Some(4), "{json:?}");
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).expect("status json");
    assert_eq!(value["protected"], false);
    assert_eq!(value["state"], "guard_only");
    assert_eq!(value["exit_code"], 4);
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

#[test]
fn status_prints_last_snapshot_as_utc_time_with_age_and_json_keeps_milliseconds() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    fs::write(workspace.join("a.txt"), b"a").expect("write file");
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");
    checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("checkpoint");
    install_wrapper(&home);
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

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .arg("status")
        .output()
        .expect("run status");
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout
        .lines()
        .find(|line| line.trim_start().starts_with("last snapshot:"))
        .expect("a last snapshot line");
    assert!(
        !line.contains(" ms"),
        "raw epoch milliseconds leaked: {line}"
    );
    let text = line
        .trim_start()
        .trim_start_matches("last snapshot:")
        .trim();
    let (stamp, age) = text.split_once(' ').expect("time then age");
    assert!(age.starts_with('(') && age.ends_with(" ago)"), "{line}");
    let shown = parse_time_ms(stamp).expect("the printed time is accepted by --at");
    assert!(now.abs_diff(shown) < 60_000, "{line}");

    let json_output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["status", "--json"])
        .output()
        .expect("run status --json");
    let value: serde_json::Value =
        serde_json::from_slice(&json_output.stdout).expect("status --json is one JSON object");
    assert!(
        value["last_snapshot_ms"].as_u64().is_some(),
        "JSON must keep the numeric field: {value}"
    );
}

#[test]
fn status_without_a_git_wrapper_is_timeline_only_not_protected() {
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
    let empty_system_bin = temp.path().join("empty-system-bin");
    fs::create_dir_all(&empty_system_bin).expect("create empty system bin");

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .env("FLASH_SYSTEM_BIN_DIR", &empty_system_bin)
        .arg("status")
        .output()
        .expect("run status");
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.starts_with("flash: protected"), "{stdout}");
    assert!(stdout.contains("timeline only"), "{stdout}");
    assert!(stdout.contains("Git wrapper is missing"), "{stdout}");
    assert!(stdout.contains("flash setup"), "{stdout}");

    let json = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .env("FLASH_SYSTEM_BIN_DIR", &empty_system_bin)
        .args(["status", "--json"])
        .output()
        .expect("run status json");
    assert_eq!(json.status.code(), Some(5), "{json:?}");
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).expect("status json");
    assert_eq!(value["protected"], false);
    assert_eq!(value["state"], "timeline_only");
    assert_eq!(value["exit_code"], 5);
    assert!(
        value["reason"]
            .as_str()
            .expect("reason")
            .contains("Git wrapper is missing")
    );

    install_wrapper(&home);
    let protected = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .env("FLASH_SYSTEM_BIN_DIR", &empty_system_bin)
        .arg("status")
        .output()
        .expect("run status");
    assert!(protected.status.success(), "{protected:?}");
    assert!(String::from_utf8_lossy(&protected.stdout).starts_with("flash: protected"));
}

#[test]
fn status_with_a_system_wrapper_is_protected() {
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
    let system_bin = temp.path().join("system-bin");
    fs::create_dir_all(&system_bin).expect("create system bin");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_flash"), system_bin.join("git"))
        .expect("install system wrapper");

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .env("FLASH_SYSTEM_BIN_DIR", &system_bin)
        .arg("status")
        .output()
        .expect("run status");
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).starts_with("flash: protected"));
}
