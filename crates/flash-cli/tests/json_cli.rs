#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use flash_cli::project::{self, vault_path};
use flash_engine::watch::WatcherStatus;
use flash_engine::{ObjectId, SnapshotKind, Vault, checkpoint};
use serde_json::Value;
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
    let status = Command::new(find_git())
        .arg("-C")
        .arg(dir)
        .args(["init", "-b", "main"])
        .status()
        .expect("run git init");
    assert!(status.success());
}

fn run_json(workspace: &Path, home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(workspace)
        .env("FLASH_HOME", home)
        .args(args)
        .output()
        .expect("run flash")
}

fn parse_one(output: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        !stdout.contains('\x1b'),
        "JSON must not contain ANSI: {stdout}"
    );
    serde_json::from_str(&stdout).expect("parse JSON object")
}

fn now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_millis(),
    )
    .expect("millis fit u64")
}

fn setup_workspace(temp: &tempfile::TempDir) -> (PathBuf, PathBuf, PathBuf) {
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    let home = temp.path().join("flash-home");
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    project::write_workspace(&vault_root, &workspace).expect("write workspace");
    fs::create_dir_all(home.join("bin")).expect("create wrapper directory");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_flash"), home.join("bin/git"))
        .expect("install test wrapper");
    project::write_workspace(&vault_root, &workspace).expect("write workspace");
    (workspace, home, vault_root)
}

#[test]
fn status_json_reports_protection_and_errors() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home, vault_root) = setup_workspace(&temp);
    let now = now_ms();
    let status = WatcherStatus {
        pid: 1,
        updated_ms: now,
        last_check_ms: now,
        last_reconcile_ms: Some(now),
        last_capture_ms: Some(now),
        skipped_files: vec![PathBuf::from("huge.bin")],
        ..WatcherStatus::default()
    };
    status.write(&vault_root).expect("write status");

    let output = run_json(&workspace, &home, &["status", "--json"]);
    assert!(output.status.success());
    let value = parse_one(&output);
    assert_eq!(value["version"], 1);
    assert_eq!(value["ok"], true);
    assert_eq!(value["protected"], true);
    assert_eq!(
        value["workspace"],
        fs::canonicalize(&workspace)
            .expect("canonical workspace")
            .display()
            .to_string()
    );
    assert_eq!(value["skipped_files"][0], "huge.bin");
    assert_eq!(value["flash_home"], home.display().to_string());
    assert_eq!(value["vault"], vault_root.display().to_string());
    assert!(value["disk_bytes"].is_u64());
    assert!(value["free_bytes"].is_u64());
    assert_eq!(value["keeper_copy"]["configured"], false);

    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).expect("create outside");
    let error = run_json(&outside, &home, &["status", "--json"]);
    assert!(!error.status.success());
    let value = parse_one(&error);
    assert_eq!(value["ok"], false);
    assert!(value["error"].as_str().is_some_and(|text| !text.is_empty()));
}

#[test]
fn status_json_shows_the_last_keeper_copy_and_when_it_is_behind() {
    use std::os::unix::ffi::OsStrExt;

    let temp = tempdir().expect("temp dir");
    let (workspace, home, vault_root) = setup_workspace(&temp);
    let vault = Vault::open(&vault_root).expect("open vault");
    checkpoint(&vault, &workspace, SnapshotKind::Baseline, None).expect("save baseline");
    let copied = ObjectId::from_content(b"a previously copied snapshot");
    let socket = std::path::Path::new("/run/flash-keeper/sock");
    let endpoint = socket
        .as_os_str()
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    fs::write(
        vault_root.join("KEEPER"),
        format!("flash-keeper-v2\n998\n{endpoint}\n"),
    )
    .expect("write keeper endpoint");
    fs::write(
        vault_root.join("KEEPER_STATUS"),
        serde_json::json!({
            "version": 1,
            "snapshot": copied.to_hex(),
            "copied_at_ms": 10,
            "endpoint": endpoint,
            "keeper_uid": 998,
            "error": null
        })
        .to_string(),
    )
    .expect("write keeper status");

    let output = run_json(&workspace, &home, &["status", "--json"]);
    let value = parse_one(&output);
    assert_eq!(value["keeper_copy"]["configured"], true);
    assert_eq!(value["keeper_copy"]["last_snapshot_id"], copied.to_hex());
    assert_eq!(value["keeper_copy"]["last_success_ms"], 10);
    assert_eq!(value["keeper_copy"]["behind"], true);
    assert_eq!(value["keeper_copy"]["redirected"], false);
}

#[test]
fn status_json_warns_when_the_configured_keeper_is_unavailable() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home, vault_root) = setup_workspace(&temp);
    let socket = temp.path().join("keeper-is-offline.sock");
    let endpoint = socket
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    fs::write(
        vault_root.join("KEEPER"),
        format!("flash-keeper-v2\n998\n{endpoint}\n"),
    )
    .expect("write keeper endpoint");
    let output = run_json(&workspace, &home, &["status", "--json"]);
    let value = parse_one(&output);
    assert_eq!(value["keeper_copy"]["configured"], true);
    assert!(
        value["keeper_copy"]["error"]
            .as_str()
            .is_some_and(|error| error.contains("keeper")),
        "an unavailable keeper must be visible: {value}"
    );
}

