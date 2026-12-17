#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use flash_cli::project::vault_path;
use flash_cli::setup::{SetupPaths, doctor_machine, setup_machine};
use flash_engine::Vault;
use flash_engine::history;
use tempfile::tempdir;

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

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new(find_git())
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

fn init_repo(dir: &Path) {
    fs::create_dir_all(dir).expect("create repo");
    git(dir, &["init", "-b", "main"]);
    git(dir, &["config", "user.email", "flash@example.com"]);
    git(dir, &["config", "user.name", "Flash Test"]);
}

fn shell_files(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".profile"),
        home.join(".bashrc"),
        home.join(".zshrc"),
        home.join(".zshenv"),
    ]
}

fn setup_machine_for(temp: &tempfile::TempDir) -> (PathBuf, SetupPaths) {
    let home = temp.path().join("home");
    fs::create_dir_all(&home).expect("create home");
    let flash_home = temp.path().join("flash-home");
    let paths = SetupPaths {
        flash_home: flash_home.clone(),
        real_git: find_git(),
        current_exe: PathBuf::from(env!("CARGO_BIN_EXE_flash")),
        shell_files: shell_files(&home),
    };
    setup_machine(&paths).expect("setup machine");
    (flash_home, paths)
}

#[test]
fn setup_creates_wrapper_and_is_idempotent() {
    let temp = tempdir().expect("temp dir");
    let (flash_home, paths) = setup_machine_for(&temp);
    let wrapper = flash_home.join("bin/git");
    assert_eq!(
        fs::read_link(&wrapper).expect("read wrapper"),
        paths.current_exe
    );
    assert_eq!(
        fs::read(flash_home.join("real-git")).expect("read real git"),
        paths.real_git.as_os_str().as_bytes()
    );
    for file in &paths.shell_files {
        let content = fs::read_to_string(file).expect("read shell file");
        assert!(content.contains("# >>> flash >>>"));
    }

    let path_env = std::env::join_paths([flash_home.join("bin")]).expect("join PATH");
    let report = doctor_machine(&paths, Some(path_env.as_os_str()));
    assert!(report.problems.is_empty(), "{:?}", report.problems);

    setup_machine(&paths).expect("setup again");
    for file in &paths.shell_files {
        let content = fs::read_to_string(file).expect("read shell file");
        assert_eq!(content.matches("# >>> flash >>>").count(), 1);
    }
}

#[test]
fn setup_and_auto_enroll_protect_the_first_guarded_command() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("tracked.txt"), b"tracked").expect("write tracked");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "initial"]);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");

    let (flash_home, _paths) = setup_machine_for(&temp);
    let wrapper = flash_home.join("bin/git");
    let output = Command::new(&wrapper)
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .args(["clean", "-fdx"])
        .output()
        .expect("run guarded git");
    assert!(
        output.status.success(),
        "guarded git failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!workspace.join("keep.txt").exists());

    let undo = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .args(["undo", "--yes"])
        .output()
        .expect("run undo");
    assert!(
        undo.status.success(),
        "undo failed: {}",
        String::from_utf8_lossy(&undo.stderr)
    );
    assert_eq!(
        fs::read(workspace.join("keep.txt")).expect("read recovered"),
        b"keep"
    );
}

#[test]
fn on_and_off_control_project_protection() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let (flash_home, _paths) = setup_machine_for(&temp);

    let on = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .arg("on")
        .output()
        .expect("run flash on");
    assert!(on.status.success());
    let vault_root = vault_path(&flash_home, &workspace).expect("vault path");
    assert!(vault_root.is_dir());
    let vault = Vault::open(&vault_root).expect("open vault");
    assert_eq!(history(&vault).expect("history").len(), 1);

    let off = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .arg("off")
        .output()
        .expect("run flash off");
    assert!(off.status.success());
    assert!(vault_root.join("DISABLED").is_file());

    let wrapper = flash_home.join("bin/git");
    let clean = Command::new(&wrapper)
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .args(["clean", "-fdx"])
        .output()
        .expect("run disabled guard");
    assert!(clean.status.success());
    assert!(!workspace.join("keep.txt").exists());

    let on_again = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .arg("on")
        .output()
        .expect("run flash on again");
    assert!(on_again.status.success());
    assert!(!vault_root.join("DISABLED").exists());
}

#[test]
fn doctor_reports_setup_problems() {
    let temp = tempdir().expect("temp dir");
    let home = temp.path().join("home");
    fs::create_dir_all(&home).expect("create home");
    let paths = SetupPaths {
        flash_home: temp.path().join("missing-flash-home"),
        real_git: find_git(),
        current_exe: PathBuf::from(env!("CARGO_BIN_EXE_flash")),
        shell_files: shell_files(&home),
    };
    let report = doctor_machine(&paths, Some(&OsString::from("/usr/bin")));
    assert!(!report.problems.is_empty());
}
