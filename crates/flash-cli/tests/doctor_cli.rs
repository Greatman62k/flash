#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use flash_cli::project::vault_path;
use flash_engine::Vault;
use flash_engine::watch::WatcherStatus;
use tempfile::tempdir;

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

fn write_file(path: &Path, contents: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, contents).expect("write file");
}

fn setup_doctor_env(temp: &tempfile::TempDir) -> (PathBuf, PathBuf, PathBuf) {
    let home = temp.path().join("home");
    let flash_home = temp.path().join("flash-home");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&home).expect("create home");
    fs::create_dir_all(flash_home.join("bin")).expect("create flash bin");
    fs::create_dir_all(&workspace).expect("create repo");
    assert!(
        Command::new(find_git())
            .arg("-C")
            .arg(&workspace)
            .args(["init", "-b", "main"])
            .status()
            .expect("run git init")
            .success()
    );

    let current_exe = PathBuf::from(env!("CARGO_BIN_EXE_flash"));
    std::os::unix::fs::symlink(&current_exe, flash_home.join("bin/git"))
        .expect("create wrapper symlink");
    fs::write(
        flash_home.join("real-git"),
        find_git().as_os_str().as_encoded_bytes(),
    )
    .expect("write real git");
    write_file(&flash_home.join("env.sh"), b"export PATH\n");
    let hook = b"# >>> flash >>>\n# <<< flash <<<\n";
    for name in [".profile", ".bashrc", ".zshrc", ".zshenv"] {
        write_file(&home.join(name), hook);
    }
    write_file(
        &home.join(".config/systemd/user/flash.service"),
        b"[Unit]\n",
    );
    write_file(
        &home.join("Library/LaunchAgents/com.flash.watcher.plist"),
        b"<plist/>\n",
    );
    let vault_root = vault_path(&flash_home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    (home, flash_home, workspace)
}

fn run_doctor(home: &Path, flash_home: &Path, workspace: &Path) -> std::process::Output {
    let original_path = std::env::var_os("PATH").expect("PATH is set");
    let path_env = std::env::join_paths(
        std::iter::once(flash_home.join("bin")).chain(std::env::split_paths(&original_path)),
    )
    .expect("join PATH");
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(workspace)
        .env("HOME", home)
        .env("FLASH_HOME", flash_home)
        .env("PATH", path_env)
        .arg("doctor")
        .output()
        .expect("run doctor")
}

fn write_status(vault_root: &Path, degraded: bool) {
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
        degraded,
        reconciling: degraded,
        event_error: degraded.then(|| "backend event queue failed".to_string()),
        ..WatcherStatus::default()
    };
    status.write(vault_root).expect("write status");
}

#[test]
fn doctor_passes_when_protected_and_reports_watcher_degradation() {
    let temp = tempdir().expect("temp dir");
    let (home, flash_home, workspace) = setup_doctor_env(&temp);
    let vault_root = vault_path(&flash_home, &workspace).expect("vault path");

    write_status(&vault_root, false);
    let healthy = run_doctor(&home, &flash_home, &workspace);
    assert!(
        healthy.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&healthy.stdout),
        String::from_utf8_lossy(&healthy.stderr)
    );

    write_status(&vault_root, true);
    let degraded = run_doctor(&home, &flash_home, &workspace);
    assert!(!degraded.status.success());
    let stderr = String::from_utf8_lossy(&degraded.stderr);
    assert!(stderr.contains("watcher degraded"), "{stderr}");
    assert!(stderr.contains("backend event queue failed"), "{stderr}");
}
