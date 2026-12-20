#![forbid(unsafe_code)]

//! BLOCKED output must say why a command was blocked, and must not steer a
//! non-terminal caller (an agent) towards bypassing Flash.

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use flash_cli::project::vault_path;
use flash_engine::Vault;
use tempfile::{TempDir, tempdir};

fn find_git() -> PathBuf {
    let path = std::env::var_os("PATH").expect("PATH is set");
    let current_exe = fs::canonicalize(env!("CARGO_BIN_EXE_flash")).ok();
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join("git");
        if !candidate.is_file() {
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

fn git(dir: &Path, args: &[&str]) -> Output {
    Command::new(find_git())
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git")
}

fn init_repo(dir: &Path) {
    fs::create_dir_all(dir).expect("create repo");
    for args in [
        &["init"][..],
        &["config", "user.email", "flash@example.com"][..],
        &["config", "user.name", "Flash Test"][..],
    ] {
        assert!(git(dir, args).status.success(), "git {args:?}");
    }
}

/// A protected repository with a vault, ready for guarded commands.
fn protected_repo(temp: &TempDir) -> (PathBuf, PathBuf) {
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create flash home");
    fs::write(home.join("real-git"), find_git().as_os_str().as_bytes()).expect("write real git");
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");
    (workspace, home)
}

/// Run the guard with piped stdio, like an agent would.
fn guarded(home: &Path, workspace: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .arg0("git")
        .current_dir(workspace)
        .env("FLASH_HOME", home)
        .stdin(Stdio::null())
        .args(args)
        .output()
        .expect("run guarded git")
}

fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn mkfifo(path: &Path) {
    let status = Command::new("mkfifo")
        .arg(path)
        .status()
        .expect("run mkfifo");
    assert!(status.success(), "mkfifo {}", path.display());
}

#[test]
fn fifo_block_names_the_path_and_the_kind() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home) = protected_repo(&temp);
    let fifo = workspace.join("pipe");
    mkfifo(&fifo);

    let output = guarded(&home, &workspace, &["clean", "-fdx"]);

    assert!(!output.status.success());
    let stderr = stderr_of(&output);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert!(stderr.contains("FIFO"), "{stderr}");
    assert!(stderr.contains(&fifo.display().to_string()), "{stderr}");
    assert!(workspace.join("keep.txt").exists());
}

#[test]
fn socket_block_names_the_path_and_the_kind() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home) = protected_repo(&temp);
    let socket = workspace.join("s.sock");
    let _listener = UnixListener::bind(&socket).expect("bind socket");

    let output = guarded(&home, &workspace, &["reset", "--hard"]);

    assert!(!output.status.success());
    let stderr = stderr_of(&output);
    assert!(stderr.contains("socket"), "{stderr}");
    assert!(stderr.contains(&socket.display().to_string()), "{stderr}");
}

#[test]
fn the_reason_keeps_the_outer_context_as_well_as_the_cause() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home) = protected_repo(&temp);
    mkfifo(&workspace.join("pipe"));

    let stderr = stderr_of(&guarded(&home, &workspace, &["clean", "-fdx"]));

    let reason = stderr
        .lines()
        .find(|line| line.trim_start().starts_with("reason:"))
        .unwrap_or_else(|| panic!("no reason line: {stderr}"));
    assert!(reason.contains("Git was not run"), "{reason}");
    assert!(reason.contains("FIFO"), "{reason}");
}

#[test]
fn a_non_terminal_caller_is_not_pointed_at_allow_once_or_real_git() {
    let temp = tempdir().expect("temp dir");
    let (workspace, home) = protected_repo(&temp);
    mkfifo(&workspace.join("pipe"));

    let stderr = stderr_of(&guarded(&home, &workspace, &["clean", "-fdx"]));

    assert!(!stderr.contains("allow-once"), "{stderr}");
    assert!(!stderr.contains("real Git"), "{stderr}");
    assert!(!stderr.contains("flash off"), "{stderr}");
    assert!(stderr.contains("tell the user"), "{stderr}");
}

#[test]
fn a_linked_worktree_block_says_what_is_unsupported() {
    let temp = tempdir().expect("temp dir");
    let main = temp.path().join("main");
    init_repo(&main);
    fs::write(main.join("tracked.txt"), b"tracked").expect("write tracked");
    assert!(git(&main, &["add", "-A"]).status.success());
    assert!(git(&main, &["commit", "-m", "initial"]).status.success());
    let worktree = temp.path().join("worktree");
    let add = git(
        &main,
        &[
            "worktree",
            "add",
            "-b",
            "wt",
            worktree.to_str().expect("utf-8"),
        ],
    );
    assert!(add.status.success(), "{}", stderr_of(&add));
    fs::write(worktree.join("keep.txt"), b"keep").expect("write keep");
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create flash home");
    fs::write(home.join("real-git"), find_git().as_os_str().as_bytes()).expect("write real git");

    let output = guarded(&home, &worktree, &["gc", "--prune=now"]);

    assert!(!output.status.success());
    let stderr = stderr_of(&output);
    assert!(
        stderr.contains("linked-worktree command blocked"),
        "{stderr}"
    );
    assert!(
        stderr.contains("outside the linked-worktree paired-operation allowlist"),
        "{stderr}"
    );
    assert!(stderr.contains("Git was not run"), "{stderr}");
    assert!(!stderr.contains("does not guard"), "{stderr}");
    assert!(
        !stderr.contains("run inside the main repository"),
        "{stderr}"
    );
    assert!(!stderr.contains("allow-once"), "{stderr}");
    assert!(worktree.join("keep.txt").exists());
}
