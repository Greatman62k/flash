#![forbid(unsafe_code)]

//! What `flash doctor` and `flash uninstall` do for fish. These run the real
//! binary with its own `HOME`, so no test reads the developer's fish files.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

use tempfile::{TempDir, tempdir};

struct Fixture {
    temp: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempdir().expect("tempdir");
        fs::create_dir_all(temp.path().join("home")).expect("home");
        Self { temp }
    }

    fn home(&self) -> PathBuf {
        self.temp.path().join("home")
    }

    fn command(&self, program: &str, xdg: Option<&str>) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(self.temp.path())
            .env_clear()
            .env("HOME", self.home())
            .env("PATH", "/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin")
            .env("FLASH_HOME", self.temp.path().join("flash-home"))
            .env("FLASH_TRUST_DIR", self.temp.path().join("trust"));
        if let Some(xdg) = xdg {
            command.env("XDG_CONFIG_HOME", self.temp.path().join(xdg));
        }
        command
    }

    fn flash(&self, args: &[&str], xdg: Option<&str>) -> Output {
        self.command(env!("CARGO_BIN_EXE_flash"), xdg)
            .args(args)
            .output()
            .expect("run flash")
    }

    fn setup(&self, xdg: Option<&str>) {
        let output = self.flash(&["setup", "--no-service"], xdg);
        assert!(output.status.success(), "setup: {output:?}");
    }

    /// The doctor checks whose name mentions fish, as (name, state).
    fn fish_checks(&self, xdg: Option<&str>) -> Vec<(String, String)> {
        let output = self.flash(&["doctor", "--json"], xdg);
        let report: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("doctor json");
        let checks = report["checks"].as_array().expect("checks");
        checks
            .iter()
            .map(|check| {
                let name = check["name"].as_str().expect("name").to_string();
                (name, check["state"].as_str().expect("state").to_string())
            })
            .filter(|(name, _)| name.contains("fish"))
            .collect()
    }
}

/// CI sets `FLASH_REQUIRE_FISH`, so a missing fish fails there instead of skipping.
fn fish_is_installed() -> bool {
    let found = Command::new("fish").arg("--version").output().is_ok();
    assert!(
        found || std::env::var_os("FLASH_REQUIRE_FISH").is_none(),
        "fish is required but not installed"
    );
    found
}

#[test]
fn the_hook_follows_xdg_config_home() {
    let f = Fixture::new();
    fs::create_dir_all(f.temp.path().join("xdg/fish")).expect("fish dir");
    f.setup(Some("xdg"));
    assert!(f.temp.path().join("xdg/fish/conf.d/flash.fish").is_file());
    if !fish_is_installed() {
        return;
    }
    let output = f
        .command("fish", Some("xdg"))
        .args(["-c", "command -v git"])
        .output()
        .expect("run fish");
    let git = String::from_utf8_lossy(&output.stdout);
    assert!(git.trim().ends_with("flash-home/bin/git"), "{git}");
    let checks = f.fish_checks(Some("xdg"));
    assert!(checks.iter().all(|(_, state)| state == "ok"), "{checks:?}");
}

#[test]
fn doctor_catches_an_interactive_only_path_change() {
    if !fish_is_installed() {
        return;
    }
    let f = Fixture::new();
    let config = f.home().join(".config/fish");
    fs::create_dir_all(&config).expect("fish dir");
    fs::write(
        config.join("config.fish"),
        "status is-interactive; and set -gx PATH /usr/bin $PATH\n",
    )
    .expect("config");
    f.setup(None);
    let checks = f.fish_checks(None);
    let failed: Vec<&str> = checks
        .iter()
        .filter(|(_, state)| state == "fail")
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(failed, ["Interactive fish (fish -ic)"], "{checks:?}");
}

#[test]
fn doctor_warns_when_fish_is_installed_but_not_hooked() {
    if !fish_is_installed() {
        return;
    }
    let f = Fixture::new();
    f.setup(None);
    assert_eq!(f.fish_checks(None), [("fish hook".into(), "warn".into())]);
    assert!(
        !f.home().join(".config/fish").exists(),
        "doctor creates nothing"
    );
}

#[test]
fn uninstall_removes_the_fish_hook_file() {
    let f = Fixture::new();
    fs::create_dir_all(f.home().join(".config/fish")).expect("fish dir");
    f.setup(None);
    let hook = f.home().join(".config/fish/conf.d/flash.fish");
    assert!(hook.is_file());
    let answer = f.temp.path().join("answer");
    fs::write(&answer, "y\n").expect("answer");
    let output = f
        .command(env!("CARGO_BIN_EXE_flash"), None)
        .env("FLASH_TEST_TTY", answer)
        .arg("uninstall")
        .output()
        .expect("run uninstall");
    assert!(output.status.success(), "{output:?}");
    assert!(!hook.exists(), "no empty hook file left behind");
}
