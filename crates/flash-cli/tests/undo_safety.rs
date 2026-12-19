#![forbid(unsafe_code)]

//! `flash undo` says which guarded command it is reversing and how old that
//! snapshot is, and refuses (without `--force`) to restore a snapshot taken
//! before a period when protection was switched off: guarded commands run in
//! that period took no snapshot, so the restore would also throw away
//! whatever was done meanwhile.

mod common;

use std::fs;

use common::{Machine, assert_success, machine, stderr, stdout};
use flash_cli::time::format_utc_ms;
use flash_engine::{HistoryEntry, SnapshotKind};

fn guard_snapshot(m: &Machine, label: &str) -> HistoryEntry {
    m.snapshots()
        .into_iter()
        .find(|entry| {
            entry.snapshot.kind == SnapshotKind::Guard
                && entry.snapshot.label.as_deref() == Some(label)
        })
        .unwrap_or_else(|| panic!("no guard snapshot labelled {label:?}"))
}

fn boundaries(m: &Machine) -> Vec<HistoryEntry> {
    m.snapshots()
        .into_iter()
        .filter(|entry| entry.snapshot.label.as_deref() == Some("on (after off)"))
        .collect()
}

/// An agent made a branch while `doc.txt` held `v1`, then `doc.txt` changed.
fn after_a_harmless_command() -> Machine {
    let m = machine();
    m.write("doc.txt", "v1");
    assert_success(&m.guard(&["branch", "harmless"]));
    m.write("doc.txt", "v2");
    m
}

/// Protection switched off, work done and a guarded command run unprotected,
/// then switched on again.
fn off_edit_on(m: &Machine) {
    assert_success(&m.flash("y\n", &["off"]));
    m.write("doc.txt", "v2");
    m.write("newfile.txt", "new");
    assert_success(&m.guard(&["branch", "while-off"]));
    // No daemon runs here, so `on` exits 1 once the baseline and boundary are saved.
    m.flash("none", &["on"]);
    assert!(!m.vault_root().join("DISABLED").exists());
}

#[test]
fn undo_says_what_it_reverses_and_how_old_it_is_before_it_restores() {
    let m = after_a_harmless_command();
    let snapshot = guard_snapshot(&m, "guard: git branch harmless");
    let output = m.flash("none", &["undo", "--yes"]);
    assert_success(&output);
    let text = stdout(&output);
    let named = text
        .find("guard: git branch harmless")
        .unwrap_or_else(|| panic!("the command is named: {text}"));
    assert!(
        text.contains(&format_utc_ms(snapshot.snapshot.time_ms)),
        "the UTC time is shown: {text}"
    );
    assert!(text.contains(" ago"), "the age is shown: {text}");
    let restored = text.find("flash: restored").expect("restored line");
    assert!(named < restored, "named before the restore: {text}");
    assert_eq!(m.read("doc.txt"), "v1");
}

#[test]
fn undo_names_the_snapshot_even_when_there_is_nothing_to_undo() {
    let m = after_a_harmless_command();
    assert_success(&m.flash("none", &["undo", "--yes"]));
    let output = m.flash("none", &["undo", "--yes"]);
    assert_success(&output);
    let text = stdout(&output);
    assert!(text.contains("nothing to undo"), "{text}");
    assert!(text.contains("guard: git branch harmless"), "{text}");
}

#[test]
fn undo_json_carries_the_snapshot_label_and_time() {
    let m = after_a_harmless_command();
    let snapshot = guard_snapshot(&m, "guard: git branch harmless");
    let output = m.flash("none", &["undo", "--json", "--yes"]);
    assert_success(&output);
    let value: serde_json::Value = serde_json::from_str(stdout(&output).trim()).expect("JSON");
    assert_eq!(value["version"], 1);
    assert_eq!(value["ok"], true);
    assert_eq!(value["nothing_to_undo"], false);
    assert_eq!(value["snapshot_label"], "guard: git branch harmless");
    assert_eq!(value["snapshot_time_ms"], snapshot.snapshot.time_ms);
    assert_eq!(
        value["snapshot_time"],
        format_utc_ms(snapshot.snapshot.time_ms)
    );
    assert!(value["snapshot_age_ms"].is_u64(), "{value}");

    let again = m.flash("none", &["undo", "--json", "--yes"]);
    let value: serde_json::Value = serde_json::from_str(stdout(&again).trim()).expect("JSON");
    assert_eq!(value["nothing_to_undo"], true);
    assert_eq!(value["snapshot_label"], "guard: git branch harmless");
}

