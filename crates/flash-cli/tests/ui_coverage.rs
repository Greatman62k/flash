#![forbid(unsafe_code)]

//! Inline UI coverage for commands that perform multi-step work:
//! `checkpoint`, `restore`, `undo` and `doctor`.

mod common;

use std::fs;

use common::{machine, stderr, stdout};

fn ui_env(command: &mut std::process::Command, home: &std::path::Path) {
    command
        .env("FLASH_HOME", home)
        .env("FLASH_TEST_UI_TTY", "1")
        .env("NO_COLOR", "1");
}

#[test]
fn checkpoint_shows_a_running_line_and_a_done_line() {
    let m = machine();
    let out = m.flash_in_with(&m.workspace, "none", &["checkpoint"], |command| {
        ui_env(command, &m.home);
    });
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(
        text.contains("… Saving checkpoint"),
        "missing running line in:\n{text}"
    );
    assert!(
        text.contains("✓ Saving checkpoint"),
        "missing done line in:\n{text}"
    );
}

#[test]
fn restore_into_a_directory_shows_a_running_line_and_a_done_line() {
    let m = machine();
    let checkpoint = m.flash_in(&m.workspace, "none", &["checkpoint"]);
    assert!(
        checkpoint.status.success(),
        "stdout={} stderr={}",
        stdout(&checkpoint),
        stderr(&checkpoint)
    );
    let id = m.snapshots()[0].id.to_hex();
    let target = m.temp.path().join("restored");

    let out = m.flash_in_with(
        &m.workspace,
        "none",
        &["restore", &id, "--to", target.to_str().expect("utf-8 path")],
        |command| {
            ui_env(command, &m.home);
        },
    );
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(
        text.contains("… Restoring snapshot"),
        "missing running line in:\n{text}"
    );
    assert!(
        text.contains("✓ Restoring snapshot"),
        "missing done line in:\n{text}"
    );
}

#[test]
fn restore_in_place_shows_a_running_line_and_a_done_line() {
    let m = machine();
    let checkpoint = m.flash_in(&m.workspace, "none", &["checkpoint"]);
    assert!(
        checkpoint.status.success(),
        "stdout={} stderr={}",
        stdout(&checkpoint),
        stderr(&checkpoint)
    );
    let id = m.snapshots()[0].id.to_hex();
    fs::write(m.workspace.join("tracked.txt"), b"changed").expect("change tracked file");

    let out = m.flash_in_with(
        &m.workspace,
        "none",
        &["restore", &id, "--yes"],
        |command| {
            ui_env(command, &m.home);
        },
    );
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(
        text.contains("… Restoring snapshot"),
        "missing running line in:\n{text}"
    );
    assert!(
        text.contains("✓ Restoring snapshot"),
        "missing done line in:\n{text}"
    );
    assert_eq!(m.read("tracked.txt"), "tracked");
}

#[test]
fn undo_shows_a_running_line_and_a_done_line() {
    let m = machine();
    let guard = m.guard(&["reset", "--hard"]);
    assert!(
        guard.status.success(),
        "stdout={} stderr={}",
        stdout(&guard),
        stderr(&guard)
    );

    let out = m.flash_in_with(&m.workspace, "none", &["undo", "--yes"], |command| {
        ui_env(command, &m.home);
    });
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        stdout(&out),
        stderr(&out)
    );
    let text = stdout(&out);
    assert!(
        text.contains("… Restoring guard snapshot"),
        "missing running line in:\n{text}"
    );
    assert!(
        text.contains("✓ Restoring guard snapshot"),
        "missing done line in:\n{text}"
    );
}

#[test]
fn doctor_shows_a_waiting_header_and_check_rows() {
    let m = machine();
    fs::write(m.home.join("SETUP"), b"flash setup ran here\n").expect("write setup marker");

    let out = m.flash_in_with(&m.workspace, "none", &["doctor"], |command| {
        ui_env(command, &m.home);
    });
    let text = stdout(&out);
    assert!(
        text.contains("… Checking Flash protection, please wait"),
        "missing doctor waiting header in:\n{text}"
    );
    assert!(
        text.contains("Git wrapper"),
        "missing check row in:\n{text}"
    );
}

#[test]
fn doctor_json_has_no_inline_ui_lines_or_escapes() {
    let m = machine();
    fs::write(m.home.join("SETUP"), b"flash setup ran here\n").expect("write setup marker");

    let out = m.flash_in_with(&m.workspace, "none", &["doctor", "--json"], |command| {
        ui_env(command, &m.home);
    });
    let text = stdout(&out);
    let value: serde_json::Value =
        serde_json::from_str(&text).expect("doctor --json must print one JSON object");
    assert!(value.get("checks").is_some(), "{text}");
    assert!(!text.contains("… "), "{text}");
    assert!(!text.contains("✓ "), "{text}");
    assert!(!text.contains('\x1b'), "{text:?}");
}
