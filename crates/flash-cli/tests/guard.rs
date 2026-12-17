#![forbid(unsafe_code)]

use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use flash_cli::project::vault_path;
use flash_engine::Vault;
use flash_engine::history::latest_guard_snapshot;
use tempfile::{TempDir, tempdir};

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

fn break_vault(vault_root: &Path) {
    let blob = vault_root.join("objects/blob");
    let backup = vault_root.join("objects/blob.broken");
    fs::rename(&blob, &backup).expect("move blob dir");
    fs::write(&blob, b"not a directory").expect("replace blob dir");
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
fn s7_safe_commands_pass_through_with_same_output_and_exit_code() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("file.txt"), b"x").expect("write file");
    let (home, git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    for args in [
        &["status", "--short"][..],
        &["rev-parse", "--verify", "missing"][..],
        &["--version"][..],
        &["--help"][..],
    ] {
        let direct = Command::new(&git_path)
            .arg("-C")
            .arg(&workspace)
            .args(args)
            .output()
            .expect("run real git");
        let guarded = guarded_command(&home, &workspace)
            .args(args)
            .output()
            .expect("run guarded git");
        assert_eq!(guarded.status.code(), direct.status.code(), "{args:?}");
        assert_eq!(guarded.stdout, direct.stdout, "{args:?}");
        assert_eq!(guarded.stderr, direct.stderr, "{args:?}");
    }
}

#[cfg(unix)]
#[test]
fn s6_unreadable_file_blocks_guarded_command() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let secret = workspace.join("secret.txt");
    fs::write(&secret, b"secret").expect("write secret");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).expect("make unreadable");
    let output = guarded_command(&home, &workspace)
        .args(["clean", "-fdx"])
        .output()
        .expect("run guarded git");
    let _ = fs::set_permissions(&secret, fs::Permissions::from_mode(0o600));

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("BLOCKED"));
    assert!(workspace.join("keep.txt").exists());
}

#[cfg(unix)]
#[test]
fn s6_vault_write_failure_blocks_guarded_command() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    break_vault(&vault_root);

    let output = guarded_command(&home, &workspace)
        .args(["clean", "-fdx"])
        .output()
        .expect("run guarded git");

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("BLOCKED"));
    assert!(workspace.join("keep.txt").exists());
}

#[test]
fn s6_unstable_file_blocks_guarded_command() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let churn = workspace.join("churn.bin");
    const SIZE: usize = 8 * 1024 * 1024;
    fs::write(&churn, vec![b'A'; SIZE]).expect("write churn");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    let stop = Arc::new(AtomicBool::new(false));
    let writer_stop = Arc::clone(&stop);
    let writer_path = churn.clone();
    let writer = thread::spawn(move || {
        let mut file = OpenOptions::new()
            .write(true)
            .open(&writer_path)
            .expect("open churn");
        let mut value = b'B';
        while !writer_stop.load(Ordering::Relaxed) {
            let block = vec![value; 64 * 1024];
            file.seek(SeekFrom::Start(0)).expect("seek churn");
            for _ in 0..(SIZE / block.len()) {
                file.write_all(&block).expect("rewrite churn");
            }
            value = if value == b'B' { b'C' } else { b'B' };
        }
    });

    let output = guarded_command(&home, &workspace)
        .args(["clean", "-fdx"])
        .output()
        .expect("run guarded git");
    stop.store(true, Ordering::Relaxed);
    writer.join().expect("join writer");

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("BLOCKED"));
    assert!(workspace.join("keep.txt").exists());
}

#[test]
fn s6_git_lock_blocks_after_timeout() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");
    let lock = workspace.join(".git/index.lock");
    fs::write(&lock, b"locked").expect("write lock");

    let started = Instant::now();
    let output = guarded_command(&home, &workspace)
        .args(["clean", "-fdx"])
        .output()
        .expect("run guarded git");
    let elapsed = started.elapsed();
    let _ = fs::remove_file(&lock);

    assert!(elapsed >= Duration::from_secs(5), "elapsed {elapsed:?}");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert!(stderr.contains("Git lock file"), "{stderr}");
    assert!(workspace.join("keep.txt").exists());
}

#[test]
fn s6_git_lock_that_clears_is_waited_for() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("keep.txt"), b"keep").expect("write keep");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");
    let lock = workspace.join(".git/index.lock");
    fs::write(&lock, b"locked").expect("write lock");
    let lock_path = lock.clone();
    let clearer = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        let _ = fs::remove_file(lock_path);
    });

    let started = Instant::now();
    let output = guarded_command(&home, &workspace)
        .args(["clean", "-fdx"])
        .output()
        .expect("run guarded git");
    clearer.join().expect("join lock clearer");

    assert!(started.elapsed() >= Duration::from_millis(300));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!workspace.join("keep.txt").exists());
}

