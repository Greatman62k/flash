#![forbid(unsafe_code)]

//! Setup, uninstall, doctor and linked-worktree coverage for agent hooks.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use tempfile::tempdir;

mod common;

fn run_flash(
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

#[test]
fn setup_installs_agent_hooks_and_uninstall_removes_them() {
    let temp = tempdir().expect("temp dir");
    let home = temp.path().join("home");
    let flash_home = temp.path().join("flash-home");
    let trust_dir = temp.path().join("trust");
    fs::create_dir_all(home.join(".claude")).expect("claude dir");
    fs::create_dir_all(home.join(".codex")).expect("codex dir");
    fs::create_dir_all(home.join(".config/opencode")).expect("opencode dir");
    fs::create_dir_all(&flash_home).expect("flash home");
    fs::create_dir_all(&trust_dir).expect("trust dir");
    fs::write(
        home.join(".claude/settings.json"),
        r#"{"permissions":{"allow":["Bash(ls *)"]}}"#,
    )
    .expect("write claude settings");

    let setup = run_flash(
        &home,
        &flash_home,
        &trust_dir,
        "n\n",
        &["setup", "--no-service"],
    );
    common::assert_success(&setup);
    let claude = fs::read_to_string(home.join(".claude/settings.json")).expect("claude settings");
    assert!(claude.contains("hook --agent claude"), "{claude}");
    let codex = fs::read_to_string(home.join(".codex/hooks.json")).expect("codex hooks");
    assert!(codex.contains("hook --agent codex"), "{codex}");
    assert!(
        home.join(".config/opencode/plugins/flash-guard.js")
            .is_file()
    );

    let problems =
        flash_cli::agent_hooks::doctor_problems(&home, Path::new(env!("CARGO_BIN_EXE_flash")));
    assert!(problems.is_empty(), "{problems:?}");

    let uninstall = run_flash(&home, &flash_home, &trust_dir, "y\n", &["uninstall"]);
    common::assert_success(&uninstall);
    let claude = fs::read_to_string(home.join(".claude/settings.json")).expect("claude settings");
    assert!(!claude.contains("hook --agent claude"), "{claude}");
    assert!(claude.contains("Bash(ls *)"), "{claude}");
    let codex = fs::read_to_string(home.join(".codex/hooks.json")).expect("codex hooks");
    assert!(!codex.contains("hook --agent codex"), "{codex}");
    assert!(
        !home
            .join(".config/opencode/plugins/flash-guard.js")
            .exists()
    );
}

#[test]
fn doctor_problems_reports_a_missing_hook() {
    let temp = tempdir().expect("temp dir");
    let home = temp.path();
    fs::create_dir_all(home.join(".claude")).expect("claude dir");
    let exe = std::env::current_exe().expect("current exe");
    let problems = flash_cli::agent_hooks::doctor_problems(home, &exe);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("Claude Code"), "{problems:?}");
    flash_cli::agent_hooks::install(home, &exe, flash_cli::agent_hooks::Agent::Claude)
        .expect("install");
    assert!(flash_cli::agent_hooks::doctor_problems(home, &exe).is_empty());
}
