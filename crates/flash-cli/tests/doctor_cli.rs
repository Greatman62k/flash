#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use flash_cli::project::{self, vault_path};
use flash_cli::setup::{SetupPaths, setup_machine, shell_files_for};
use flash_engine::Vault;
use flash_engine::watch::WatcherStatus;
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

fn write_file(path: &Path, contents: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, contents).expect("write file");
}

fn write_executable(path: &Path, contents: &[u8]) {
    write_file(path, contents);
    let mut permissions = fs::metadata(path).expect("metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("chmod executable");
}

fn setup_doctor_env(temp: &tempfile::TempDir) -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
    let home = temp.path().join("home");
    let flash_home = temp.path().join("flash-home");
    let workspace = temp.path().join("repo");
    let service_bin = temp.path().join("service-bin");
    let system_bin = temp.path().join("system-bin");
    fs::create_dir_all(&home).expect("create home");
    fs::create_dir_all(&workspace).expect("create repo");
    assert!(
        Command::new(find_git())
            .env("FLASH_HOME", &flash_home)
            .arg("-C")
            .arg(&workspace)
            .args(["init", "-b", "main"])
            .status()
            .expect("run git init")
            .success()
    );

    // Where fish is installed, a fully protected machine has it hooked too.
    fs::create_dir_all(home.join(".config/fish")).expect("fish config");
    let paths = SetupPaths {
        flash_home: flash_home.clone(),
        real_git: find_git(),
        current_exe: PathBuf::from(env!("CARGO_BIN_EXE_flash")),
        shell_files: shell_files_for(&home),
    };
    setup_machine(&paths).expect("setup machine");
    write_file(
        &home.join(".config/systemd/user/flash.service"),
        b"[Unit]\n",
    );
    write_file(
        &home.join("Library/LaunchAgents/com.flash.watcher.plist"),
        b"<plist/>\n",
    );
    write_executable(&service_bin.join("systemctl"), b"#!/bin/sh\nexit 3\n");
    write_executable(&service_bin.join("launchctl"), b"#!/bin/sh\nexit 1\n");
    fs::create_dir_all(&system_bin).expect("create system bin");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_flash"), system_bin.join("git"))
        .expect("create system wrapper");
    let vault_root = vault_path(&flash_home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    (home, flash_home, workspace, service_bin, system_bin)
}

fn run_doctor(
    home: &Path,
    flash_home: &Path,
    workspace: &Path,
    service_bin: &Path,
    system_bin: Option<&Path>,
) -> std::process::Output {
    run_doctor_with_bash_env(
        home,
        flash_home,
        workspace,
        service_bin,
        system_bin,
        system_bin.is_some(),
    )
}

fn doctor_command(
    home: &Path,
    flash_home: &Path,
    workspace: &Path,
    service_bin: &Path,
    system_bin: Option<&Path>,
    with_bash_env: bool,
) -> Command {
    let original_path = std::env::var_os("PATH").expect("PATH is set");
    let path_env = std::env::join_paths(
        std::iter::once(flash_home.join("bin"))
            .chain(system_bin.map(Path::to_path_buf))
            .chain(std::iter::once(service_bin.to_path_buf()))
            .chain(std::env::split_paths(&original_path)),
    )
    .expect("join PATH");
    let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
    command
        .current_dir(workspace)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("FLASH_HOME", flash_home)
        .env("PATH", path_env)
        .arg("doctor");
    if with_bash_env {
        command.env("BASH_ENV", flash_home.join("env.sh"));
    } else {
        command.env_remove("BASH_ENV");
    }
    command
}

fn run_doctor_with_bash_env(
    home: &Path,
    flash_home: &Path,
    workspace: &Path,
    service_bin: &Path,
    system_bin: Option<&Path>,
    with_bash_env: bool,
) -> std::process::Output {
    doctor_command(
        home,
        flash_home,
        workspace,
        service_bin,
        system_bin,
        with_bash_env,
    )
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
        last_reconcile_ms: Some(now),
        last_capture_ms: Some(now),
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
    let (home, flash_home, workspace, service_bin, system_bin) = setup_doctor_env(&temp);
    let vault_root = vault_path(&flash_home, &workspace).expect("vault path");

    write_status(&vault_root, false);
    project::write_daemon_heartbeat(&flash_home).expect("write daemon heartbeat");
    let healthy = run_doctor(
        &home,
        &flash_home,
        &workspace,
        &service_bin,
        Some(&system_bin),
    );
    assert!(
        healthy.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&healthy.stdout),
        String::from_utf8_lossy(&healthy.stderr)
    );
    let stdout = String::from_utf8_lossy(&healthy.stdout);
    assert!(
        stdout.contains("flash: doctor found no problems"),
        "{stdout}"
    );
    assert!(
        !stdout.contains('\x1b'),
        "piped output must stay plain: {stdout}"
    );

    write_status(&vault_root, true);
    project::write_daemon_heartbeat(&flash_home).expect("write daemon heartbeat");
    let degraded = run_doctor(
        &home,
        &flash_home,
        &workspace,
        &service_bin,
        Some(&system_bin),
    );
    assert!(!degraded.status.success());
    let stderr = String::from_utf8_lossy(&degraded.stderr);
    assert!(stderr.contains("watcher degraded"), "{stderr}");
    assert!(stderr.contains("backend event queue failed"), "{stderr}");
}

