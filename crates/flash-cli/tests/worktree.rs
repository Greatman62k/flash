#![forbid(unsafe_code)]

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use flash_cli::project::vault_path;
use flash_engine::{Vault, latest_guard_snapshot, restore_to_new_dir};
use tempfile::{TempDir, tempdir};

mod common;

fn find_git() -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH is set");
    let wrapper_dir = std::env::var_os("FLASH_HOME").map(|home| PathBuf::from(home).join("bin"));
    let current_exe = std::env::current_exe()
        .ok()
        .and_then(|path| fs::canonicalize(path).ok());
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join("git");
        if !candidate.is_file() {
            continue;
        }
        if let Some(wrapper_dir) = &wrapper_dir
            && candidate.starts_with(wrapper_dir)
        {
            continue;
        }
        if let Ok(resolved) = fs::canonicalize(&candidate) {
            if resolved.file_stem().is_some_and(|name| name == "flash") {
                continue;
            }
            if current_exe.as_ref() == Some(&resolved) {
                continue;
            }
        }
        if candidate
            .parent()
            .and_then(Path::parent)
            .is_some_and(|home| home.join("real-git").is_file())
        {
            continue;
        }
        return fs::canonicalize(&candidate).unwrap_or(candidate);
    }
    panic!("real git not found on PATH");
}

fn git(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(find_git())
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git")
}

fn init_repo(dir: &Path) {
    fs::create_dir_all(dir).expect("create repo");
    assert!(git(dir, &["init", "-b", "main"]).status.success());
    assert!(
        git(dir, &["config", "user.email", "flash@example.com"])
            .status
            .success()
    );
    assert!(
        git(dir, &["config", "user.name", "Flash Test"])
            .status
            .success()
    );
    fs::write(dir.join("tracked.txt"), b"tracked").expect("write tracked");
    assert!(git(dir, &["add", "-A"]).status.success());
    assert!(git(dir, &["commit", "-m", "initial"]).status.success());
}

fn setup_home(temp: &TempDir) -> PathBuf {
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create flash home");
    let git_path = find_git();
    fs::write(home.join("real-git"), git_path.as_os_str().as_bytes()).expect("write real git");
    home
}

fn guarded_command(home: &Path, workspace: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
    common::without_ambient_tools(&mut command);
    command
        .arg0("git")
        .current_dir(workspace)
        .env("FLASH_HOME", home);
    command
}

fn add_worktree(main: &Path, worktree: &Path) {
    let output = git(
        main,
        &[
            "worktree",
            "add",
            "-b",
            "wt",
            worktree.to_str().expect("utf-8 worktree path"),
        ],
    );
    assert!(
        output.status.success(),
        "git worktree add failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn worktree_remove_blocks_an_unprotected_target() {
    let temp = tempdir().expect("temp dir");
    let main = temp.path().join("main");
    init_repo(&main);
    let worktree = temp.path().join("wt");
    add_worktree(&main, &worktree);
    fs::write(worktree.join("keep.txt"), b"keep").expect("write keep");
    let home = setup_home(&temp);
    Vault::create(&vault_path(&home, &main).expect("main vault path")).expect("create main vault");

    let output = guarded_command(&home, &main)
        .args([
            "worktree",
            "remove",
            "--force",
            worktree.to_str().expect("utf-8 worktree path"),
        ])
        .output()
        .expect("run guarded worktree remove");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert!(stderr.contains("not protected"), "{stderr}");
    assert!(worktree.join("keep.txt").exists());
}

#[test]
fn worktree_remove_checkpoints_a_protected_target_first() {
    let temp = tempdir().expect("temp dir");
    let main = temp.path().join("main");
    init_repo(&main);
    let worktree = temp.path().join("wt");
    add_worktree(&main, &worktree);
    let home = setup_home(&temp);
    let target_vault_path = vault_path(&home, &worktree).expect("target vault path");
    let on = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&worktree)
        .env("FLASH_HOME", &home)
        .arg("on")
        .output()
        .expect("run flash on in worktree");
    assert!(
        String::from_utf8_lossy(&on.stdout).contains("baseline saved"),
        "flash on output: {}",
        String::from_utf8_lossy(&on.stdout)
    );
    Vault::create(&vault_path(&home, &main).expect("main vault path")).expect("create main vault");
    fs::write(worktree.join("uncommitted.txt"), b"uncommitted work").expect("write uncommitted");

    let output = guarded_command(&home, &main)
        .args([
            "worktree",
            "remove",
            "--force",
            worktree.to_str().expect("utf-8 worktree path"),
        ])
        .output()
        .expect("run guarded worktree remove");
    assert!(
        output.status.success(),
        "guarded worktree remove failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!worktree.exists());

    let vault = Vault::open(&target_vault_path).expect("open target vault");
    let guard = latest_guard_snapshot(&vault)
        .expect("latest guard snapshot")
        .expect("target guard snapshot");
    let restored = temp.path().join("restored");
    restore_to_new_dir(&vault, guard, &restored).expect("restore target snapshot");
    assert_eq!(
        fs::read(restored.join("uncommitted.txt")).expect("read recovered file"),
        b"uncommitted work"
    );
}

fn target_guard_restores(vault_root: &Path, restored: &Path) {
    let vault = Vault::open(vault_root).expect("open target vault");
    let guard = latest_guard_snapshot(&vault)
        .expect("latest guard snapshot")
        .expect("target guard snapshot");
    restore_to_new_dir(&vault, guard, restored).expect("restore target snapshot");
    assert_eq!(
        fs::read(restored.join("uncommitted.txt")).expect("read recovered file"),
        b"uncommitted work"
    );
}

#[test]
fn worktree_remove_relative_target_with_dash_c() {
    let temp = tempdir().expect("temp dir");
    let main = temp.path().join("main");
    init_repo(&main);
    let worktree = temp.path().join("wt");
    add_worktree(&main, &worktree);
    let home = setup_home(&temp);
    Vault::create(&vault_path(&home, &main).expect("main vault path")).expect("create main vault");
    let target_vault = vault_path(&home, &worktree).expect("target vault path");
    Vault::create(&target_vault).expect("create target vault");
    fs::write(worktree.join("uncommitted.txt"), b"uncommitted work").expect("write uncommitted");

    let output = guarded_command(&home, temp.path())
        .args([
            "-C",
            main.to_str().expect("utf-8 main path"),
            "worktree",
            "remove",
            "--force",
            "../wt",
        ])
        .output()
        .expect("run guarded worktree remove");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!worktree.exists());
    target_guard_restores(&target_vault, &temp.path().join("restored"));
}

