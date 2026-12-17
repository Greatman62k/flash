#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use flash_cli::project::vault_path;
use flash_engine::watch::WatcherStatus;
use flash_engine::{SnapshotKind, Vault, checkpoint};
use tempfile::tempdir;

fn find_git() -> PathBuf {
    let current = fs::canonicalize(env!("CARGO_BIN_EXE_flash")).ok();
    let path = std::env::var_os("PATH").expect("PATH is set");
    for dir in std::env::split_paths(&path) {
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

fn init_repo(dir: &Path) {
    fs::create_dir_all(dir).expect("create repo");
    let flash_home = dir
        .parent()
        .map(|parent| parent.join("flash-home"))
        .unwrap_or_else(|| dir.join(".flash-home"));
    let status = Command::new(find_git())
        .env("FLASH_HOME", flash_home)
        .arg("-C")
        .arg(dir)
        .args(["init", "-b", "main"])
        .status()
        .expect("run git init");
    assert!(status.success());
}

fn run_with_closed_stdout(mut command: Command) -> (Output, String) {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().expect("spawn flash");
    let stdout = child.stdout.take().expect("stdout");
    let mut reader = BufReader::new(stdout);
    let mut first_line = String::new();
    reader.read_line(&mut first_line).expect("read first line");
    drop(reader);
    let output = child.wait_with_output().expect("wait for flash");
    (output, first_line)
}

fn assert_quiet(output: &Output) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "flash exited with {:?}: {stderr}",
        output.status.code()
    );
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert!(!stderr.contains("Broken pipe"), "{stderr}");
}

#[test]
fn flash_log_exits_quietly_when_piped_to_head() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    let home = temp.path().join("flash-home");
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");
    let long_label = "x".repeat(8192);
    for _ in 0..20 {
        checkpoint(
            &vault,
            &workspace,
            SnapshotKind::Manual,
            Some(long_label.clone()),
        )
        .expect("checkpoint");
    }

    let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
    command
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .arg("log");
    let (output, first_line) = run_with_closed_stdout(command);
    assert_quiet(&output);
    assert!(!first_line.is_empty());
}

#[test]
fn flash_status_exits_quietly_when_piped_to_head() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    let home = temp.path().join("flash-home");
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    let now = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_millis(),
    )
    .expect("millis fit u64");
    let skipped_files: Vec<PathBuf> = (0..5000)
        .map(|index| PathBuf::from(format!("skipped-file-{index:04}-{}.bin", "x".repeat(40))))
        .collect();
    let status = WatcherStatus {
        pid: 1,
        updated_ms: now,
        last_check_ms: now,
        skipped_files,
        ..WatcherStatus::default()
    };
    status.write(&vault_root).expect("write watcher status");

    let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
    command
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .arg("status");
    let (output, first_line) = run_with_closed_stdout(command);
    assert_quiet(&output);
    assert!(!first_line.is_empty());
}

#[test]
fn flash_restore_preview_exits_quietly_when_piped_to_head() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    let home = temp.path().join("flash-home");
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");
    let suffix = "x".repeat(40);
    let names: Vec<String> = (0..1500)
        .map(|index| format!("file-{index:04}-{suffix}.txt"))
        .collect();
    for name in &names {
        fs::write(workspace.join(name), b"data").expect("write file");
    }
    let snapshot =
        checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("checkpoint");
    for name in &names {
        fs::remove_file(workspace.join(name)).expect("remove file");
    }

    let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
    command
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["restore", &snapshot.to_hex(), "--yes"]);
    let (output, first_line) = run_with_closed_stdout(command);
    assert_quiet(&output);
    assert!(!first_line.is_empty());
    assert!(
        !workspace.join(&names[0]).exists(),
        "restore must stop when the preview pipe closes"
    );
}
