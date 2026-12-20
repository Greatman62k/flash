#![forbid(unsafe_code)]

//! `flash status` warns when the repository's HEAD reflog shows a file-changing
//! Git operation with no Guard checkpoint before it. The warning is a
//! heuristic, but it must never be silent for an unguarded reset, checkout or
//! rebase, and it must not fire for a command the wrapper checkpointed.

mod common;

use std::fs;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{Machine, assert_success, git, machine, stdout};
use flash_engine::watch::WatcherStatus;
use flash_engine::{SnapshotKind, Vault, checkpoint};

fn now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_millis(),
    )
    .expect("millis fit u64")
}

/// A watcher that looks healthy, so `flash status` reaches "protected".
fn ready_watcher(m: &Machine) {
    fs::create_dir_all(m.home.join("bin")).expect("create wrapper directory");
    let wrapper = m.home.join("bin/git");
    let _ = fs::remove_file(&wrapper);
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_flash"), wrapper).expect("install wrapper");
    let now = now_ms();
    let status = WatcherStatus {
        pid: 1,
        updated_ms: now,
        last_check_ms: now,
        last_capture_ms: Some(now),
        last_reconcile_ms: Some(now),
        last_reconcile_started_ms: Some(now),
        ..WatcherStatus::default()
    };
    status.write(&m.vault_root()).expect("write watcher status");
}

fn baseline(m: &Machine) {
    let vault = Vault::open(&m.vault_root()).expect("open vault");
    checkpoint(&vault, &m.workspace, SnapshotKind::Baseline, None).expect("baseline");
    // Reflog timestamps have whole-second precision. Sleep past the second so
    // the commands below are unambiguously after the first snapshot.
    std::thread::sleep(Duration::from_millis(1_100));
}

fn add_second_commit(m: &Machine) {
    fs::write(m.path("tracked.txt"), b"second").expect("write tracked");
    git(&m.workspace, &["commit", "-am", "second"]);
}

fn status_text(m: &Machine) -> String {
    let output = m.flash("none", &["status"]);
    stdout(&output)
}

fn status_json(m: &Machine) -> serde_json::Value {
    let output = m.flash("none", &["status", "--json"]);
    serde_json::from_slice(&output.stdout).expect("status --json is one JSON object")
}

#[test]
fn guarded_reset_hard_does_not_warn() {
    let m = machine();
    ready_watcher(&m);
    baseline(&m);
    add_second_commit(&m);

    let reset = m.guard(&["reset", "--hard", "HEAD~1"]);
    assert_success(&reset);
    assert_eq!(m.read("tracked.txt"), "tracked");

    let text = status_text(&m);
    assert!(text.contains("flash: protected"), "{text}");
    assert!(
        !text.contains("warning:"),
        "a guarded reset must not warn: {text}"
    );
    let value = status_json(&m);
    assert_eq!(
        value["warnings"],
        serde_json::json!([]),
        "a guarded reset must not add a warning: {value}"
    );
}

#[test]
fn unguarded_reset_hard_warns_after_the_protected_line() {
    let m = machine();
    ready_watcher(&m);
    baseline(&m);
    add_second_commit(&m);

    // Real Git, not the wrapper: the reset leaves a reflog entry with no
    // Guard snapshot before it.
    git(&m.workspace, &["reset", "--hard", "HEAD~1"]);
    assert_eq!(m.read("tracked.txt"), "tracked");

    let text = status_text(&m);
    let headline = text.find("flash: protected").expect(&text);
    let warning = text
        .find("warning:")
        .unwrap_or_else(|| panic!("an unguarded reset must warn: {text}"));
    assert!(
        headline < warning,
        "the warning must follow the headline: {text}"
    );
    assert!(
        text[warning..].contains("reset"),
        "the warning must name the operation: {text}"
    );
    assert!(
        text[warning..].contains("no Flash guard checkpoint"),
        "the warning must say what was missing: {text}"
    );

    let value = status_json(&m);
    let warnings = value["warnings"].as_array().expect("warnings array");
    assert!(
        warnings
            .iter()
            .any(|w| w.as_str().is_some_and(|w| w.contains("reset"))),
        "JSON warnings must include the unguarded reset: {value}"
    );
}

#[test]
fn a_repository_with_no_git_activity_does_not_warn() {
    let m = machine();
    ready_watcher(&m);
    baseline(&m);

    let text = status_text(&m);
    assert!(text.contains("flash: protected"), "{text}");
    assert!(
        !text.contains("warning:"),
        "an untouched repository must not warn: {text}"
    );
    let value = status_json(&m);
    assert_eq!(value["warnings"], serde_json::json!([]), "{value}");
}

#[test]
fn guarded_checkout_does_not_warn() {
    let m = machine();
    ready_watcher(&m);
    baseline(&m);

    let checkout = m.guard(&["checkout", "-b", "other"]);
    assert_success(&checkout);

    let text = status_text(&m);
    assert!(text.contains("flash: protected"), "{text}");
    assert!(
        !text.contains("warning:"),
        "a guarded checkout must not warn: {text}"
    );
}

#[test]
fn unguarded_checkout_warns() {
    let m = machine();
    ready_watcher(&m);
    baseline(&m);

    git(&m.workspace, &["checkout", "-b", "other"]);

    let text = status_text(&m);
    assert!(text.contains("flash: protected"), "{text}");
    assert!(text.contains("warning:"), "{text}");
    assert!(text.contains("checkout"), "{text}");
}

#[test]
fn a_guarded_reset_does_not_hide_a_later_unguarded_reset() {
    let m = machine();
    ready_watcher(&m);
    baseline(&m);
    add_second_commit(&m);

    assert_success(&m.guard(&["reset", "--hard", "HEAD~1"]));
    fs::write(m.path("tracked.txt"), b"third").expect("write tracked");
    git(&m.workspace, &["commit", "-am", "third"]);
    git(&m.workspace, &["reset", "--hard", "HEAD~1"]);

    let text = status_text(&m);
    assert!(text.contains("flash: protected"), "{text}");
    assert!(
        text.contains("warning:"),
        "the second, unguarded reset must still warn: {text}"
    );
    assert!(text.contains("reset"), "{text}");
}

#[test]
fn an_unrelated_guarded_config_does_not_hide_an_unguarded_reset() {
    let m = machine();
    ready_watcher(&m);
    baseline(&m);
    add_second_commit(&m);

    // A guarded `git config` leaves a Guard snapshot in the vault. Its label
    // starts with "git config", not with the reset that follows.
    assert_success(&m.guard(&["config", "user.name", "Someone"]));
    git(&m.workspace, &["reset", "--hard", "HEAD~1"]);

    let text = status_text(&m);
    assert!(text.contains("flash: protected"), "{text}");
    assert!(
        text.contains("warning:"),
        "an unrelated guarded command must not hide the unguarded reset: {text}"
    );
    assert!(text.contains("reset"), "{text}");
}
