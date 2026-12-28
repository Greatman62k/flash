#![forbid(unsafe_code)]

//! `install.sh` puts `flash` in `~/.local/bin`, which is often not on PATH.
//! New shells must still find it after `flash setup`.

use std::fs;
use std::path::Path;
use std::process::Command;

use tempfile::tempdir;

/// Run `flash setup` from a copy of the binary at `install_dir`, then ask a
/// shell that loads Flash's environment what `command -v flash` finds.
fn flash_in_a_new_shell(install_dir: &str) -> (String, String) {
    let temp = tempdir().expect("temp dir");
    let user = fs::canonicalize(temp.path()).expect("canonical temp dir");
    let home = user.join("flash-home");
    let trust = user.join("trust");
    let bin = user.join(install_dir);
    for dir in [&home, &trust, &bin] {
        fs::create_dir_all(dir).expect("dirs");
    }
    fs::write(trust.join("HOME"), format!("{}\n", home.display())).expect("register");
    let flash = bin.join("flash");
    fs::copy(env!("CARGO_BIN_EXE_flash"), &flash).expect("install");
    let setup = Command::new(&flash)
        .env_clear()
        .env("HOME", &user)
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_HOME", &home)
        .env("FLASH_TRUST_DIR", &trust)
        .args(["setup", "--no-service"])
        .output()
        .expect("run setup");
    assert!(setup.status.success(), "{setup:?}");
    let found = shell(&home.join("env.sh"), "command -v flash; echo \"$PATH\"");
    (found, flash.display().to_string())
}

fn shell(env_file: &Path, script: &str) -> String {
    let output = Command::new("/bin/sh")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .args(["-c", &format!(". \"$1\"; . \"$1\"; {script}"), "sh"])
        .arg(env_file)
        .output()
        .expect("run sh");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn a_flash_in_local_bin_is_found_after_setup() {
    let (found, flash) = flash_in_a_new_shell(".local/bin");
    let mut lines = found.lines();
    assert_eq!(lines.next(), Some(flash.as_str()), "{found}");
    let path = lines.next().unwrap_or_default();
    let dir = flash.trim_end_matches("/flash");
    // Once, and last, so that it shadows nothing.
    assert_eq!(path.matches(dir).count(), 1, "{path}");
    assert!(path.ends_with(dir), "{path}");
}

#[test]
fn a_flash_anywhere_else_adds_nothing_to_path() {
    let (found, _) = flash_in_a_new_shell("downloads");
    assert!(!found.contains("downloads"), "{found}");
}