#[test]
fn doctor_fails_when_service_is_installed_but_not_active() {
    let temp = tempdir().expect("temp dir");
    let (home, flash_home, workspace, service_bin, system_bin) = setup_doctor_env(&temp);
    let vault_root = vault_path(&flash_home, &workspace).expect("vault path");
    write_status(&vault_root, false);
    let _ = fs::remove_file(flash_home.join("DAEMON"));

    let output = run_doctor(
        &home,
        &flash_home,
        &workspace,
        &service_bin,
        Some(&system_bin),
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reports_inactive_service = if cfg!(target_os = "macos") {
        stderr.contains("not loaded")
    } else {
        stderr.contains("not active") || stderr.contains("service")
    };
    assert!(reports_inactive_service, "{stderr}");
}

#[test]
fn doctor_reports_uncovered_fresh_non_interactive_shells() {
    let temp = tempdir().expect("temp dir");
    let (home, flash_home, workspace, service_bin, _system_bin) = setup_doctor_env(&temp);
    let vault_root = vault_path(&flash_home, &workspace).expect("vault path");
    write_status(&vault_root, false);
    project::write_daemon_heartbeat(&flash_home).expect("write daemon heartbeat");

    let output = run_doctor(&home, &flash_home, &workspace, &service_bin, None);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("bash -c"), "{stderr}");
    assert!(stderr.contains("sh -c"), "{stderr}");
    assert!(stderr.contains("flash run"), "{stderr}");
    assert!(
        !stderr.contains('\x1b'),
        "piped output must stay plain: {stderr}"
    );
}

#[test]
fn doctor_warns_when_bash_env_is_not_set() {
    let temp = tempdir().expect("temp dir");
    let (home, flash_home, workspace, service_bin, system_bin) = setup_doctor_env(&temp);
    let vault_root = vault_path(&flash_home, &workspace).expect("vault path");
    write_status(&vault_root, false);
    project::write_daemon_heartbeat(&flash_home).expect("write daemon heartbeat");

    let output = run_doctor_with_bash_env(
        &home,
        &flash_home,
        &workspace,
        &service_bin,
        Some(&system_bin),
        false,
    );
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BASH_ENV is not set"), "{stderr}");
}

