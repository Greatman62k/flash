#![allow(dead_code)]

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

pub fn run_flash(
    home: &Path,
    flash_home: &Path,
    trust_dir: &Path,
    answer: &str,
    args: &[&str],
) -> Output {
    let tty = home.join("answer");
    fs::write(&tty, answer).expect("write answer");
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_HOME", flash_home)
        .env("FLASH_TRUST_DIR", trust_dir)
        .env("FLASH_TEST_TTY", &tty)
        .env("FLASH_TEST_UI_TTY", "none")
        .args(args)
        .output()
        .expect("run flash")
}

pub fn temp_setup() -> (
    tempfile::TempDir,
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let temp = tempfile::tempdir().expect("temp dir");
    let home = temp.path().join("home");
    let flash_home = temp.path().join("flash-home");
    let trust_dir = temp.path().join("trust");
    fs::create_dir_all(&home).expect("home dir");
    fs::create_dir_all(&flash_home).expect("flash home");
    fs::create_dir_all(&trust_dir).expect("trust dir");
    (temp, home, flash_home, trust_dir)
}
