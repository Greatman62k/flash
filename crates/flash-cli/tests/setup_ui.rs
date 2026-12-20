#![forbid(unsafe_code)]

//! Inline terminal UI for `flash setup` and `flash on`: a running header, a
//! running line before every step, and a completed line after it. Piped output
//! stays plain.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

use common::{machine, stderr, stdout};
use tempfile::{TempDir, tempdir};

fn write_executable(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, contents).expect("write executable");
    let mut permissions = fs::metadata(path).expect("metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("chmod");
}

fn fake_service_managers(bin: &Path) {
    let script = "#!/bin/sh\nexit 0\n";
    write_executable(&bin.join("systemctl"), script);
    write_executable(&bin.join("launchctl"), script);
}

fn run_setup(interactive: bool) -> (Output, TempDir) {
    let temp = tempdir().expect("temp dir");
    let user_home = temp.path().join("home");
    let flash_home = temp.path().join("flash-home");
    let trust_dir = temp.path().join("trust");
    fs::create_dir_all(&user_home).expect("create home");
    fs::create_dir_all(&flash_home).expect("create flash home");
    fs::create_dir_all(&trust_dir).expect("create trust dir");
    let fakebin = temp.path().join("fakebin");
    fake_service_managers(&fakebin);

    let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
    command
        .current_dir(&user_home)
        .env_clear()
        .env("HOME", &user_home)
        .env("PATH", format!("{}:/usr/bin:/bin", fakebin.display()))
        .env("FLASH_HOME", &flash_home)
        .env("FLASH_TRUST_DIR", &trust_dir)
        .env("NO_COLOR", "1")
        .args(["setup"]);
    if interactive {
        command.env("FLASH_TEST_UI_TTY", "1");
    }
    let output = command.output().expect("run setup");
    (output, temp)
}

const SETUP_STEPS: &[&str] = &[
    "Checking Flash home",
    "Checking Git",
    "Finding Flash binary",
    "Reading home directory",
    "Installing Git wrapper",
    "Writing shell environment",
    "Updating shell hooks",
    "Installing run shims",
    "Registering Flash home",
    "Installing background service",
];

#[test]
fn setup_inline_ui_shows_a_waiting_header_and_running_and_done_lines() {
    let (out, _temp) = run_setup(true);
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(
        text.contains("… Setting up Flash, please wait"),
        "missing waiting header in:\n{text}"
    );
    for label in SETUP_STEPS {
        assert!(
            text.contains(&format!("… {label}")),
            "missing running line for {label:?} in:\n{text}"
        );
        assert!(
            text.contains(&format!("✓ {label}")),
            "missing done line for {label:?} in:\n{text}"
        );
    }
    assert!(text.contains("flash: setup complete"), "{text}");
}

#[test]
fn setup_piped_output_stays_plain_without_step_lines_or_escapes() {
    let (out, _temp) = run_setup(false);
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(text.contains("flash: setup complete"), "{text}");
    assert!(
        !text.contains("… ") && !text.contains("✓ "),
        "piped setup output must not contain inline step lines:\n{text}"
    );
    assert!(
        !text.contains('\x1b'),
        "piped setup output must not contain ANSI escapes:\n{text:?}"
    );
}

#[test]
fn on_inline_ui_shows_a_project_loading_header_and_step_lines() {
    let m = machine();
    fs::write(m.home.join("SETUP"), b"flash setup ran here\n").expect("write setup marker");

    let out = m.flash_in_with(&m.workspace, "none", &["on"], |command| {
        command
            .env("FLASH_HOME", &m.home)
            .env("FLASH_TEST_UI_TTY", "1")
            .env("NO_COLOR", "1");
    });
    let text = stdout(&out);
    assert!(
        text.contains("… Loading your project, please wait"),
        "missing project loading header in:\n{text}"
    );
    for label in ["Saving baseline snapshot", "Enrolling project"] {
        assert!(
            text.contains(&format!("… {label}")),
            "missing running line for {label:?} in:\n{text}"
        );
        assert!(
            text.contains(&format!("✓ {label}")),
            "missing done line for {label:?} in:\n{text}"
        );
    }
}

#[test]
fn choosing_setup_from_on_shows_both_setup_and_project_loading_headers() {
    let m = machine();
    let fakebin = m.temp.path().join("fakebin");
    fake_service_managers(&fakebin);

    let out = m.flash_in_with(&m.workspace, "y\n", &["on"], |command| {
        command
            .env("FLASH_HOME", &m.home)
            .env("PATH", format!("{}:/usr/bin:/bin", fakebin.display()))
            .env("FLASH_TEST_UI_TTY", "1")
            .env("NO_COLOR", "1");
    });
    let text = stdout(&out);
    assert!(
        text.contains("… Setting up Flash, please wait"),
        "missing setup header in:\n{text}"
    );
    assert!(
        text.contains("… Loading your project, please wait"),
        "missing project loading header in:\n{text}"
    );
    assert!(text.contains("✓ Installing background service"), "{text}");
    assert!(text.contains("✓ Saving baseline snapshot"), "{text}");
}

#[test]
fn setup_next_hint_explains_reloading_the_current_shell() {
    let (out, _temp) = run_setup(true);
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(
        text.contains("reload this shell with `exec $SHELL -l`"),
        "setup must explain how to reload in place:\n{text}"
    );
    assert!(
        text.contains("open a new terminal"),
        "setup must offer opening a new terminal too:\n{text}"
    );
}
