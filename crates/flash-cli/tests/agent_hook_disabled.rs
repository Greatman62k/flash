#![forbid(unsafe_code)]

//! `flash doctor` says when Claude Code's own settings stop Flash's hook.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

mod agent_hook_util;
mod common;

const REPORT: &str = "Claude Code hook is disabled";
const OFF: &str = r#"{"disableAllHooks": true}"#;
const ON: &str = r#"{"disableAllHooks": false}"#;

/// `flash setup` with Claude Code present, and one project with a subfolder.
struct Claude {
    _temp: tempfile::TempDir,
    home: PathBuf,
    flash_home: PathBuf,
    trust_dir: PathBuf,
    project: PathBuf,
}

impl Claude {
    fn new() -> Self {
        let (temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
        fs::create_dir_all(home.join(".claude")).expect("claude dir");
        common::assert_success(&agent_hook_util::run_flash(
            &home,
            &flash_home,
            &trust_dir,
            "n\n",
            &["setup", "--no-service"],
        ));
        let project = temp.path().join("app");
        common::new_repo(&project);
        fs::create_dir_all(project.join("src")).expect("subfolder");
        Self {
            _temp: temp,
            home,
            flash_home,
            trust_dir,
            project,
        }
    }

    fn doctor(&self, dir: &Path) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_flash"))
            .current_dir(dir)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("FLASH_HOME", &self.flash_home)
            .env("FLASH_TRUST_DIR", &self.trust_dir)
            .env("FLASH_TEST_UI_TTY", "none")
            .arg("doctor")
            .output()
            .expect("run doctor");
        let text = common::stdout(&output) + &common::stderr(&output);
        assert!(text.contains("Agent hooks"), "{text}");
        text
    }

    /// Add `disableAllHooks` to the user's settings, keeping Flash's hook.
    fn user_disables(&self) {
        let path = self.home.join(".claude/settings.json");
        let text = fs::read_to_string(&path).expect("settings");
        let text = text.replacen('{', "{\"disableAllHooks\": true,", 1);
        fs::write(path, text).expect("write settings");
    }

    fn project_file(&self, name: &str, text: &str) {
        let dir = self.project.join(".claude");
        fs::create_dir_all(&dir).expect("project claude dir");
        fs::write(dir.join(name), text).expect("write project settings");
    }
}

#[test]
fn a_fresh_install_is_not_reported() {
    let claude = Claude::new();

    assert!(!claude.doctor(&claude.project).contains(REPORT));
}

#[test]
fn hooks_disabled_in_user_settings_are_reported() {
    let claude = Claude::new();
    claude.user_disables();

    let report = claude.doctor(&claude.project);

    assert!(report.contains(REPORT), "{report}");
    assert!(report.contains("disableAllHooks is true in"), "{report}");
}

#[test]
fn hooks_disabled_by_either_project_file_are_reported_from_a_subfolder() {
    for name in ["settings.json", "settings.local.json"] {
        let claude = Claude::new();
        claude.project_file(name, OFF);

        let report = claude.doctor(&claude.project.join("src"));

        assert!(report.contains(REPORT), "{name}: {report}");
        assert!(report.contains(name), "{name}: {report}");
    }
}

#[test]
fn a_project_that_turns_hooks_back_on_overrides_the_user() {
    let claude = Claude::new();
    claude.user_disables();
    claude.project_file("settings.json", ON);

    assert!(!claude.doctor(&claude.project).contains(REPORT));
}

#[test]
fn the_local_file_overrides_the_shared_project_file() {
    let claude = Claude::new();
    claude.project_file("settings.json", OFF);
    claude.project_file("settings.local.json", ON);

    assert!(!claude.doctor(&claude.project).contains(REPORT));
}

#[test]
fn project_settings_that_cannot_be_read_are_reported() {
    let claude = Claude::new();
    claude.project_file("settings.local.json", "{ not json");

    let report = claude.doctor(&claude.project);

    assert!(
        report.contains("Claude Code hook config could not be read"),
        "{report}"
    );
}