#[test]
fn s6_linked_worktree_is_blocked() {
    let temp = tempdir().expect("temp dir");
    let main = temp.path().join("main");
    init_repo(&main);
    fs::write(main.join("tracked.txt"), b"tracked").expect("write tracked");
    assert!(git(&main, &["add", "-A"]).status.success());
    assert!(git(&main, &["commit", "-m", "initial"]).status.success());
    let worktree = temp.path().join("worktree");
    let output = git(
        &main,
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
    fs::write(worktree.join("keep.txt"), b"keep").expect("write keep");
    let (home, _git_path) = setup_home(&temp);

    let output = guarded_command(&home, &worktree)
        .args(["clean", "-fdx"])
        .output()
        .expect("run guarded git");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert!(stderr.contains("outside the project"), "{stderr}");
    assert!(worktree.join("keep.txt").exists());
}

#[cfg(unix)]
#[test]
fn unknown_git_helper_is_checkpointed_before_it_runs() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    let keep = workspace.join("keep.txt");
    fs::write(&keep, b"keep").expect("write keep");

    let helper_dir = temp.path().join("helper-bin");
    fs::create_dir_all(&helper_dir).expect("create helper dir");
    let helper = helper_dir.join("git-mutate");
    fs::write(&helper, "#!/bin/sh\nprintf mutated > keep.txt\n").expect("write helper");
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755))
        .expect("make helper executable");
    let original_path = std::env::var_os("PATH").expect("PATH is set");
    let path_env = std::env::join_paths(
        std::iter::once(helper_dir.clone()).chain(std::env::split_paths(&original_path)),
    )
    .expect("join PATH");

    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");

    let output = guarded_command(&home, &workspace)
        .env("PATH", &path_env)
        .args(["mutate"])
        .output()
        .expect("run guarded unknown helper");
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(&keep).expect("read mutated file"), b"mutated");
    assert!(
        latest_guard_snapshot(&vault)
            .expect("latest guard snapshot")
            .is_some(),
        "unknown helper must be checkpointed first"
    );

    fs::write(&keep, b"unique-before-block").expect("write unique content");
    break_vault(&vault_root);
    let output = guarded_command(&home, &workspace)
        .env("PATH", &path_env)
        .args(["mutate"])
        .output()
        .expect("run blocked unknown helper");

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert_eq!(
        fs::read(&keep).expect("read unchanged file"),
        b"unique-before-block"
    );
}

fn commit_file(workspace: &Path, contents: &[u8]) {
    fs::write(workspace.join("file.txt"), contents).expect("write committed");
    assert!(git(workspace, &["add", "-A"]).status.success());
    assert!(
        git(workspace, &["commit", "-m", "initial"])
            .status
            .success()
    );
}

#[test]
fn branch_optional_value_options_are_guarded() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    commit_file(&workspace, b"committed");
    assert!(git(&workspace, &["branch", "victim"]).status.success());
    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");

    let output = guarded_command(&home, &workspace)
        .args(["branch", "--abbrev", "--delete", "victim"])
        .output()
        .expect("run guarded branch");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !git(&workspace, &["branch", "--list", "victim"])
            .stdout
            .contains(&b'v')
    );
    assert!(
        latest_guard_snapshot(&vault)
            .expect("guard snapshot")
            .is_some()
    );
}

#[test]
fn fetch_config_prune_is_guarded() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    commit_file(&workspace, b"committed");
    assert!(
        git(&workspace, &["config", "fetch.prune", "true"])
            .status
            .success()
    );
    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");

    let _ = guarded_command(&home, &workspace)
        .args(["fetch", "--dry-run"])
        .output()
        .expect("run guarded fetch");
    assert!(
        latest_guard_snapshot(&vault)
            .expect("guard snapshot")
            .is_some()
    );
}

#[test]
fn fetch_stdin_is_guarded() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    commit_file(&workspace, b"committed");
    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");

    let _ = guarded_command(&home, &workspace)
        .args(["fetch", "--stdin"])
        .output()
        .expect("run guarded fetch --stdin");
    assert!(
        latest_guard_snapshot(&vault)
            .expect("guard snapshot")
            .is_some()
    );
}

#[test]
fn remote_v_remove_is_guarded() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    commit_file(&workspace, b"committed");
    assert!(
        git(
            &workspace,
            &[
                "remote",
                "add",
                "origin",
                "https://example.invalid/repo.git"
            ]
        )
        .status
        .success()
    );
    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");

    let output = guarded_command(&home, &workspace)
        .args(["remote", "-v", "remove", "origin"])
        .output()
        .expect("run guarded remote remove");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!String::from_utf8_lossy(&git(&workspace, &["remote"]).stdout).contains("origin"));
    assert!(
        latest_guard_snapshot(&vault)
            .expect("guard snapshot")
            .is_some()
    );
}

#[test]
fn init_outside_repository_is_allowed() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("new-repo");
    fs::create_dir_all(&workspace).expect("create workspace");
    let (home, _git_path) = setup_home(&temp);
    let output = guarded_command(&home, &workspace)
        .args(["init"])
        .output()
        .expect("run guarded init");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(workspace.join(".git").is_dir());
}

#[cfg(unix)]
#[test]
fn real_git_path_must_be_absolute_and_not_the_wrapper() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    let (home, _git_path) = setup_home(&temp);

    fs::write(home.join("real-git"), b"git\n").expect("write relative real git");
    let output = guarded_command(&home, &workspace)
        .args(["status"])
        .output()
        .expect("run guarded status");
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("not absolute"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let bin = home.join("bin");
    fs::create_dir_all(&bin).expect("create wrapper bin");
    let wrapper = bin.join("git");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_flash"), &wrapper).expect("symlink wrapper");
    fs::write(home.join("real-git"), wrapper.as_os_str().as_bytes()).expect("write wrapper path");
    let output = guarded_command(&home, &workspace)
        .args(["status"])
        .output()
        .expect("run guarded status");
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("wrapper"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
