#![forbid(unsafe_code)]

//! Inline terminal UI for `flash setup` and `flash on`: a running header, a
//! running line before every step, and a completed line after it. Piped output
//! stays plain.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::{machine, new_repo, stderr, stdout};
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

struct SetupFixture {
    temp: TempDir,
    user_home: PathBuf,
    flash_home: PathBuf,
    trust_dir: PathBuf,
    fakebin: PathBuf,
}

fn fixture() -> SetupFixture {
    let temp = tempdir().expect("temp dir");
    let user_home = temp.path().join("home");
    let flash_home = temp.path().join("flash-home");
    let trust_dir = temp.path().join("trust");
    fs::create_dir_all(&user_home).expect("create home");
    fs::create_dir_all(&flash_home).expect("create flash home");
    fs::create_dir_all(&trust_dir).expect("create trust dir");
    let fakebin = temp.path().join("fakebin");
    fake_service_managers(&fakebin);
    SetupFixture {
        temp,
        user_home,
        flash_home,
        trust_dir,
        fakebin,
    }
}

fn run_setup_with(
    fixture: &SetupFixture,
    cwd: &Path,
    interactive: bool,
    answers: Option<&str>,
    shell: Option<&Path>,
) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
    command
        .current_dir(cwd)
        .env_clear()
        .env("HOME", &fixture.user_home)
        .env(
            "PATH",
            format!("{}:/usr/bin:/bin", fixture.fakebin.display()),
        )
        .env("FLASH_HOME", &fixture.flash_home)
        .env("FLASH_TRUST_DIR", &fixture.trust_dir)
        .env("NO_COLOR", "1")
        .args(["setup"]);
    if interactive {
        command.env("FLASH_TEST_UI_TTY", "1");
    }
    if let Some(answers) = answers {
        let path = fixture.temp.path().join("answers");
        fs::write(&path, answers).expect("write answers");
        command.env("FLASH_TEST_TTY", &path);
    } else {
        command.env("FLASH_TEST_TTY", "none");
    }
    if let Some(shell) = shell {
        command.env("SHELL", shell);
    } else {
        command.env_remove("SHELL");
    }
    command.output().expect("run setup")
}

fn run_setup(interactive: bool) -> (Output, TempDir) {
    let fixture = fixture();
    let output = run_setup_with(&fixture, &fixture.user_home, interactive, None, None);
    (output, fixture.temp)
}

fn fake_login_shell(dir: &Path, marker: &Path) -> PathBuf {
    let shell = dir.join("zsh");
    write_executable(
        &shell,
        &format!(
            "#!/bin/sh\nprintf 'started\\n' > '{}'\nexit 0\n",
            marker.display()
        ),
    );
    shell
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
fn setup_shows_agent_detection_and_per_agent_install_steps() {
    let fixture = fixture();
    fs::create_dir_all(fixture.user_home.join(".claude")).expect("create claude dir");
    fs::create_dir_all(fixture.user_home.join(".codex")).expect("create codex dir");
    let out = run_setup_with(&fixture, &fixture.user_home, true, None, None);
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(text.contains("… Detecting coding agents"), "{text}");
    assert!(text.contains("✓ Detecting coding agents"), "{text}");
    assert!(
        text.contains("agent hooks: Claude Code, Codex CLI"),
        "{text}"
    );
    for name in ["Claude Code", "Codex CLI"] {
        assert!(
            text.contains(&format!("… Installing agent hook: {name}")),
            "missing running install line for {name:?} in:\n{text}"
        );
        assert!(
            text.contains(&format!("✓ Installing agent hook: {name}")),
            "missing done install line for {name:?} in:\n{text}"
        );
    }
}

#[test]
fn setup_reports_when_no_coding_agents_are_detected() {
    let (out, _temp) = run_setup(true);
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(text.contains("… Detecting coding agents"), "{text}");
    assert!(text.contains("✓ Detecting coding agents"), "{text}");
    assert!(text.contains("agent hooks: none detected"), "{text}");
    assert!(!text.contains("Installing agent hook:"), "{text}");
}

#[test]
fn setup_prints_where_flash_keeps_its_data() {
    let fixture = fixture();
    let out = run_setup_with(&fixture, &fixture.user_home, true, None, None);
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(
        text.contains(&format!("flash home: {}", fixture.flash_home.display())),
        "setup must tell the user where Flash keeps data:\n{text}"
    );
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

#[test]
fn setup_in_a_project_can_run_flash_on_and_start_a_new_shell() {
    let fixture = fixture();
    let repo = fixture.temp.path().join("repo");
    new_repo(&repo);
    let marker = fixture.temp.path().join("shell-started");
    let shell = fake_login_shell(&fixture.temp.path().join("shellbin"), &marker);

    let out = run_setup_with(&fixture, &repo, true, Some("y\ny\n"), Some(&shell));
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(text.contains("Loading your project"), "{text}");
    assert!(text.contains("baseline saved"), "{text}");
    assert!(
        fixture.flash_home.join("projects").is_dir(),
        "answering yes to flash on must create a vault: {text}"
    );
    assert!(
        marker.is_file(),
        "answering yes to the new shell must start it: {text}"
    );
}

#[test]
fn setup_in_a_project_can_decline_the_new_shell_after_running_flash_on() {
    let fixture = fixture();
    let repo = fixture.temp.path().join("repo");
    new_repo(&repo);
    let marker = fixture.temp.path().join("shell-started");
    let shell = fake_login_shell(&fixture.temp.path().join("shellbin"), &marker);

    let out = run_setup_with(&fixture, &repo, true, Some("y\nn\n"), Some(&shell));
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(text.contains("Loading your project"), "{text}");
    assert!(fixture.flash_home.join("projects").is_dir(), "{text}");
    assert!(
        !marker.exists(),
        "declining the new shell must not start one"
    );
    assert!(text.contains("exec $SHELL -l"), "{text}");
}

#[test]
fn setup_outside_a_project_does_not_ask_to_run_flash_on() {
    let fixture = fixture();
    let marker = fixture.temp.path().join("shell-started");
    let shell = fake_login_shell(&fixture.temp.path().join("shellbin"), &marker);

    // Only one answer: if setup wrongly asked about a project first, the shell
    // prompt would receive an empty answer and would not start.
    let out = run_setup_with(
        &fixture,
        &fixture.user_home,
        true,
        Some("y\n"),
        Some(&shell),
    );
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(!text.contains("Loading your project"), "{text}");
    assert!(
        marker.is_file(),
        "the only answer must go to the new-shell prompt: {text}"
    );
}
