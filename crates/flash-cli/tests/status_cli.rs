#![forbid(unsafe_code)]

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use flash_cli::project::vault_path;
use flash_engine::Vault;
use flash_engine::watch::WatcherStatus;
use tempfile::tempdir;

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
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
        last_snapshot_ms: None,
        error: None,
        watch_error: None,
        skipped_files: vec![std::path::PathBuf::from("big.bin")],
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
    assert!(stdout.contains("skipped files: 1"), "{stdout}");
    assert!(stdout.contains("big.bin"), "{stdout}");
}