#[test]
fn switching_protection_on_after_off_saves_a_boundary_snapshot() {
    let m = machine();
    assert_success(&m.flash("y\n", &["off"]));
    m.write("doc.txt", "edited while off");
    m.flash("none", &["on"]);
    let found = boundaries(&m);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].snapshot.kind, SnapshotKind::Baseline);
}

#[test]
fn switching_protection_on_without_a_prior_off_saves_no_boundary() {
    let m = machine();
    m.flash("none", &["on"]);
    m.flash("none", &["on"]);
    assert!(boundaries(&m).is_empty());
}

#[test]
fn undo_refuses_a_snapshot_taken_before_an_unprotected_period() {
    let m = machine();
    m.write("doc.txt", "v1");
    assert_success(&m.guard(&["branch", "before"]));
    let stale = guard_snapshot(&m, "guard: git branch before");
    off_edit_on(&m);

    let output = m.flash("none", &["undo", "--yes"]);
    let err = stderr(&output);
    assert!(!output.status.success(), "{}", stdout(&output));
    assert!(err.contains("switched off"), "{err}");
    assert!(err.contains("ask the user"), "{err}");
    assert!(
        !err.contains("flash undo --force"),
        "a non-interactive caller must not be handed a force command: {err}"
    );
    assert!(
        err.contains(&format!("flash restore {}", stale.id)),
        "the alternative is printed: {err}"
    );
    let boundary = &boundaries(&m)[0];
    assert!(
        err.contains(&format_utc_ms(boundary.snapshot.time_ms)),
        "when it was switched back on: {err}"
    );
    assert_eq!(m.read("doc.txt"), "v2", "nothing was restored");
    assert!(m.path("newfile.txt").exists());
}

#[test]
fn undo_json_refuses_the_same_way() {
    let m = machine();
    m.write("doc.txt", "v1");
    assert_success(&m.guard(&["branch", "before"]));
    off_edit_on(&m);
    let output = m.flash("none", &["undo", "--json", "--yes"]);
    assert!(!output.status.success());
    let value: serde_json::Value = serde_json::from_str(stdout(&output).trim()).expect("JSON");
    assert_eq!(value["ok"], false);
    assert!(
        value["error"]
            .as_str()
            .unwrap_or("")
            .contains("ask the user"),
        "{value}"
    );
    assert!(
        !value["error"]
            .as_str()
            .unwrap_or("")
            .contains("flash undo --force"),
        "{value}"
    );
    assert_eq!(m.read("doc.txt"), "v2");
}

#[test]
fn undo_with_force_restores_the_stale_snapshot_and_still_names_it() {
    let m = machine();
    m.write("doc.txt", "v1");
    assert_success(&m.guard(&["branch", "before"]));
    off_edit_on(&m);
    let output = m.flash("none", &["undo", "--yes", "--force"]);
    assert_success(&output);
    assert!(stdout(&output).contains("guard: git branch before"));
    assert_eq!(m.read("doc.txt"), "v1");
    assert!(!m.path("newfile.txt").exists());
}

#[test]
fn a_guarded_command_after_the_unprotected_period_undoes_normally() {
    let m = machine();
    m.write("doc.txt", "v1");
    assert_success(&m.guard(&["branch", "before"]));
    off_edit_on(&m);
    assert_success(&m.guard(&["branch", "after"]));
    m.write("doc.txt", "v3");
    let output = m.flash("none", &["undo", "--yes"]);
    assert_success(&output);
    assert!(stdout(&output).contains("guard: git branch after"));
    assert_eq!(m.read("doc.txt"), "v2");
}

#[test]
fn undo_without_an_unprotected_period_needs_no_force() {
    let m = after_a_harmless_command();
    fs::write(m.path("doc.txt"), "v9").expect("edit");
    assert_success(&m.flash("none", &["undo", "--yes"]));
}
