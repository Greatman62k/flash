#![forbid(unsafe_code)]

use std::fs;
use std::path::Path;
use std::process::Command;

use flash_cli::trust;
use tempfile::tempdir;

fn setup_command(home: &Path, trust_dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .env_clear()
        .env("HOME", home.parent().expect("home parent"))
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_HOME", home)
        .env("FLASH_TRUST_DIR", trust_dir)
        .args(args)
        .output()
        .expect("run flash")
}

#[test]
fn setup_no_service_registers_and_does_not_attempt_service_installation() {
    let temp = tempdir().expect("temp dir");
    let home = temp.path().join("flash-home");
    let trust_dir = temp.path().join("trust");
    fs::create_dir_all(&home).expect("home");
    fs::create_dir_all(&trust_dir).expect("trust dir");
    fs::write(trust_dir.join("HOME"), format!("{}\n", home.display())).expect("register home");

    let setup = setup_command(&home, &trust_dir, &["setup", "--no-service"]);
    assert!(
        setup.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&setup.stdout),
        String::from_utf8_lossy(&setup.stderr)
    );
    let stdout = String::from_utf8_lossy(&setup.stdout);
    assert!(stdout.contains("background service skipped"), "{stdout}");
    assert!(home.join("SERVICE_SKIPPED").is_file());
    assert!(home.join("bin/git").is_symlink());
    assert!(trust_dir.join("SETUP").is_file());

    let doctor = setup_command(&home, &trust_dir, &["doctor", "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&doctor.stdout).expect("doctor json");
    let service = report["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|check| check["name"] == "Background service")
        .expect("background service check");
    assert_eq!(service["state"], "skip");
    assert!(
        service["problems"][0]
            .as_str()
            .expect("skip detail")
            .contains("intentionally skipped")
    );

    // A supervisor can start the foreground daemon without installing a
    // platform service; doctor recognises its fresh heartbeat as healthy.
    flash_cli::project::write_daemon_heartbeat(&home).expect("write daemon heartbeat");
    let doctor = setup_command(&home, &trust_dir, &["doctor", "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&doctor.stdout).expect("doctor json");
    let service = report["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|check| check["name"] == "Background service")
        .expect("background service check");
    assert_eq!(service["state"], "ok");
}

#[test]
fn an_explicit_system_home_is_pinned_for_unmapped_runtime_uids() {
    let temp = tempdir().expect("temp dir");
    let home = temp.path().join("flash-home");
    let system_dir = temp.path().join("etc/flash");
    fs::create_dir_all(&home).expect("home");

    let setup = Command::new(env!("CARGO_BIN_EXE_flash"))
        .env_clear()
        .env("HOME", temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_HOME", &home)
        .env("FLASH_TRUST_DIR", &system_dir)
        .env("FLASH_SYSTEM_TRUST_DIR", &system_dir)
        .args(["setup", "--no-service", "--system-home"])
        .output()
        .expect("run container setup");
    assert!(
        setup.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&setup.stdout),
        String::from_utf8_lossy(&setup.stderr)
    );
    assert_eq!(
        trust::registered_home(Some(&system_dir)).expect("read system pin"),
        Some(home.clone())
    );

    // The pinned system path wins over an altered FLASH_HOME for an account
    // whose trust directory is the system registration directory.
    let fake_home = temp.path().join("untrusted-home");
    let doctor = Command::new(env!("CARGO_BIN_EXE_flash"))
        .env_clear()
        .env("HOME", temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_HOME", &fake_home)
        .env("FLASH_TRUST_DIR", &system_dir)
        .env("FLASH_SYSTEM_TRUST_DIR", &system_dir)
        .args(["doctor", "--json"])
        .output()
        .expect("run doctor from pinned system home");
    let report: serde_json::Value = serde_json::from_slice(&doctor.stdout).expect("doctor json");
    let registration = report["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|check| check["name"] == "Flash home registration")
        .expect("registration check");
    assert_eq!(registration["state"], "ok");
    assert!(String::from_utf8_lossy(&doctor.stderr).contains("ignoring FLASH_HOME"));
}

#[test]
fn an_unmapped_runtime_uid_fails_closed_without_the_system_home_pin() {
    let temp = tempdir().expect("temp dir");
    let system_dir = temp.path().join("etc/flash");
    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .env_clear()
        .env("HOME", temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_HOME", temp.path().join("untrusted-home"))
        .env("FLASH_TRUST_DIR", &system_dir)
        .env("FLASH_SYSTEM_TRUST_DIR", &system_dir)
        .args(["doctor", "--json"])
        .output()
        .expect("run doctor without system pin");
    assert_eq!(output.status.code(), Some(1));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("error json");
    let error = value["error"].as_str().expect("error message");
    assert!(error.contains("no system Flash home is pinned"), "{error}");
    assert!(
        error.contains("flash setup --no-service --system-home"),
        "{error}"
    );
}
#[test]
fn an_unmapped_runtime_uid_cannot_create_its_own_system_home_pin() {
    let temp = tempdir().expect("temp dir");
    let home = temp.path().join("flash-home");
    let system_dir = temp.path().join("etc/flash");
    fs::create_dir_all(&home).expect("home");
    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .env_clear()
        .env("HOME", temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_HOME", &home)
        .env("FLASH_TRUST_DIR", &system_dir)
        .env("FLASH_SYSTEM_TRUST_DIR", &system_dir)
        .args(["setup", "--no-service"])
        .output()
        .expect("run setup without system pin");
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("no system Flash home is pinned"), "{error}");
    assert!(
        !home.join("bin/git").exists(),
        "preflight must not partially install"
    );
}

#[test]
fn setup_marks_where_the_daemon_will_start_reading_the_event_log() {
    let temp = tempdir().expect("temp dir");
    let home = temp.path().join("flash-home");
    let trust_dir = temp.path().join("trust");
    fs::create_dir_all(&home).expect("home");
    fs::create_dir_all(&trust_dir).expect("trust dir");
    fs::write(trust_dir.join("HOME"), format!("{}\n", home.display())).expect("register home");
    let old = b"1\toff\t/w/old\t\n";
    fs::write(home.join("events.log"), old).expect("an old log");

    let setup = setup_command(&home, &trust_dir, &["setup", "--no-service"]);
    assert!(
        setup.status.success(),
        "{}",
        String::from_utf8_lossy(&setup.stderr)
    );

    let seen = fs::read_to_string(home.join("events.seen")).expect("setup saves a position");
    assert_eq!(seen.trim(), old.len().to_string());

    // Running setup again does not move it past what the daemon has not read.
    fs::write(
        home.join("events.log"),
        [&old[..], b"2\toff\t/w/new\t\n"].concat(),
    )
    .expect("log");
    let again = setup_command(&home, &trust_dir, &["setup", "--no-service"]);
    assert!(
        again.status.success(),
        "{}",
        String::from_utf8_lossy(&again.stderr)
    );
    let seen = fs::read_to_string(home.join("events.seen")).expect("position kept");
    assert_eq!(seen.trim(), old.len().to_string());
}
