#![forbid(unsafe_code)]

mod common;

use std::fs;

use common::{assert_success, machine, stdout};
use flash_engine::{SnapshotKind, Vault, checkpoint};

#[test]
fn changes_cli_reports_losses_and_keeps_removed_text_opt_in() {
    let machine = machine();
    machine.write("cut.txt", "first\nsecret line\nlast\n");
    machine.write("gone.txt", "deleted content\n");
    let vault = Vault::open(&machine.vault_root()).expect("open vault");
    let before = checkpoint(
        &vault,
        &machine.workspace,
        SnapshotKind::Manual,
        Some("before changes".into()),
    )
    .expect("save comparison snapshot");

    fs::write(machine.path("cut.txt"), "first\nlast\n").expect("remove a line");
    fs::remove_file(machine.path("gone.txt")).expect("delete file");
    let id = before.to_hex();

    let summary = machine.flash("none", &["changes", "--since", &id]);
    assert_success(&summary);
    let summary = stdout(&summary);
    assert!(summary.contains("deleted      gone.txt"), "{summary}");
    assert!(summary.contains("lines cut    cut.txt"), "{summary}");
    assert!(!summary.contains("secret line"), "{summary}");

    let details = machine.flash("none", &["changes", "--since", &id, "--lines"]);
    assert_success(&details);
    assert!(stdout(&details).contains("- secret line"));

    let json = machine.flash("none", &["changes", "--since", &id, "--json", "--lines"]);
    assert_success(&json);
    let rows: Vec<serde_json::Value> = String::from_utf8_lossy(&json.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).expect("JSON object per path"))
        .collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    let cut = rows
        .iter()
        .find(|row| row["path"] == "cut.txt")
        .expect("cut file row");
    assert_eq!(cut["change"], "lines_cut");
    assert_eq!(cut["removed_lines"][0], "secret line");
}
