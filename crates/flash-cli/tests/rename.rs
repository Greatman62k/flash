#![forbid(unsafe_code)]

//! A project keeps its id, vault and history when its folder is renamed.

mod common;

use std::fs;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::linked::{commit_file, git_out, linked, undo, vault_of};
use common::{Machine, assert_success, git, machine};
use flash_cli::enrolled;
use flash_cli::project::vault_path;
use flash_engine::history::history;
use flash_engine::{Vault, latest_guard_snapshot};

fn rename(m: &mut Machine, name: &str) -> PathBuf {
    let new = m.workspace.with_file_name(name);
    fs::rename(&m.workspace, &new).expect("rename project");
    std::mem::replace(&mut m.workspace, new)
}

fn recorded_workspace(vault: &Path) -> Vec<u8> {
    fs::read(vault.join("WORKSPACE")).expect("read WORKSPACE")
}

#[test]
fn a_renamed_project_keeps_its_vault_and_record() {
    let mut m = machine();
    let vault = m.vault_root();
    rename(&mut m, "renamed");

    assert_eq!(m.vault_root(), vault);
    assert!(enrolled::exists(&m.home, &m.workspace).expect("record"));
    assert_eq!(
        recorded_workspace(&vault),
        m.workspace.as_os_str().as_encoded_bytes()
    );
}

#[test]
fn a_guarded_command_after_a_rename_adds_to_the_same_history() {
    let mut m = machine();
    let vault = m.vault_root();
    m.write("tracked.txt", "before rename");
    assert_success(&m.guard(&["reset", "--hard"]));
    let count = m.snapshots().len();

    rename(&mut m, "renamed");
    m.write("tracked.txt", "after rename");
    assert_success(&m.guard(&["reset", "--hard"]));

    assert_eq!(m.vault_root(), vault);
    assert!(m.snapshots().len() > count);
    assert_success(&m.flash("y\n", &["undo", "--yes"]));
    assert_eq!(m.read("tracked.txt"), "after rename");
}

#[test]
fn a_copy_gets_its_own_vault() {
    let m = machine();
    let copy = m.workspace.with_file_name("copy");
    let status = Command::new("cp")
        .arg("-a")
        .args([&m.workspace, &copy])
        .status()
        .expect("cp");
    assert!(status.success());

    assert_ne!(vault_path(&m.home, &copy).expect("copy"), m.vault_root());
}

#[test]
fn a_new_folder_at_the_old_path_does_not_take_a_renamed_projects_vault() {
    let mut m = machine();
    let vault = m.vault_root();
    let old = rename(&mut m, "renamed");
    assert_eq!(m.vault_root(), vault);
    fs::create_dir(&old).expect("new folder");

    let fresh = vault_path(&m.home, &old).expect("fresh vault path");
    assert_ne!(fresh, vault);
    assert_eq!(m.vault_root(), vault);
    Vault::create(&fresh).expect("create fresh vault");
    assert_eq!(vault_path(&m.home, &old).expect("stable"), fresh);
}

#[test]
fn a_folder_recreated_at_the_same_path_keeps_the_vault() {
    let m = machine();
    let vault = m.vault_root();
    fs::rename(&m.workspace, m.workspace.with_file_name("gone")).expect("move away");
    fs::remove_dir_all(m.workspace.with_file_name("gone")).expect("delete");
    fs::create_dir(&m.workspace).expect("recreate");

    assert_eq!(m.vault_root(), vault);
}

#[test]
fn a_vault_deleted_after_a_rename_is_still_noticed() {
    let mut m = machine();
    let vault = m.vault_root();
    rename(&mut m, "renamed");
    assert_eq!(m.vault_root(), vault);
    fs::remove_dir_all(&vault).expect("delete vault");

    assert_eq!(m.vault_root(), vault);
    assert!(enrolled::exists(&m.home, &m.workspace).expect("record"));
    assert!(!m.guard(&["reset", "--hard"]).status.success());
}