#[test]
fn worktree_remove_alias_dash_c_relative_target() {
    let temp = tempdir().expect("temp dir");
    let main = temp.path().join("main");
    init_repo(&main);
    let worktree = temp.path().join("wt");
    add_worktree(&main, &worktree);
    let home = setup_home(&temp);
    Vault::create(&vault_path(&home, &main).expect("main vault path")).expect("create main vault");
    let target_vault = vault_path(&home, &worktree).expect("target vault path");
    Vault::create(&target_vault).expect("create target vault");
    fs::write(worktree.join("uncommitted.txt"), b"uncommitted work").expect("write uncommitted");

    let alias = format!(
        "alias.evil=-C {} worktree remove --force ../wt",
        main.display()
    );
    let output = guarded_command(&home, temp.path())
        .args(["-c", &alias, "evil"])
        .output()
        .expect("run guarded alias worktree remove");
    // Current Git rejects aliases that change repository environment options,
    // but the guard must still resolve the alias-expanded -C directory and
    // checkpoint the relative target it names.
    assert!(!output.status.success());
    assert!(worktree.exists());
    target_guard_restores(&target_vault, &temp.path().join("restored"));
}

#[test]
fn disabled_main_still_checkpoints_target_worktree() {
    let temp = tempdir().expect("temp dir");
    let main = temp.path().join("main");
    init_repo(&main);
    let worktree = temp.path().join("wt");
    add_worktree(&main, &worktree);
    let home = setup_home(&temp);
    let main_vault = vault_path(&home, &main).expect("main vault path");
    Vault::create(&main_vault).expect("create main vault");
    fs::write(main_vault.join("DISABLED"), b"disabled\n").expect("disable main vault");
    let target_vault = vault_path(&home, &worktree).expect("target vault path");
    Vault::create(&target_vault).expect("create target vault");
    fs::write(worktree.join("uncommitted.txt"), b"uncommitted work").expect("write uncommitted");

    let output = guarded_command(&home, &main)
        .args([
            "worktree",
            "remove",
            "--force",
            worktree.to_str().expect("utf-8 worktree path"),
        ])
        .output()
        .expect("run guarded worktree remove");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!worktree.exists());
    target_guard_restores(&target_vault, &temp.path().join("restored"));
}

#[test]
fn disabled_main_blocks_unprotected_target_worktree() {
    let temp = tempdir().expect("temp dir");
    let main = temp.path().join("main");
    init_repo(&main);
    let worktree = temp.path().join("wt");
    add_worktree(&main, &worktree);
    fs::write(worktree.join("keep.txt"), b"keep").expect("write keep");
    let home = setup_home(&temp);
    let main_vault = vault_path(&home, &main).expect("main vault path");
    Vault::create(&main_vault).expect("create main vault");
    fs::write(main_vault.join("DISABLED"), b"disabled\n").expect("disable main vault");

    let output = guarded_command(&home, &main)
        .args([
            "worktree",
            "remove",
            "--force",
            worktree.to_str().expect("utf-8 worktree path"),
        ])
        .output()
        .expect("run guarded worktree remove");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert!(stderr.contains("not protected"), "{stderr}");
    assert!(worktree.join("keep.txt").exists());
}

#[test]
fn shell_alias_worktree_remove_is_blocked_fail_closed() {
    let temp = tempdir().expect("temp dir");
    let main = temp.path().join("main");
    init_repo(&main);
    let worktree = temp.path().join("wt");
    add_worktree(&main, &worktree);
    let home = setup_home(&temp);
    Vault::create(&vault_path(&home, &main).expect("main vault path")).expect("create main vault");
    Vault::create(&vault_path(&home, &worktree).expect("target vault path"))
        .expect("create target vault");
    fs::write(worktree.join("keep.txt"), b"keep").expect("write keep");

    let alias = format!(
        "alias.evil=!git worktree remove --force {}",
        worktree.display()
    );
    let output = guarded_command(&home, &main)
        .args(["-c", &alias, "evil"])
        .output()
        .expect("run guarded shell alias");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert!(worktree.join("keep.txt").exists());
}
