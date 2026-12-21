#![forbid(unsafe_code)]

//! `flash uninstall --binary` and the inline uninstall UI. Every test points
//! `FLASH_TEST_EXE` at a throwaway file in the temporary home, so the real
//! test binary is never removed.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use common::{machine, stderr, stdout};

const REAL_BINARY: &str = env!("CARGO_BIN_EXE_flash");

fn write_executable(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, contents).expect("write executable");
    let mut permissions = fs::metadata(path).expect("metadata").permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).expect("chmod");
}

fn assert_real_binary_intact() {
    assert!(
        Path::new(REAL_BINARY).is_file(),
        "the real test binary was touched"
    );
}

fn cargo_metadata(cargo_home: &Path) {
    fs::create_dir_all(cargo_home).expect("create cargo home");
    fs::write(
        cargo_home.join(".crates2.json"),
        r#"{"installs":{"flash-cli 0.1.0 (git+https://github.com/Greatman62k/flash.git#abc)":{"version_req":null,"bins":["flash"],"features":[],"all_features":false,"no_default_features":false,"profile":"release","target":"x86_64-unknown-linux-gnu","rustc":""}}}"#,
    )
    .expect("write cargo metadata");
}

fn fake_cargo(bin_dir: &Path, log: &Path, exit_code: i32, message: &str) -> PathBuf {
    let cargo = bin_dir.join("cargo");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nprintf 'CARGO_HOME=%s\\n' \"$CARGO_HOME\" >> '{}'\nif [ {} -ne 0 ]; then\n  printf '%s\\n' '{}' >&2\n  exit {}\nfi\nrm -f \"$CARGO_HOME/bin/flash\"\nexit 0\n",
        log.display(),
        log.display(),
        exit_code,
        message,
        exit_code
    );
    write_executable(&cargo, &script);
    cargo
}

fn path_with(bin_dir: &Path) -> String {
    format!("{}:/usr/bin:/bin", bin_dir.display())
}

#[test]
fn binary_removes_cargo_installed_flash_via_cargo_uninstall() {
    let m = machine();
    let cargo_home = m.temp.path().join("cargo-home");
    cargo_metadata(&cargo_home);
    let fake_flash = cargo_home.join("bin/flash");
    write_executable(&fake_flash, "#!/bin/sh\nexit 0\n");
    let fake_bin = m.temp.path().join("fake-bin");
    let log = m.temp.path().join("cargo.log");
    fake_cargo(&fake_bin, &log, 0, "");

    let out = m.flash_in_with(&m.workspace, "y\n", &["uninstall", "--binary"], |command| {
        command
            .env("FLASH_TEST_EXE", &fake_flash)
            .env("PATH", path_with(&fake_bin));
    });
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(text.contains("uninstalled"), "{text}");
    assert!(!text.contains("Flash is still installed."), "{text}");
    assert!(!fake_flash.exists(), "cargo-managed binary must be gone");
    let log_text = fs::read_to_string(&log).expect("read cargo log");
    assert!(log_text.contains("uninstall flash-cli"), "{log_text}");
    let cargo_home = fs::canonicalize(&cargo_home).expect("canonical cargo home");
    assert!(
        log_text.contains(&format!("CARGO_HOME={}", cargo_home.display())),
        "{log_text}"
    );
    assert_real_binary_intact();
}

#[test]
fn binary_removes_a_user_owned_executable_without_cargo() {
    let m = machine();
    let fake_flash = m.temp.path().join("user-bin/flash");
    write_executable(&fake_flash, "#!/bin/sh\nexit 0\n");

    let out = m.flash_in_with(&m.workspace, "y\n", &["uninstall", "--binary"], |command| {
        command.env("FLASH_TEST_EXE", &fake_flash);
    });
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(text.contains("uninstalled"), "{text}");
    assert!(text.contains("removed Flash binary"), "{text}");
    assert!(!fake_flash.exists(), "user-owned binary must be gone");
    assert_real_binary_intact();
}

#[test]
fn binary_uninstall_tells_how_to_delete_kept_snapshots_without_flash() {
    let m = machine();
    let fake_flash = m.temp.path().join("user-bin/flash");
    write_executable(&fake_flash, "#!/bin/sh\nexit 0\n");

    let out = m.flash_in_with(&m.workspace, "y\n", &["uninstall", "--binary"], |command| {
        command.env("FLASH_TEST_EXE", &fake_flash);
    });
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(text.contains("snapshots kept in"), "{text}");
    assert!(text.contains("rm -rf"), "{text}");
    assert!(text.contains(&m.home.display().to_string()), "{text}");
    assert!(
        !text.contains("run `flash uninstall --purge`"),
        "after removing the binary, Flash must not tell the user to run a flash command: {text}"
    );
    assert_real_binary_intact();
}

#[test]
fn binary_refuses_a_system_path_and_does_not_claim_uninstalled() {
    let m = machine();
    let system_binary = Path::new("/usr/local/bin/flash");
    let existed_before = system_binary.exists();

    let out = m.flash_in_with(&m.workspace, "y\n", &["uninstall", "--binary"], |command| {
        command.env("FLASH_TEST_EXE", system_binary);
    });
    assert!(!out.status.success());
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(!text.contains("uninstalled"), "{text}");
    assert!(text.contains("system-owned path"), "{text}");
    assert!(text.contains("rm /usr/local/bin/flash"), "{text}");
    assert_eq!(
        system_binary.exists(),
        existed_before,
        "a system path must never be touched"
    );
    assert_real_binary_intact();
}

