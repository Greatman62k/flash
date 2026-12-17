#![forbid(unsafe_code)]

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use flash_cli::project::vault_path;
use flash_engine::Vault;
use tempfile::{TempDir, tempdir};

fn find_git() -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH is set");
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join("git");
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!("git not found on PATH");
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
    assert!(git(dir, &["init"]).status.success());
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
}

fn setup_home(temp: &TempDir) -> (PathBuf, PathBuf) {
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create flash home");
    let git_path = find_git();
    fs::write(home.join("real-git"), git_path.as_os_str().as_bytes()).expect("write real git");
    (home, git_path)
}

fn guarded_command(home: &Path, workspace: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
    command
        .arg0("git")
        .current_dir(workspace)
        .env("FLASH_HOME", home);
    command
}

#[test]
fn command_line_alias_is_guarded_and_undoable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("file.txt"), b"committed").expect("write committed");
    assert!(git(&workspace, &["add", "-A"]).status.success());
    assert!(
        git(&workspace, &["commit", "-m", "initial"])
            .status
            .success()
    );
    fs::write(workspace.join("file.txt"), b"uncommitted").expect("write uncommitted");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    let output = guarded_command(&home, &workspace)
        .args(["-c", "alias.co=checkout", "co", "--", "."])
        .output()
        .expect("run guarded git");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read reset file"),
        b"committed"
    );

    let undo = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["undo", "--yes"])
        .output()
        .expect("run undo");
    assert!(
        undo.status.success(),
        "{}",
        String::from_utf8_lossy(&undo.stderr)
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read restored file"),
        b"uncommitted"
    );
}

#[test]
fn command_line_alias_never_overrides_builtin_reset() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("file.txt"), b"committed").expect("write committed");
    assert!(git(&workspace, &["add", "-A"]).status.success());
    assert!(
        git(&workspace, &["commit", "-m", "initial"])
            .status
            .success()
    );
    fs::write(workspace.join("file.txt"), b"uncommitted").expect("write uncommitted");
    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    let blob_dir = vault_root.join("objects/blob");
    fs::set_permissions(&blob_dir, fs::Permissions::from_mode(0o500)).expect("lock blob dir");

    let output = guarded_command(&home, &workspace)
        .args(["-c", "alias.reset=status", "reset", "--hard"])
        .output()
        .expect("run guarded git");
    let _ = fs::set_permissions(&blob_dir, fs::Permissions::from_mode(0o700));

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read uncommitted file"),
        b"uncommitted"
    );
}

#[test]
fn repo_alias_names_match_regardless_of_case() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("file.txt"), b"committed").expect("write committed");
    assert!(git(&workspace, &["add", "-A"]).status.success());
    assert!(
        git(&workspace, &["commit", "-m", "initial"])
            .status
            .success()
    );
    assert!(
        git(&workspace, &["config", "alias.Co", "checkout"])
            .status
            .success()
    );
    fs::write(workspace.join("file.txt"), b"uncommitted").expect("write uncommitted");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    let output = guarded_command(&home, &workspace)
        .args(["CO", "--", "."])
        .output()
        .expect("run guarded git");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read reset file"),
        b"committed"
    );
    let undo = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["undo", "--yes"])
        .output()
        .expect("run undo");
    assert!(
        undo.status.success(),
        "{}",
        String::from_utf8_lossy(&undo.stderr)
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read restored file"),
        b"uncommitted"
    );
}
