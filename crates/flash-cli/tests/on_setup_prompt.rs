#![forbid(unsafe_code)]

//! `flash on` before `flash setup`: interactive callers are asked whether to
//! run setup now or continue without it; non-interactive callers continue with
//! a warning, and a completed setup is not prompted again.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use common::{machine, stderr, stdout};

fn write_executable(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, contents).expect("write executable");
    let mut permissions = fs::metadata(path).expect("metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("chmod");
}

fn fake_service_managers(bin: &Path, exit_code: u8) {
    let script = format!("#!/bin/sh\nexit {exit_code}\n");
    write_executable(&bin.join("systemctl"), &script);
    write_executable(&bin.join("launchctl"), &script);
}

#[test]
fn on_when_not_set_up_interactive_yes_runs_setup_and_protects() {
    let m = machine();
    let fakebin = m.temp.path().join("fakebin");
    fake_service_managers(&fakebin, 0);

    let out = m.flash_in_with(&m.workspace, "y\n", &["on"], |command| {
        command
            .env("FLASH_HOME", &m.home)
            .env("PATH", format!("{}:/usr/bin:/bin", fakebin.display()));
    });
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(
        m.home.join("SETUP").is_file(),
        "choosing setup must leave the setup marker: {text}"
    );
    assert!(
        m.home.join("bin/git").is_symlink(),
        "choosing setup must install the Git wrapper: {text}"
    );
    assert!(
        m.home.join("env.sh").is_file(),
        "choosing setup must write env.sh: {text}"
    );
    assert!(
        m.home.join("run-bin/rm").is_symlink(),
        "choosing setup must install the run shims: {text}"
    );
    assert!(text.contains("setup complete"), "{text}");
    assert!(text.contains("baseline saved"), "{text}");
    assert!(m.vault_root().is_dir(), "{text}");
}

#[test]
fn on_when_not_set_up_interactive_no_continues_without_setup() {
    let m = machine();

    let out = m.flash_in(&m.workspace, "n\n", &["on"]);
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(
        text.contains("continuing without setup"),
        "declining setup must say it continues without setup: {text}"
    );
    assert!(
        !m.home.join("SETUP").is_file(),
        "declining setup must not run setup: {text}"
    );
    assert!(!m.home.join("bin/git").exists(), "{text}");
    assert!(!m.home.join("env.sh").exists(), "{text}");
    assert!(m.vault_root().is_dir(), "{text}");
    assert!(text.contains("baseline saved"), "{text}");
}

#[test]
fn on_when_not_set_up_without_a_terminal_continues_with_a_warning() {
    let m = machine();

    let out = m.flash_in(&m.workspace, "none", &["on"]);
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(
        text.contains("not set up") || text.contains("without setup"),
        "a non-interactive caller must see the setup warning: {text}"
    );
    assert!(!m.home.join("SETUP").is_file(), "{text}");
    assert!(!m.home.join("bin/git").exists(), "{text}");
    assert!(m.vault_root().is_dir(), "{text}");
    assert!(text.contains("baseline saved"), "{text}");
}

#[test]
fn on_when_setup_is_complete_does_not_prompt_or_run_setup() {
    let m = machine();
    fs::write(m.home.join("SETUP"), b"flash setup ran here\n").expect("write setup marker");

    let out = m.flash_in(&m.workspace, "y\n", &["on"]);
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(!text.contains("setup complete"), "{text}");
    assert!(!text.contains("without setup"), "{text}");
    assert!(
        !m.home.join("bin/git").exists(),
        "setup must not run when it was already done: {text}"
    );
    assert!(m.vault_root().is_dir(), "{text}");
    assert!(text.contains("baseline saved"), "{text}");
}

#[test]
fn on_when_setup_fails_does_not_save_a_baseline() {
    let m = machine();
    let fakebin = m.temp.path().join("fakebin");
    fake_service_managers(&fakebin, 1);

    let out = m.flash_in_with(&m.workspace, "y\n", &["on"], |command| {
        command
            .env("FLASH_HOME", &m.home)
            .env("PATH", format!("{}:/usr/bin:/bin", fakebin.display()));
    });
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(text.contains("setup failed"), "{text}");
    assert!(!text.contains("baseline saved"), "{text}");
    assert!(
        m.snapshots().is_empty(),
        "a failed setup must not leave a baseline: {text}"
    );
}

#[test]
fn on_running_setup_does_not_offer_post_setup_steps() {
    let m = machine();
    let fakebin = m.temp.path().join("fakebin");
    fake_service_managers(&fakebin, 0);
    let marker = m.temp.path().join("shell-started");
    let shell = m.temp.path().join("shellbin/zsh");
    write_executable(
        &shell,
        &format!(
            "#!/bin/sh\nprintf 'started\\n' > '{}'\nexit 0\n",
            marker.display()
        ),
    );
    let answers = m.temp.path().join("answers");
    fs::write(&answers, "y\ny\n").expect("write answers");

    let out = m.flash_in_with(&m.workspace, "y\n", &["on"], |command| {
        command
            .env("FLASH_HOME", &m.home)
            .env("PATH", format!("{}:/usr/bin:/bin", fakebin.display()))
            .env("FLASH_TEST_UI_TTY", "1")
            .env("FLASH_TEST_TTY", &answers)
            .env("SHELL", &shell)
            .env("NO_COLOR", "1");
    });
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(m.home.join("SETUP").is_file(), "{text}");
    assert!(m.vault_root().is_dir(), "{text}");
    assert!(
        !marker.exists(),
        "flash on must not offer or start a new shell after its setup: {text}"
    );
}