#[test]
fn binary_reports_cargo_failure_and_keeps_the_binary() {
    let m = machine();
    let cargo_home = m.temp.path().join("cargo-home");
    cargo_metadata(&cargo_home);
    let fake_flash = cargo_home.join("bin/flash");
    write_executable(&fake_flash, "#!/bin/sh\nexit 0\n");
    let fake_bin = m.temp.path().join("fake-bin");
    let log = m.temp.path().join("cargo.log");
    fake_cargo(&fake_bin, &log, 1, "simulated cargo failure");

    let out = m.flash_in_with(&m.workspace, "y\n", &["uninstall", "--binary"], |command| {
        command
            .env("FLASH_TEST_EXE", &fake_flash)
            .env("PATH", path_with(&fake_bin));
    });
    assert!(!out.status.success());
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(!text.contains("uninstalled"), "{text}");
    assert!(text.contains("simulated cargo failure"), "{text}");
    assert!(
        text.contains("run `cargo uninstall flash-cli` yourself"),
        "{text}"
    );
    assert!(
        fake_flash.exists(),
        "failed cargo uninstall must keep the binary"
    );
    assert_real_binary_intact();
}

#[test]
fn binary_reports_missing_cargo_and_keeps_the_binary() {
    let m = machine();
    let cargo_home = m.temp.path().join("cargo-home");
    cargo_metadata(&cargo_home);
    let fake_flash = cargo_home.join("bin/flash");
    write_executable(&fake_flash, "#!/bin/sh\nexit 0\n");
    let empty_bin = m.temp.path().join("empty-bin");
    fs::create_dir_all(&empty_bin).expect("create empty bin");

    let out = m.flash_in_with(&m.workspace, "y\n", &["uninstall", "--binary"], |command| {
        command
            .env("FLASH_TEST_EXE", &fake_flash)
            .env("PATH", empty_bin.as_os_str());
    });
    assert!(!out.status.success());
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(!text.contains("uninstalled"), "{text}");
    assert!(text.contains("cargo"), "{text}");
    assert!(text.contains("not found"), "{text}");
    assert!(
        text.contains("run `cargo uninstall flash-cli` yourself"),
        "{text}"
    );
    assert!(fake_flash.exists());
    assert_real_binary_intact();
}

#[test]
fn uninstall_without_binary_finishes_with_the_still_installed_message() {
    let m = machine();
    let fake_flash = m.temp.path().join("user-bin/flash");
    write_executable(&fake_flash, "#!/bin/sh\nexit 0\n");

    let out = m.flash_in_with(&m.workspace, "y\n", &["uninstall"], |command| {
        command.env("FLASH_TEST_EXE", &fake_flash);
    });
    assert!(out.status.success());
    let text = format!("{}{}", stdout(&out), stderr(&out));
    assert!(!text.contains("uninstalled"), "{text}");
    assert!(
        text.contains(
            "Flash is still installed. Run `flash uninstall --binary` or `cargo uninstall flash-cli` to remove the program."
        ),
        "{text}"
    );
    assert!(
        fake_flash.exists(),
        "uninstall without --binary must not touch the binary"
    );
    assert_real_binary_intact();
}

#[test]
fn uninstall_inline_ui_shows_the_steps() {
    let m = machine();
    let fake_flash = m.temp.path().join("user-bin/flash");
    write_executable(&fake_flash, "#!/bin/sh\nexit 0\n");

    let out = m.flash_in_with(
        &m.workspace,
        "y\n",
        &["uninstall", "--purge", "--binary"],
        |command| {
            command
                .env("FLASH_TEST_EXE", &fake_flash)
                .env("FLASH_TEST_UI_TTY", "1")
                .env("NO_COLOR", "1");
        },
    );
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    for line in [
        "… Uninstalling Flash, please wait",
        "… Checking what to remove",
        "✓ Checking what to remove",
        "… Removing background service",
        "✓ Removing background service",
        "… Removing shell hooks",
        "✓ Removing shell hooks",
        "… Removing Git wrapper and run shims",
        "✓ Removing Git wrapper and run shims",
        "… Removing Flash home registration",
        "✓ Removing Flash home registration",
        "… Deleting Flash snapshots and history",
        "✓ Deleting Flash snapshots and history",
        "… Removing Flash binary",
        "✓ Removing Flash binary",
    ] {
        assert!(text.contains(line), "missing {line:?} in:\n{text}");
    }
    assert!(
        text.contains("flash: uninstalled and purged data from"),
        "{text}"
    );
    assert!(!text.contains("rm -rf"), "{text}");
    assert!(!fake_flash.exists());
    assert_real_binary_intact();
}

#[test]
fn binary_uninstall_requires_a_terminal_before_touching_the_binary() {
    let m = machine();
    let fake_flash = m.temp.path().join("user-bin/flash");
    write_executable(&fake_flash, "#!/bin/sh\nexit 0\n");

    for args in [
        &["uninstall", "--binary"][..],
        &["uninstall", "--purge", "--yes", "--binary"][..],
    ] {
        let out = m.flash_in_with(&m.workspace, "none", args, |command| {
            command.env("FLASH_TEST_EXE", &fake_flash);
        });
        assert!(!out.status.success(), "{args:?}");
        let text = format!("{}{}", stdout(&out), stderr(&out));
        assert!(text.contains("needs a person at a terminal"), "{text}");
        assert!(!text.contains("uninstalled"), "{text}");
        assert!(
            fake_flash.exists(),
            "{args:?} removed the binary without a terminal"
        );
    }
    assert_real_binary_intact();
}