#[test]
fn doctor_json_reports_checks_and_problems() {
    let temp = tempdir().expect("temp dir");
    let (home, flash_home, workspace, service_bin, system_bin) = setup_doctor_env(&temp);
    let vault_root = vault_path(&flash_home, &workspace).expect("vault path");
    write_status(&vault_root, false);
    project::write_daemon_heartbeat(&flash_home).expect("write daemon heartbeat");

    let healthy = doctor_command(
        &home,
        &flash_home,
        &workspace,
        &service_bin,
        Some(&system_bin),
        true,
    )
    .arg("--json")
    .output()
    .expect("run doctor --json");
    assert!(
        healthy.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&healthy.stderr)
    );
    let stdout = String::from_utf8_lossy(&healthy.stdout);
    assert!(!stdout.contains('\x1b'), "{stdout}");
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("parse doctor JSON");
    assert_eq!(value["version"], 1);
    assert_eq!(value["ok"], true);
    assert!(value["checks"].as_array().is_some_and(|checks| {
        checks
            .iter()
            .any(|check| check["name"] == "Git wrapper" && check["state"] == "ok")
    }));

    let broken = doctor_command(&home, &flash_home, &workspace, &service_bin, None, false)
        .arg("--json")
        .output()
        .expect("run doctor --json uncovered");
    assert!(!broken.status.success());
    let stdout = String::from_utf8_lossy(&broken.stdout);
    let value: serde_json::Value = serde_json::from_str(&stdout).expect("parse doctor JSON");
    assert_eq!(value["ok"], false);
    assert!(value["problems"].as_array().is_some_and(|problems| {
        problems.iter().any(|problem| {
            problem
                .as_str()
                .is_some_and(|text| text.contains("bash -c"))
        })
    }));
    assert!(value["checks"].as_array().is_some_and(|checks| {
        checks.iter().any(|check| {
            check["name"] == "Non-interactive bash (bash -c)" && check["state"] == "fail"
        })
    }));
}

const SSH_PROBE: &str = "sshd-style bash (bash -c over ssh)";

fn check_state(value: &serde_json::Value, name: &str) -> Option<String> {
    value["checks"]
        .as_array()?
        .iter()
        .find(|check| check["name"] == name)
        .and_then(|check| check["state"].as_str().map(str::to_string))
}

fn doctor_json(
    home: &Path,
    flash_home: &Path,
    workspace: &Path,
    service_bin: &Path,
    system_bin: Option<&Path>,
) -> serde_json::Value {
    let output = doctor_command(home, flash_home, workspace, service_bin, system_bin, true)
        .arg("--json")
        .output()
        .expect("run doctor --json");
    serde_json::from_slice(&output.stdout).expect("parse doctor JSON")
}

#[test]
fn doctor_probes_bash_run_the_way_sshd_runs_a_remote_command() {
    let temp = tempdir().expect("temp dir");
    let (home, flash_home, workspace, service_bin, system_bin) = setup_doctor_env(&temp);
    let value = doctor_json(
        &home,
        &flash_home,
        &workspace,
        &service_bin,
        Some(&system_bin),
    );
    let state = check_state(&value, SSH_PROBE);
    assert!(
        matches!(state.as_deref(), Some("ok" | "skip")),
        "{state:?} in {value}"
    );
}

/// With `SSH_CLIENT` set, bash reads `~/.bashrc` and ignores `BASH_ENV`, so a
/// `.bashrc` without the Flash hook leaves a remote command on real Git even
/// though plain `bash -c` is covered. Not every bash build does this.
#[test]
fn a_bashrc_without_the_hook_is_reported_only_for_the_sshd_style_mode() {
    let temp = tempdir().expect("temp dir");
    let (home, flash_home, workspace, service_bin, _) = setup_doctor_env(&temp);
    let marker = home.join("bashrc-was-read");
    write_file(
        &home.join(".bashrc"),
        format!("touch '{}'\n", marker.display()).as_bytes(),
    );
    let probe = Command::new("bash")
        .args(["-c", "true"])
        .env_clear()
        .env("HOME", &home)
        .env("PATH", "/usr/bin:/bin")
        .env("SSH_CLIENT", "127.0.0.1 40000 22")
        .status()
        .expect("run bash");
    if !probe.success() || !marker.exists() {
        return; // this bash does not treat `bash -c` over ssh specially
    }
    let value = doctor_json(&home, &flash_home, &workspace, &service_bin, None);
    assert_eq!(check_state(&value, SSH_PROBE).as_deref(), Some("fail"));
    assert_eq!(
        check_state(&value, "Non-interactive bash (bash -c)").as_deref(),
        Some("ok")
    );
}