#[test]
fn a_vault_from_an_earlier_version_learns_its_folder_on_first_use() {
    let mut m = machine();
    let vault = m.vault_root();
    let _ = fs::remove_file(vault.join("IDENTITY"));
    assert_eq!(m.vault_root(), vault);
    rename(&mut m, "renamed");

    assert_eq!(m.vault_root(), vault);
}

#[test]
fn a_new_folder_used_first_does_not_take_a_renamed_projects_vault() {
    let mut m = machine();
    let vault = m.vault_root();
    let old = rename(&mut m, "renamed");
    fs::create_dir(&old).expect("new folder");

    assert_ne!(vault_path(&m.home, &old).expect("new folder"), vault);
    assert_eq!(m.vault_root(), vault);
}

fn rm(m: &Machine, dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .arg0("rm")
        .current_dir(dir)
        .env_clear()
        .env("HOME", m.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_TRUST_DIR", &m.home)
        .args(args)
        .output()
        .expect("run rm shim")
}

fn saves(vault: &Path) -> usize {
    history(&Vault::open(vault).expect("open vault"))
        .expect("history")
        .len()
}

/// Move the project one level down, where a search beside its old path cannot see it.
fn move_into(m: &mut Machine, folder: &str) -> PathBuf {
    let parent = m.workspace.with_file_name(folder);
    fs::create_dir(&parent).expect("create parent");
    let new = parent.join("moved");
    fs::rename(&m.workspace, &new).expect("move project");
    m.workspace = new;
    parent
}

#[test]
fn rm_is_checkpointed_after_the_project_moved_elsewhere() {
    let mut m = machine();
    let vault = m.vault_root();
    move_into(&mut m, "elsewhere");
    m.write("notes.txt", "keep me");
    let before = saves(&vault);

    assert_success(&rm(&m, &m.workspace, &["notes.txt"]));

    assert!(saves(&vault) > before);
    assert_eq!(
        recorded_workspace(&vault),
        m.workspace.as_os_str().as_encoded_bytes()
    );
}

#[test]
fn rm_of_the_folder_holding_a_moved_project_is_checkpointed() {
    let mut m = machine();
    let vault = m.vault_root();
    let parent = move_into(&mut m, "box");
    let before = saves(&vault);

    assert_success(&rm(
        &m,
        parent.parent().expect("base"),
        &["-rf", parent.to_str().expect("utf-8")],
    ));

    assert!(saves(&vault) > before);
}

#[test]
fn a_paired_undo_still_works_after_the_main_repository_is_renamed() {
    let mut m = machine();
    let worktree = linked(&m, "feat");
    commit_file(&worktree, "f.txt", "feature work");
    let tip = git_out(&worktree, &["rev-parse", "feat"]);
    assert_success(&m.guard_in(&worktree, &["reset", "--hard", "HEAD~1"]));

    rename(&mut m, "renamed");
    git(
        &m.workspace,
        &["worktree", "repair", worktree.to_str().expect("utf-8")],
    );

    assert_success(&undo(&m, &worktree));
    assert_eq!(git_out(&worktree, &["rev-parse", "feat"]), tip);
    assert!(worktree.join("f.txt").is_file());
}

#[test]
fn a_restore_in_a_worktree_keeps_the_link_to_a_renamed_main_repository() {
    let mut m = machine();
    let worktree = linked(&m, "feat");
    commit_file(&worktree, "f.txt", "feature work");
    assert_success(&m.guard_in(&worktree, &["reset", "--hard", "HEAD~1"]));
    let id = latest_guard_snapshot(&vault_of(&m, &worktree))
        .expect("history")
        .expect("guard snapshot")
        .to_hex();

    rename(&mut m, "renamed");
    git(
        &m.workspace,
        &["worktree", "repair", worktree.to_str().expect("utf-8")],
    );

    assert_success(&m.flash_in(&worktree, "none", &["restore", &id, "--yes"]));
    assert!(worktree.join("f.txt").is_file());
    git_out(&worktree, &["rev-parse", "HEAD"]);
}
