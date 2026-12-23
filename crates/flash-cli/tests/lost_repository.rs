#![forbid(unsafe_code)]

//! `flash status` names the command that brings a removed `.git` back.

use std::fs;
use std::process::Command;

use flash_cli::project::vault_path;
use flash_engine::{SnapshotKind, Vault, checkpoint};
use tempfile::tempdir;

#[test]
fn status_names_the_restore_command_when_git_is_missing() {
    let temp = tempdir().expect("temp dir");
    let home = temp.path().join("flash-home");
    let workspace = temp.path().join("ws");
    fs::create_dir_all(workspace.join(".git/objects/aa")).expect("git dir");
    fs::write(workspace.join(".git/HEAD"), "ref: refs/heads/main\n").expect("head");
    fs::write(workspace.join(".git/objects/aa/bb"), "object").expect("object");
    let workspace = fs::canonicalize(&workspace).expect("canonical");
    let path = vault_path(&home, &workspace).expect("vault path");
    fs::create_dir_all(path.parent().expect("parent")).expect("projects");
    let vault = Vault::create(&path).expect("vault");
    fs::write(
        path.join("WORKSPACE"),
        workspace.as_os_str().as_encoded_bytes(),
    )
    .expect("marker");
    let saved = checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("save");
    let status = || {
        let output = Command::new(env!("CARGO_BIN_EXE_flash"))
            .arg("status")
            .env("FLASH_HOME", &home)
            .env("HOME", temp.path())
            .current_dir(&workspace)
            .output()
            .expect("status");
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let command = format!("flash restore {saved} .git");
    assert!(!status().contains(&command), "quiet while .git is there");

    fs::remove_dir_all(workspace.join(".git")).expect("damage");
    checkpoint(&vault, &workspace, SnapshotKind::Manual, None).expect("save without git");

    let text = status();
    assert!(text.contains(&command), "{text}");
}