#[test]
fn log_json_streams_snapshots_and_file_versions() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home, vault_root) = setup_workspace(&temp);
    let vault = Vault::open(&vault_root).expect("open vault");
    let file = workspace.join("a.txt");
    fs::write(&file, b"one").expect("write file");
    let first = checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Baseline,
        Some("first".into()),
    )
    .expect("checkpoint first");
    fs::write(&file, b"two").expect("rewrite file");
    let second =
        checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("checkpoint second");
    fs::remove_file(&file).expect("remove file");
    let third = checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Manual,
        Some("third".into()),
    )
    .expect("checkpoint third");

    let output = run_json(&workspace, &home, &["log", "--json"]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains('\x1b'));
    let lines: Vec<Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("parse log line"))
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["snapshot_id"], third.to_hex());
    assert_eq!(lines[0]["kind"], "manual");
    assert_eq!(lines[0]["label"], "third");
    assert_eq!(lines[1]["snapshot_id"], second.to_hex());
    assert!(lines[1]["label"].is_null());
    assert_eq!(lines[2]["snapshot_id"], first.to_hex());

    let output = run_json(&workspace, &home, &["log", "a.txt", "--json"]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let entries: Vec<Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("parse path log line"))
        .collect();
    assert!(entries.len() >= 2, "{stdout}");
    assert_eq!(entries[0]["path"], "a.txt");
    assert_eq!(entries[0]["state"], "deleted");
    assert!(entries[0]["blob"].is_null());
    assert!(
        entries
            .iter()
            .any(|entry| entry["state"] == "present" && entry["blob"].is_string()),
        "{stdout}"
    );
}

#[test]
fn restore_and_undo_json_report_results_and_require_yes() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home, vault_root) = setup_workspace(&temp);
    let vault = Vault::open(&vault_root).expect("open vault");
    let file = workspace.join("a.txt");
    fs::write(&file, b"one").expect("write file");
    let baseline =
        checkpoint(&vault, &workspace, SnapshotKind::Guard, None).expect("guard snapshot");
    fs::write(&file, b"two").expect("modify file");

    let to_dir = temp.path().join("restored");
    let output = run_json(
        &workspace,
        &home,
        &[
            "restore",
            &baseline.to_hex(),
            "--to",
            &to_dir.display().to_string(),
            "--json",
        ],
    );
    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value = parse_one(&output);
    assert_eq!(value["ok"], true);
    assert_eq!(value["snapshot_id"], baseline.to_hex());
    assert_eq!(value["in_place"], false);
    assert_eq!(
        fs::read(to_dir.join("a.txt")).expect("read restored"),
        b"one"
    );

    let refused = run_json(
        &workspace,
        &home,
        &["restore", &baseline.to_hex(), "--json"],
    );
    assert!(!refused.status.success());
    let value = parse_one(&refused);
    assert_eq!(value["ok"], false);
    assert!(
        value["error"]
            .as_str()
            .is_some_and(|text| text.contains("--yes"))
    );

    let restored = run_json(
        &workspace,
        &home,
        &["restore", &baseline.to_hex(), "--yes", "--json"],
    );
    assert!(restored.status.success());
    let value = parse_one(&restored);
    assert_eq!(value["ok"], true);
    assert_eq!(value["in_place"], true);
    assert_eq!(value["restored"][0], "a.txt");
    assert!(value["pre_restore_snapshot"].is_string());
    assert_eq!(fs::read(&file).expect("read restored file"), b"one");

    fs::remove_file(&file).expect("remove file");
    let refused = run_json(&workspace, &home, &["undo", "--json"]);
    assert!(!refused.status.success());
    let value = parse_one(&refused);
    assert_eq!(value["ok"], false);
    assert!(
        value["error"]
            .as_str()
            .is_some_and(|text| text.contains("--yes"))
    );

    let undone = run_json(&workspace, &home, &["undo", "--yes", "--json"]);
    assert!(undone.status.success());
    let value = parse_one(&undone);
    assert_eq!(value["ok"], true);
    assert_eq!(value["snapshot_id"], baseline.to_hex());
    assert!(
        value["restored"]
            .as_array()
            .is_some_and(|items| !items.is_empty())
    );
    assert_eq!(fs::read(&file).expect("read undone file"), b"one");
}

#[test]
fn log_json_exits_quietly_when_piped() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home, vault_root) = setup_workspace(&temp);
    let vault = Vault::open(&vault_root).expect("open vault");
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
        .args(["log", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().expect("spawn flash");
    let stdout = child.stdout.take().expect("stdout");
    let mut reader = BufReader::new(stdout);
    let mut first_line = String::new();
    reader.read_line(&mut first_line).expect("read first line");
    drop(reader);
    let output = child.wait_with_output().expect("wait for flash");
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("panicked"), "{stderr}");
    assert!(!stderr.contains("Broken pipe"), "{stderr}");
    assert!(!first_line.is_empty());
}
