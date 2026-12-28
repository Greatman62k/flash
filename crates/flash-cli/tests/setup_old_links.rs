#![forbid(unsafe_code)]

//! After the Flash binary moves, `flash setup` names every link left behind in
//! one message, so that one cleanup is enough.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

mod agent_hook_util;
mod common;

const OLD: &str = "/old place/flash";
const LINKS: [&str; 3] = ["bin/git", "run-bin/rm", "run-bin/mv"];

struct Moved {
    _temp: tempfile::TempDir,
    home: PathBuf,
    flash_home: PathBuf,
    trust_dir: PathBuf,
    system_bin: PathBuf,
}

impl Moved {
    /// A machine that has been set up, with its links then left pointing at
    /// where the binary used to be.
    fn new() -> Self {
        let (temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
        let system_bin = home.join("system-bin");
        fs::create_dir_all(&system_bin).expect("system bin");
        let moved = Self {
            _temp: temp,
            home,
            flash_home,
            trust_dir,
            system_bin,
        };
        common::assert_success(&moved.setup());
        for link in LINKS {
            moved.point(&moved.flash_home.join(link), OLD);
        }
        moved
    }

    fn point(&self, link: &Path, target: &str) {
        let _ = fs::remove_file(link);
        symlink(target, link).expect("link");
    }

    fn setup(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_flash"))
            .args(["setup", "--no-service"])
            .current_dir(&self.home)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("FLASH_HOME", &self.flash_home)
            .env("FLASH_TRUST_DIR", &self.trust_dir)
            .env("FLASH_SYSTEM_BIN_DIR", &self.system_bin)
            .env("FLASH_TEST_TTY", "none")
            .env("FLASH_TEST_UI_TTY", "none")
            .output()
            .expect("run setup")
    }
}

/// Run the cleanup line the message gives, as a person would paste it.
fn run_cleanup(message: &str) {
    let line = message
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("rm -- "))
        .expect("a cleanup command");
    let status = Command::new("/bin/sh").args(["-c", line]).status();
    assert!(status.expect("run cleanup").success(), "{line}");
}

#[test]
fn every_old_link_is_named_at_once_and_one_cleanup_is_enough() {
    let moved = Moved::new();
    let environment = moved.flash_home.join("env.sh");
    fs::write(&environment, "untouched").expect("write env.sh");

    let refused = moved.setup();

    assert!(!refused.status.success());
    let message = common::stderr(&refused);
    for link in LINKS {
        let path = moved.flash_home.join(link);
        assert!(
            message.contains(&format!("{} -> {OLD}", path.display())),
            "{link} is not listed: {message}"
        );
    }
    assert_eq!(
        fs::read_to_string(&environment).expect("env.sh"),
        "untouched",
        "setup changed something before refusing"
    );

    run_cleanup(&message);
    common::assert_success(&moved.setup());
}

#[test]
fn the_system_wrapper_is_named_when_it_points_at_the_same_old_binary() {
    let moved = Moved::new();
    let system = moved.system_bin.join("git");
    moved.point(&system, OLD);

    let message = common::stderr(&moved.setup());

    assert!(
        message.contains(&format!("{} -> {OLD}", system.display())),
        "{message}"
    );
    assert!(message.contains("sudo rm -- "), "{message}");
    assert!(message.contains("setup --system"), "{message}");
}

#[test]
fn another_programs_system_git_link_is_left_out() {
    let moved = Moved::new();
    let system = moved.system_bin.join("git");
    moved.point(&system, "/opt/somewhere/git");

    let message = common::stderr(&moved.setup());

    assert!(
        !message.contains(&system.display().to_string()),
        "{message}"
    );
}

#[test]
fn a_file_that_is_not_a_link_is_never_in_the_removal_command() {
    let moved = Moved::new();
    let own = moved.flash_home.join("run-bin/rm");
    fs::remove_file(&own).expect("remove link");
    fs::write(&own, "my own script\n").expect("write file");

    let message = common::stderr(&moved.setup());

    let cleanup = message
        .lines()
        .find(|line| line.trim().starts_with("rm -- "))
        .expect("a cleanup command");
    assert!(!cleanup.contains("run-bin/rm"), "{message}");
    assert!(message.contains("move it aside"), "{message}");
    assert!(message.contains(&own.display().to_string()), "{message}");
    assert!(own.is_file());
}
