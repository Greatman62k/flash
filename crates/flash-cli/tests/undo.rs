#![forbid(unsafe_code)]

use std::fs;
use std::path::Path;
use std::process::Command;

use flash_cli::project::vault_path;
use flash_engine::vault::Vault;
use flash_engine::{SnapshotKind, checkpoint};
use tempfile::tempdir;

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn flash_undo_yes_restores_the_guard_snapshot() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    git(&workspace, &["config", "user.email", "flash@example.com"]);
    git(&workspace, &["config", "user.name", "Flash Test"]);
    fs::write(workspace.join("file.txt"), b"committed").expect("write committed");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "initial"]);
    fs::write(workspace.join("file.txt"), b"uncommitted").expect("write uncommitted");

    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault = Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: test".to_string()),
    )
    .expect("guard checkpoint");
    git(&workspace, &["reset", "--hard", "HEAD"]);

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["undo", "--yes"])
        .output()
        .expect("run flash undo");
    assert!(
        output.status.success(),
        "flash undo failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read file"),
        b"uncommitted"
    );
}
