#![forbid(unsafe_code)]

//! Codex types into a running shell without running a hook, so setup turns
//! that off in Codex's settings.

use std::fs;
use std::path::PathBuf;

mod agent_hook_util;
mod common;

const OFF: &str = "unified_exec_tty = false # added by Flash";
const REPORT: &str = "Codex can type into a running shell";

struct Codex {
    _temp: tempfile::TempDir,
    home: PathBuf,
    flash_home: PathBuf,
    trust_dir: PathBuf,
}

impl Codex {
    fn new(config: Option<&str>) -> Self {
        let (temp, home, flash_home, trust_dir) = agent_hook_util::temp_setup();
        fs::create_dir_all(home.join(".codex")).expect("codex dir");
        if let Some(config) = config {
            fs::write(home.join(".codex/config.toml"), config).expect("write config");
        }
        let codex = Self {
            _temp: temp,
            home,
            flash_home,
            trust_dir,
        };
        codex.flash("n\n", &["setup", "--no-service"]);
        codex
    }

    fn flash(&self, input: &str, args: &[&str]) -> String {
        let output =
            agent_hook_util::run_flash(&self.home, &self.flash_home, &self.trust_dir, input, args);
        common::stdout(&output) + &common::stderr(&output)
    }

    fn config(&self) -> String {
        fs::read_to_string(self.home.join(".codex/config.toml")).unwrap_or_default()
    }
}

#[test]
fn setup_turns_typing_off_once_and_uninstall_takes_it_back() {
    let before = "# mine\nmodel = \"m\"\n\n[features]\nhooks = true # keep\n";
    let codex = Codex::new(Some(before));

    codex.flash("n\n", &["setup", "--no-service"]);
    assert_eq!(codex.config().matches(OFF).count(), 1, "{}", codex.config());
    assert!(codex.config().starts_with(before), "{}", codex.config());

    codex.flash("y\n", &["uninstall"]);
    assert_eq!(codex.config(), before);
}

#[test]
fn a_config_without_features_is_left_as_it_was() {
    for before in [None, Some("model = \"m\"\n\n[tui]\nx = 1\n")] {
        let codex = Codex::new(before);
        assert!(codex.config().contains(OFF), "{}", codex.config());

        codex.flash("y\n", &["uninstall"]);
        assert_eq!(codex.config().trim_end(), before.unwrap_or("").trim_end());
    }
}

#[test]
fn the_users_own_value_is_kept_and_reported() {
    for before in [
        "[features]\nunified_exec_tty = true\n",
        "features = { hooks = true }\n",
        "not [ toml\n",
    ] {
        let codex = Codex::new(Some(before));
        assert_eq!(codex.config(), before);
        assert!(codex.flash("n\n", &["doctor"]).contains(REPORT), "{before}");

        codex.flash("y\n", &["uninstall"]);
        assert_eq!(codex.config(), before);
    }
}

#[test]
fn a_users_false_is_not_removed() {
    let before = "[features]\nunified_exec_tty = false\n";
    let codex = Codex::new(Some(before));

    assert!(!codex.flash("n\n", &["doctor"]).contains(REPORT));
    codex.flash("y\n", &["uninstall"]);
    assert_eq!(codex.config(), before);
}

#[test]
fn the_hook_refuses_to_turn_typing_back_on() {
    let codex = Codex::new(None);
    for command in [
        "codex -c features.unified_exec_tty=true exec go",
        "codex --enable unified_exec_tty",
        "codex features enable unified_exec_tty",
        "echo 'unified_exec_tty = true' >> ~/.codex/config.toml",
    ] {
        let output = codex.flash("", &["hook", "--agent", "codex", "--command", command]);
        assert!(output.contains("BLOCKED"), "{command}: {output}");
    }
}
