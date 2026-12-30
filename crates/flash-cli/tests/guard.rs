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
use flash_engine::restore::restore_to_new_dir;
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
    common::without_ambient_tools(&mut command);
    command
        .arg0("git")
        .current_dir(workspace)
        .env("FLASH_HOME", home)
        // A system config with filters or hooks (for example git-lfs on CI)
        // makes every command guarded; keep these tests independent of it.
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null");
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

#[test]
fn successful_guard_warns_when_daemon_is_not_running() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    let disposable = workspace.join("disposable.txt");
    fs::write(&disposable, b"checkpoint before removal").expect("write file");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    let output = guarded_command(&home, &workspace)
        .args(["clean", "-fdx"])
        .output()
        .expect("run guarded git");

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !disposable.exists(),
        "Git command still ran after checkpoint"
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("background watcher is not running"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Whether a file with mode 000 can still be read by this process, as it can
/// by root (and by anyone holding `CAP_DAC_OVERRIDE`). Permission bits cannot
/// make a file unreadable for such a process, so a test that needs one has
/// nothing to test.
#[cfg(unix)]
fn mode_000_does_not_bind(dir: &Path) -> bool {
    let probe = dir.join("mode-000-probe");
    fs::write(&probe, b"probe").expect("write probe");
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o000)).expect("make probe unreadable");
    let readable = fs::read(&probe).is_ok();
    let _ = fs::set_permissions(&probe, fs::Permissions::from_mode(0o600));
    readable
}

#[cfg(unix)]
#[test]
fn s6_unreadable_file_blocks_guarded_command() {
    let temp = tempdir().expect("temp dir");
    if mode_000_does_not_bind(temp.path()) {
        eprintln!(
            "skipped: this process reads files of mode 000 (root, or CAP_DAC_OVERRIDE), \
             so it cannot make a file unreadable by permissions"
        );
        return;
    }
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
        .args(["gc", "--prune=now"])
        .output()
        .expect("run guarded git");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert!(
        stderr.contains("linked-worktree command blocked"),
        "{stderr}"
    );
    assert!(
        stderr.contains("outside the linked-worktree paired-operation allowlist"),
        "{stderr}"
    );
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
fn replacing_a_git_note_is_guarded_and_the_previous_note_is_recoverable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    commit_file(&workspace, b"committed");
    assert!(
        git(&workspace, &["notes", "add", "-m", "original note", "HEAD"])
            .status
            .success()
    );

    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");

    let output = guarded_command(&home, &workspace)
        .args(["notes", "add", "-f", "-m", "replacement note", "HEAD"])
        .output()
        .expect("run guarded notes replacement");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&git(&workspace, &["notes", "show", "HEAD"]).stdout).trim(),
        "replacement note"
    );

    let guard = latest_guard_snapshot(&vault)
        .expect("latest guard")
        .expect("guard snapshot before note replacement");
    let recovered = temp.path().join("recovered-note");
    restore_to_new_dir(&vault, guard, &recovered).expect("restore prior note state");
    assert_eq!(
        String::from_utf8_lossy(&git(&recovered, &["notes", "show", "HEAD"]).stdout).trim(),
        "original note"
    );
}

#[test]
fn changing_a_remote_url_is_guarded_and_the_previous_url_is_recoverable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    commit_file(&workspace, b"committed");
    let original_url = "https://example.invalid/original.git";
    let replacement_url = "https://example.invalid/replacement.git";
    assert!(
        git(&workspace, &["remote", "add", "origin", original_url])
            .status
            .success()
    );

    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");

    let output = guarded_command(&home, &workspace)
        .args(["remote", "set-url", "origin", replacement_url])
        .output()
        .expect("run guarded remote set-url");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&git(&workspace, &["remote", "get-url", "origin"]).stdout).trim(),
        replacement_url
    );

    let guard = latest_guard_snapshot(&vault)
        .expect("latest guard")
        .expect("guard snapshot before remote URL change");
    let recovered = temp.path().join("recovered-remote");
    restore_to_new_dir(&vault, guard, &recovered).expect("restore prior remote config");
    assert_eq!(
        String::from_utf8_lossy(&git(&recovered, &["remote", "get-url", "origin"]).stdout).trim(),
        original_url
    );
}

fn git_text(dir: &Path, args: &[&str]) -> String {
    String::from_utf8_lossy(&git(dir, args).stdout)
        .trim()
        .to_string()
}

/// A committed repository with an `origin` remote that has a `main` branch to track.
fn repo_with_tracking_candidate(workspace: &Path) -> String {
    init_repo(workspace);
    commit_file(workspace, b"committed");
    assert!(
        git(
            workspace,
            &[
                "remote",
                "add",
                "origin",
                "https://example.invalid/repo.git"
            ],
        )
        .status
        .success()
    );
    assert!(
        git(
            workspace,
            &["update-ref", "refs/remotes/origin/main", "HEAD"]
        )
        .status
        .success()
    );
    git_text(workspace, &["symbolic-ref", "--short", "HEAD"])
}

/// Run a guarded `git branch ...`, then restore the latest Guard snapshot to a
/// new directory and return it so the caller can inspect the pre-command state.
fn guarded_branch_then_restore_guard(
    temp: &TempDir,
    workspace: &Path,
    args: &[&str],
    editor: Option<&Path>,
) -> PathBuf {
    let (home, _git_path) = setup_home(temp);
    let vault_root = vault_path(&home, workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");
    let mut command = guarded_command(&home, workspace);
    command.args(args);
    if let Some(editor) = editor {
        command.env("GIT_EDITOR", editor);
    }
    let output = command.output().expect("run guarded branch command");
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let guard = latest_guard_snapshot(&vault)
        .expect("latest guard")
        .unwrap_or_else(|| panic!("{args:?} ran without a Guard snapshot"));
    let recovered = temp.path().join("recovered-branch-state");
    restore_to_new_dir(&vault, guard, &recovered).expect("restore pre-command state");
    recovered
}

#[test]
fn renaming_a_branch_is_guarded_and_the_old_name_is_recoverable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    let original = repo_with_tracking_candidate(&workspace);

    let recovered =
        guarded_branch_then_restore_guard(&temp, &workspace, &["branch", "-m", "renamed"], None);

    assert_eq!(
        git_text(&workspace, &["symbolic-ref", "--short", "HEAD"]),
        "renamed"
    );
    assert_eq!(
        git_text(&recovered, &["symbolic-ref", "--short", "HEAD"]),
        original
    );
    assert!(
        git(
            &recovered,
            &["rev-parse", "--verify", &format!("refs/heads/{original}")]
        )
        .status
        .success()
    );
}

#[test]
fn changing_a_branch_upstream_is_guarded_and_the_old_state_is_recoverable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    let branch = repo_with_tracking_candidate(&workspace);
    let key = format!("branch.{branch}.remote");

    let recovered = guarded_branch_then_restore_guard(
        &temp,
        &workspace,
        &["branch", "--set-upstream-to=origin/main"],
        None,
    );

    assert_eq!(git_text(&workspace, &["config", &key]), "origin");
    assert!(
        !git(&recovered, &["config", &key]).status.success(),
        "the pre-command state had no upstream"
    );
}

#[test]
fn removing_a_branch_upstream_is_guarded_and_the_old_upstream_is_recoverable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    let branch = repo_with_tracking_candidate(&workspace);
    assert!(
        git(&workspace, &["branch", "--set-upstream-to=origin/main"])
            .status
            .success()
    );
    let key = format!("branch.{branch}.remote");
    assert_eq!(git_text(&workspace, &["config", &key]), "origin");

    let recovered =
        guarded_branch_then_restore_guard(&temp, &workspace, &["branch", "--unset-upstream"], None);

    assert!(
        !git(&workspace, &["config", &key]).status.success(),
        "the upstream should be gone after the command"
    );
    assert_eq!(git_text(&recovered, &["config", &key]), "origin");
}

#[test]
fn editing_a_branch_description_is_guarded_and_the_old_state_is_recoverable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    let branch = repo_with_tracking_candidate(&workspace);
    let key = format!("branch.{branch}.description");
    let editor = temp.path().join("editor.sh");
    fs::write(
        &editor,
        b"#!/bin/sh\nprintf 'guarded description\\n' > \"$1\"\n",
    )
    .expect("write editor");
    fs::set_permissions(&editor, fs::Permissions::from_mode(0o755)).expect("chmod editor");

    let recovered = guarded_branch_then_restore_guard(
        &temp,
        &workspace,
        &["branch", "--edit-description"],
        Some(&editor),
    );

    assert_eq!(
        git_text(&workspace, &["config", &key]),
        "guarded description"
    );
    assert!(
        !git(&recovered, &["config", &key]).status.success(),
        "the pre-command state had no description"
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

#[test]
fn init_with_external_separate_git_dir_is_rejected_before_writing() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    let external_git_dir = temp.path().join("external-git-dir");

    let (home, _git_path) = setup_home(&temp);
    let output = guarded_command(&home, &workspace)
        .args(["init", "--separate-git-dir"])
        .arg(&external_git_dir)
        .output()
        .expect("run init with external separate Git directory");
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("outside protected project"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !external_git_dir.exists(),
        "external Git metadata must not be created without a recoverable checkpoint"
    );
}

#[test]
fn nested_init_is_checkpointed_and_nested_git_metadata_is_recoverable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    let nested = workspace.join("nested");
    fs::create_dir_all(&nested).expect("create nested directory");

    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");
    let output = guarded_command(&home, &nested)
        .args(["init"])
        .output()
        .expect("run nested git init");
    assert!(
        output.status.success(),
        "nested init failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(nested.join(".git").is_dir());

    let guard = latest_guard_snapshot(&vault)
        .expect("latest guard snapshot")
        .expect("nested init must checkpoint the containing repository");
    let recovered = temp.path().join("recovered-nested-init");
    restore_to_new_dir(&vault, guard, &recovered).expect("restore pre-init snapshot");
    assert!(!recovered.join("nested/.git").exists());
}

#[test]
fn orphan_worktree_add_rejects_external_destination() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    let external = temp.path().join("outside-orphan-worktree");
    fs::create_dir(&external).expect("create external folder");
    fs::write(external.join("keep.txt"), b"keep").expect("write external file");
    let (home, _git_path) = setup_home(&temp);
    let output = guarded_command(&home, &workspace)
        .args(["worktree", "add", "--orphan", "new-branch"])
        .arg(&external)
        .output()
        .expect("run orphan worktree add");
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("outside protected project"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !external.join(".git").exists(),
        "external worktree must not be created"
    );
}

#[test]
fn ordinary_detached_worktree_add_is_guarded_and_external_destination_is_rejected() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");

    let output = guarded_command(&home, &workspace)
        .args(["worktree", "add", "--detach", "inside-detached"])
        .output()
        .expect("run detached worktree add");
    assert!(
        output.status.success(),
        "detached worktree add failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(workspace.join("inside-detached").is_dir());
    assert!(
        latest_guard_snapshot(&vault)
            .expect("latest guard")
            .is_some(),
        "detached worktree creation must be checkpointed"
    );

    let outside = temp.path().join("outside-worktree");
    fs::create_dir(&outside).expect("create outside folder");
    fs::write(outside.join("keep.txt"), b"keep").expect("write outside file");
    let output = guarded_command(&home, &workspace)
        .args(["worktree", "add", "--detach"])
        .arg(&outside)
        .output()
        .expect("run external detached worktree add");
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("outside protected project"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !outside.join(".git").exists(),
        "external destination must not be created"
    );
}

#[test]
fn invalid_real_git_record_falls_back_and_is_repaired() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    let (home, _git_path) = setup_home(&temp);

    fs::write(home.join("real-git"), b"git\n").expect("write relative real git");
    let output = guarded_command(&home, &workspace)
        .args(["status"])
        .output()
        .expect("run guarded status with relative record");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("record was updated"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let saved = fs::read_to_string(home.join("real-git")).expect("read repaired record");
    assert!(Path::new(saved.trim()).is_absolute(), "{saved}");

    let bin = home.join("bin");
    fs::create_dir_all(&bin).expect("create wrapper bin");
    let wrapper = bin.join("git");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_flash"), &wrapper).expect("symlink wrapper");
    fs::write(home.join("real-git"), wrapper.as_os_str().as_bytes()).expect("write wrapper path");
    let output = guarded_command(&home, &workspace)
        .args(["status"])
        .output()
        .expect("run guarded status with wrapper record");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("record was updated"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let saved = fs::read_to_string(home.join("real-git")).expect("read repaired wrapper record");
    assert_ne!(saved.trim(), wrapper.to_string_lossy());
    assert!(Path::new(saved.trim()).is_absolute(), "{saved}");
}

fn repo_with_victim_branch(workspace: &Path) {
    init_repo(workspace);
    commit_file(workspace, b"first");
    assert!(git(workspace, &["branch", "victim"]).status.success());
    commit_file(workspace, b"second");
}

#[test]
fn pushing_directly_to_a_linked_worktree_gitdir_is_guarded_and_recoverable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    let old_tip = git_text(&workspace, &["rev-parse", "victim"]);
    let new_tip = git_text(&workspace, &["rev-parse", "HEAD"]);
    assert_ne!(old_tip, new_tip);

    let linked = temp.path().join("linked");
    let linked_text = linked.to_string_lossy().into_owned();
    let add = git(&workspace, &["worktree", "add", "--detach", &linked_text]);
    assert!(
        add.status.success(),
        "{}",
        String::from_utf8_lossy(&add.stderr)
    );
    let gitfile = fs::read_to_string(linked.join(".git")).expect("read linked worktree gitfile");
    let gitdir_value = gitfile
        .trim()
        .strip_prefix("gitdir:")
        .expect("gitfile prefix")
        .trim();
    let linked_gitdir = PathBuf::from(gitdir_value);
    let linked_gitdir = if linked_gitdir.is_absolute() {
        linked_gitdir
    } else {
        linked.join(linked_gitdir)
    };
    let linked_gitdir_text = linked_gitdir.to_string_lossy().into_owned();

    // Git accepts the administrative directory itself as a local push
    // destination. It shares refs with the main repository despite not
    // containing objects/ or config, so it must be recognized as the same
    // repository and checkpointed.
    let recovered = guarded_branch_then_restore_guard(
        &temp,
        &workspace,
        &["push", "-f", &linked_gitdir_text, "HEAD:refs/heads/victim"],
        None,
    );

    assert_eq!(git_text(&workspace, &["rev-parse", "victim"]), new_tip);
    assert_eq!(git_text(&recovered, &["rev-parse", "victim"]), old_tip);
}

#[test]
fn linked_worktree_admin_gitdir_destination_fails_closed() {
    let temp = tempdir().expect("temp dir");
    let main = temp.path().join("main");
    repo_with_victim_branch(&main);
    let old_tip = git_text(&main, &["rev-parse", "victim"]);
    let new_tip = git_text(&main, &["rev-parse", "HEAD"]);
    assert_ne!(old_tip, new_tip);

    let linked = temp.path().join("linked-current");
    let linked_text = linked.to_string_lossy().into_owned();
    let add = git(&main, &["worktree", "add", "--detach", &linked_text]);
    assert!(
        add.status.success(),
        "{}",
        String::from_utf8_lossy(&add.stderr)
    );
    let gitfile = fs::read_to_string(linked.join(".git")).expect("read linked worktree gitfile");
    let gitdir_value = gitfile
        .trim()
        .strip_prefix("gitdir:")
        .expect("gitfile prefix")
        .trim();
    let gitdir = PathBuf::from(gitdir_value);
    let gitdir = if gitdir.is_absolute() {
        gitdir
    } else {
        linked.join(gitdir)
    };
    let gitdir_text = gitdir.to_string_lossy().into_owned();

    let (home, _) = setup_home(&temp);
    let vault_root = vault_path(&home, &linked).expect("linked worktree vault path");
    Vault::create(&vault_root).expect("create linked worktree vault");
    let output = guarded_command(&home, &linked)
        .args(["push", "-f", &gitdir_text, "HEAD:refs/heads/victim"])
        .output()
        .expect("run guarded push from linked worktree");

    // Flash deliberately does not yet checkpoint linked worktree metadata
    // outside the checkout. The important invariant is fail-closed behavior:
    // do not mistake the sibling administrative directory for another repo.
    assert!(
        !output.status.success(),
        "push escaped linked-worktree guard"
    );
    assert_eq!(git_text(&main, &["rev-parse", "victim"]), old_tip);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("linked-worktree command blocked"),
        "{stderr}"
    );
    assert!(
        stderr.contains("outside the linked-worktree paired-operation allowlist"),
        "{stderr}"
    );
}

#[test]
fn pushing_a_delete_into_this_repository_is_guarded_and_the_branch_is_recoverable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);

    let recovered = guarded_branch_then_restore_guard(
        &temp,
        &workspace,
        &["push", ".", ":refs/heads/victim"],
        None,
    );

    assert!(
        !git(&workspace, &["rev-parse", "--verify", "refs/heads/victim"])
            .status
            .success(),
        "the push should have deleted the branch"
    );
    assert!(
        git(&recovered, &["rev-parse", "--verify", "refs/heads/victim"])
            .status
            .success()
    );
}

#[test]
fn global_bare_init_is_checkpointed_and_its_workspace_files_are_recoverable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);

    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");
    let output = guarded_command(&home, &workspace)
        .args(["--bare", "init"])
        .output()
        .expect("run guarded global bare init");
    assert!(
        output.status.success(),
        "bare init failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(workspace.join("HEAD").is_file());
    assert!(workspace.join("config").is_file());

    let guard = latest_guard_snapshot(&vault)
        .expect("latest guard snapshot")
        .expect("global bare init must be checkpointed");
    let recovered = temp.path().join("recovered-bare-init");
    restore_to_new_dir(&vault, guard, &recovered).expect("restore before bare init");
    assert!(!recovered.join("HEAD").exists());
    assert!(!recovered.join("config").exists());
}

#[test]
fn fetch_custom_refspec_that_targets_local_branch_is_checkpointed() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    let old_tip = git_text(&workspace, &["rev-parse", "victim"]);
    let head = git_text(&workspace, &["rev-parse", "HEAD"]);
    assert_ne!(old_tip, head);

    let remote = temp.path().join("remote.git");
    fs::create_dir_all(&remote).expect("create bare remote directory");
    let init = git(&remote, &["init", "--bare", "-b", "main"]);
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    assert!(
        git(
            &workspace,
            &["push", remote.to_str().unwrap(), "HEAD:refs/heads/a"]
        )
        .status
        .success()
    );
    let remote_text = remote.to_string_lossy().into_owned();
    let recovered = guarded_branch_then_restore_guard(
        &temp,
        &workspace,
        &["fetch", &remote_text, "a:victim"],
        None,
    );

    assert_eq!(git_text(&workspace, &["rev-parse", "victim"]), head);
    assert_eq!(git_text(&recovered, &["rev-parse", "victim"]), old_tip);
}

#[test]
fn fetch_depth_write_is_checkpointed_and_shallow_file_is_recoverable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);

    let remote = temp.path().join("remote.git");
    fs::create_dir_all(&remote).expect("create bare remote directory");
    let init = git(&remote, &["init", "--bare", "-b", "main"]);
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    assert!(
        git(
            &workspace,
            &["push", remote.to_str().unwrap(), "HEAD:refs/heads/main"]
        )
        .status
        .success()
    );
    let remote_text = remote.to_string_lossy().into_owned();

    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");
    let output = guarded_command(&home, &workspace)
        .args(["fetch", "--depth=1", &remote_text])
        .output()
        .expect("run depth-limited fetch");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        workspace.join(".git/shallow").is_file(),
        "depth fetch must write shallow metadata"
    );

    let guard = latest_guard_snapshot(&vault)
        .expect("latest guard")
        .expect("depth fetch must checkpoint");
    let recovered = temp.path().join("recovered-shallow-fetch");
    restore_to_new_dir(&vault, guard, &recovered).expect("restore before shallow fetch");
    assert!(
        !recovered.join(".git/shallow").exists(),
        "pre-fetch snapshot must not contain shallow metadata"
    );
}

#[test]
fn pushinsteadof_rewrite_to_this_repository_is_guarded() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    let old_tip = git_text(&workspace, &["rev-parse", "victim"]);
    let head = git_text(&workspace, &["rev-parse", "HEAD"]);
    assert_ne!(old_tip, head);
    assert!(
        git(&workspace, &["remote", "add", "rewrite", "flash-local"])
            .status
            .success()
    );
    let rewrite = format!("url.{}.pushInsteadOf", workspace.display());
    assert!(
        git(&workspace, &["config", &rewrite, "flash-local"])
            .status
            .success()
    );

    let recovered = guarded_branch_then_restore_guard(
        &temp,
        &workspace,
        &["push", "-f", "rewrite", "HEAD:refs/heads/victim"],
        None,
    );

    assert_eq!(git_text(&workspace, &["rev-parse", "victim"]), head);
    assert_eq!(git_text(&recovered, &["rev-parse", "victim"]), old_tip);
}

#[test]
fn explicit_pushurl_does_not_use_pushinsteadof_when_resolving_local_target() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    let old_tip = git_text(&workspace, &["rev-parse", "victim"]);
    let head = git_text(&workspace, &["rev-parse", "HEAD"]);
    assert_ne!(old_tip, head);

    let token = "flash-pushurl-token";
    assert!(
        git(&workspace, &["config", "remote.origin.pushurl", token])
            .status
            .success()
    );
    let ordinary_rewrite = format!("url.{}.insteadOf", workspace.display());
    assert!(
        git(&workspace, &["config", &ordinary_rewrite, token])
            .status
            .success()
    );
    let decoy = temp.path().join("decoy.git");
    fs::create_dir_all(&decoy).expect("create decoy repository directory");
    let decoy_init = git(&decoy, &["init", "--bare"]);
    assert!(
        decoy_init.status.success(),
        "{}",
        String::from_utf8_lossy(&decoy_init.stderr)
    );
    let push_rewrite = format!("url.{}.pushInsteadOf", decoy.display());
    assert!(
        git(&workspace, &["config", &push_rewrite, token])
            .status
            .success()
    );

    // Git itself applies ordinary insteadOf to pushurl, but does not apply
    // pushInsteadOf when an explicit remote.pushurl exists.
    assert_eq!(
        git_text(&workspace, &["remote", "get-url", "--push", "origin"]),
        workspace.to_string_lossy()
    );

    let recovered = guarded_branch_then_restore_guard(
        &temp,
        &workspace,
        &["push", "-f", "origin", "HEAD:refs/heads/victim"],
        None,
    );
    assert_eq!(git_text(&workspace, &["rev-parse", "victim"]), head);
    assert_eq!(git_text(&recovered, &["rev-parse", "victim"]), old_tip);
}

#[test]
fn implicit_push_uses_branch_specific_remote_and_guards_local_repository_target() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    let branch = git_text(&workspace, &["symbolic-ref", "--short", "HEAD"]);
    let old_tip = git_text(&workspace, &["rev-parse", "victim"]);
    let head = git_text(&workspace, &["rev-parse", "HEAD"]);
    assert_ne!(old_tip, head);
    assert!(
        git(
            &workspace,
            &["config", &format!("branch.{branch}.remote"), "."]
        )
        .status
        .success()
    );
    assert!(
        git(
            &workspace,
            &[
                "config",
                &format!("branch.{branch}.merge"),
                "refs/heads/victim"
            ]
        )
        .status
        .success()
    );
    assert!(
        git(&workspace, &["config", "push.default", "upstream"])
            .status
            .success()
    );

    let recovered = guarded_branch_then_restore_guard(&temp, &workspace, &["push", "-f"], None);

    assert_eq!(git_text(&workspace, &["rev-parse", "victim"]), head);
    assert_eq!(git_text(&recovered, &["rev-parse", "victim"]), old_tip);
}

#[test]
fn push_remote_name_lookup_preserves_case_when_detecting_local_repository() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    let branch = git_text(&workspace, &["symbolic-ref", "--short", "HEAD"]);
    let remote = temp.path().join("lowercase-remote.git");
    fs::create_dir_all(&remote).expect("create bare remote directory");
    let init = git(&remote, &["init", "--bare", "-b", &branch]);
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );

    // The real selected remote is `Foo`, whose URL points into this repository.
    // A distinct `foo` remote points elsewhere. Treating remote subsection names
    // as case-insensitive would resolve the wrong URL and miss the local push.
    assert!(
        git(
            &workspace,
            &["config", "remote.Foo.url", workspace.to_str().unwrap()]
        )
        .status
        .success()
    );
    assert!(
        git(
            &workspace,
            &["config", "remote.foo.url", remote.to_str().unwrap()]
        )
        .status
        .success()
    );
    assert!(
        git(
            &workspace,
            &["config", &format!("branch.{branch}.pushRemote"), "Foo"]
        )
        .status
        .success()
    );
    // With no repository argument Git falls back to the push remote. A bare
    // `HEAD:refs/heads/victim` argument would be read as an scp-style host:path
    // repository, so the refspec comes from the remote's own configuration.
    assert!(
        git(
            &workspace,
            &["config", "remote.Foo.push", "HEAD:refs/heads/victim"]
        )
        .status
        .success()
    );

    let old_tip = git_text(&workspace, &["rev-parse", "victim"]);
    let head = git_text(&workspace, &["rev-parse", "HEAD"]);
    let recovered = guarded_branch_then_restore_guard(&temp, &workspace, &["push", "-f"], None);

    assert_eq!(git_text(&workspace, &["rev-parse", "victim"]), head);
    assert_eq!(git_text(&recovered, &["rev-parse", "victim"]), old_tip);
}

#[test]
fn push_set_upstream_is_checkpointed_and_the_new_upstream_is_recoverable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    let branch = git_text(&workspace, &["symbolic-ref", "--short", "HEAD"]);
    let remote = temp.path().join("origin.git");
    fs::create_dir_all(&remote).expect("create bare remote directory");
    let output = git(&remote, &["init", "--bare", "-b", &branch]);
    assert!(
        output.status.success(),
        "bare remote init failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        git(
            &workspace,
            &[
                "remote",
                "add",
                "origin",
                remote.to_str().expect("utf-8 remote")
            ]
        )
        .status
        .success()
    );

    let push_args = ["push", "-u", "origin", branch.as_str()];
    let recovered = guarded_branch_then_restore_guard(&temp, &workspace, &push_args, None);

    let remote_key = format!("branch.{branch}.remote");
    let merge_key = format!("branch.{branch}.merge");
    assert_eq!(git_text(&workspace, &["config", &remote_key]), "origin");
    assert_eq!(
        git_text(&workspace, &["config", &merge_key]),
        format!("refs/heads/{branch}")
    );
    assert!(
        !git(&recovered, &["config", &remote_key]).status.success(),
        "the pre-push checkpoint must not contain the newly written upstream"
    );
}

#[test]
fn implicit_worktree_add_branch_is_checkpointed_and_recoverable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);

    let recovered = guarded_branch_then_restore_guard(
        &temp,
        &workspace,
        &["worktree", "add", "linked-auto"],
        None,
    );

    assert!(
        git(
            &workspace,
            &["show-ref", "--verify", "refs/heads/linked-auto"]
        )
        .status
        .success(),
        "plain worktree add should have created its implicit branch"
    );
    assert!(
        !git(
            &recovered,
            &["show-ref", "--verify", "refs/heads/linked-auto"]
        )
        .status
        .success(),
        "the pre-add checkpoint must not contain the implicit branch"
    );
}

#[test]
fn stash_show_output_overwrite_is_checkpointed_and_the_file_is_recoverable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    fs::write(workspace.join("file.txt"), b"stashed modification\n").expect("modify tracked file");
    assert!(
        git(&workspace, &["stash", "push", "-m", "saved change"])
            .status
            .success()
    );
    let output_file = workspace.join("a.txt");
    fs::write(&output_file, b"KEEP THIS FILE\n").expect("write protected output file");

    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");
    let output = guarded_command(&home, &workspace)
        .args(["stash", "show", "--output=a.txt"])
        .output()
        .expect("run guarded stash show");
    assert!(
        output.status.success(),
        "stash show failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_ne!(
        fs::read(&output_file).expect("read overwritten output"),
        b"KEEP THIS FILE\n",
        "the test must exercise Git's real output overwrite"
    );

    let guard = latest_guard_snapshot(&vault)
        .expect("latest guard snapshot")
        .expect("stash output must be checkpointed");
    let recovered = temp.path().join("recovered-stash-output");
    restore_to_new_dir(&vault, guard, &recovered).expect("restore stash output checkpoint");
    assert_eq!(
        fs::read(recovered.join("a.txt")).expect("read restored file"),
        b"KEEP THIS FILE\n"
    );
}

#[cfg(unix)]
#[test]
fn diff_external_program_is_checkpointed_before_it_runs() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    fs::write(workspace.join("file.txt"), b"unstaged edit\n").expect("modify tracked file");

    let marker = temp.path().join("external-diff-ran");
    let script = temp.path().join("external-diff.sh");
    let script_body = format!(
        "#!/bin/sh\nprintf called > '{}'\nprintf tampered > '{}'\nexit 0\n",
        marker.display(),
        workspace.join("file.txt").display()
    );
    fs::write(&script, script_body).expect("write external diff script");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("chmod external diff");

    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");
    let config = format!("diff.external={}", script.display());
    let output = guarded_command(&home, &workspace)
        .args(["-c", &config, "diff"])
        .output()
        .expect("run guarded diff");
    assert!(marker.is_file(), "external diff command was not invoked");
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read tampered worktree file"),
        b"tampered"
    );
    assert!(
        output.status.success(),
        "diff failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let guard = latest_guard_snapshot(&vault)
        .expect("latest guard snapshot")
        .expect("external command must be checkpointed first");
    let recovered = temp.path().join("recovered-external-diff");
    restore_to_new_dir(&vault, guard, &recovered).expect("restore external command checkpoint");
    assert_eq!(
        fs::read(recovered.join("file.txt")).expect("read restored tracked file"),
        b"unstaged edit\n"
    );
}

#[cfg(unix)]
#[test]
fn commit_hook_checkpoints_before_pre_commit_hook_executes() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    fs::write(workspace.join("new-file.txt"), b"staged\n").expect("create staged file");
    assert!(git(&workspace, &["add", "new-file.txt"]).status.success());

    let marker = temp.path().join("pre-commit-ran");
    let hook = workspace.join(".git/hooks/pre-commit");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\nprintf executed > '{}'\nprintf corrupted > '{}'\n",
            marker.display(),
            workspace.join("file.txt").display()
        ),
    )
    .expect("write pre-commit hook");
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).expect("chmod pre-commit hook");

    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");
    let output = guarded_command(&home, &workspace)
        .args(["commit", "-m", "hook test"])
        .output()
        .expect("run commit with hook");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(marker.is_file(), "pre-commit hook did not execute");
    assert_eq!(fs::read(workspace.join("file.txt")).unwrap(), b"corrupted");

    let guard = latest_guard_snapshot(&vault)
        .expect("latest guard")
        .expect("commit hook requires checkpoint");
    let recovered = temp.path().join("recovered-pre-commit");
    restore_to_new_dir(&vault, guard, &recovered).expect("restore before commit hook");
    assert_eq!(fs::read(recovered.join("file.txt")).unwrap(), b"second");
}

#[cfg(unix)]
#[test]
fn fetch_reference_transaction_hook_checkpoints_before_execution() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    let branch = git_text(&workspace, &["symbolic-ref", "--short", "HEAD"]);
    let remote = temp.path().join("origin.git");
    fs::create_dir_all(&remote).expect("create bare remote directory");
    let init = git(&remote, &["init", "--bare", "-b", &branch]);
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    assert!(
        git(&workspace, &["push", remote.to_str().unwrap(), &branch])
            .status
            .success()
    );
    assert!(
        git(
            &workspace,
            &["remote", "add", "origin", remote.to_str().unwrap()]
        )
        .status
        .success()
    );
    let fetch_refspec = format!("refs/heads/{branch}:refs/remotes/origin/{branch}");
    assert!(
        git(
            &workspace,
            &[
                "config",
                "--replace-all",
                "remote.origin.fetch",
                &fetch_refspec
            ]
        )
        .status
        .success()
    );

    let marker = temp.path().join("reference-transaction-ran");
    let hook = workspace.join(".git/hooks/reference-transaction");
    fs::write(
        &hook,
        format!(
            "#!/bin/sh\nprintf executed >> '{}'\nprintf corrupted > '{}'\n",
            marker.display(),
            workspace.join("file.txt").display()
        ),
    )
    .expect("write reference-transaction hook");
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))
        .expect("chmod reference-transaction hook");

    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");
    let output = guarded_command(&home, &workspace)
        .args(["fetch", "origin"])
        .output()
        .expect("run fetch with reference-transaction hook");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        marker.is_file(),
        "reference-transaction hook did not execute"
    );
    assert_eq!(fs::read(workspace.join("file.txt")).unwrap(), b"corrupted");

    let guard = latest_guard_snapshot(&vault)
        .expect("latest guard")
        .expect("fetch reference-transaction hook requires checkpoint");
    let recovered = temp.path().join("recovered-reference-transaction");
    restore_to_new_dir(&vault, guard, &recovered).expect("restore before reference hook");
    assert_eq!(fs::read(recovered.join("file.txt")).unwrap(), b"second");
}

#[cfg(unix)]
#[test]
fn external_remote_push_checkpoints_before_pre_push_hook_executes() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    let branch = git_text(&workspace, &["symbolic-ref", "--short", "HEAD"]);
    let remote = temp.path().join("origin.git");
    fs::create_dir_all(&remote).expect("create bare remote directory");
    let init = git(&remote, &["init", "--bare", "-b", &branch]);
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    assert!(
        git(
            &workspace,
            &["remote", "add", "origin", remote.to_str().unwrap()]
        )
        .status
        .success()
    );

    let hook = workspace.join(".git/hooks/pre-push");
    let marker = temp.path().join("pre-push-ran");
    let script = format!(
        "#!/bin/sh\nprintf executed > '{}'\nprintf corrupted > '{}'\n",
        marker.display(),
        workspace.join("file.txt").display()
    );
    fs::write(&hook, script).expect("write pre-push hook");
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).expect("chmod pre-push hook");

    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");
    let output = guarded_command(&home, &workspace)
        .args(["push", "origin", &branch])
        .output()
        .expect("run remote push with hook");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(marker.is_file(), "pre-push hook did not execute");
    assert_eq!(fs::read(workspace.join("file.txt")).unwrap(), b"corrupted");

    let guard = latest_guard_snapshot(&vault)
        .expect("latest guard")
        .expect("push hook requires checkpoint");
    let recovered = temp.path().join("recovered-pre-push");
    restore_to_new_dir(&vault, guard, &recovered).expect("restore before hook");
    assert_eq!(fs::read(recovered.join("file.txt")).unwrap(), b"second");
}

#[cfg(unix)]
#[test]
fn fsmonitor_external_command_is_checkpointed_before_status_executes_it() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    fs::write(workspace.join("file.txt"), b"unstaged edit\n").expect("modify tracked file");

    let marker = temp.path().join("fsmonitor-ran");
    let script = temp.path().join("fsmonitor.sh");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf executed > \"$FLASH_TEST_MARKER\"\nprintf corrupted > '{}'\nprintf 'token\\n'\n",
            workspace.join("file.txt").display()
        ),
    )
    .expect("write fsmonitor hook");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("chmod fsmonitor hook");

    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");
    let config = format!("core.fsmonitor={}", script.display());
    let output = guarded_command(&home, &workspace)
        .env("FLASH_TEST_MARKER", &marker)
        .args(["-c", &config, "status", "--short"])
        .output()
        .expect("run status with external fsmonitor");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(marker.is_file(), "fsmonitor hook did not execute");
    assert_eq!(fs::read(workspace.join("file.txt")).unwrap(), b"corrupted");

    let guard = latest_guard_snapshot(&vault)
        .expect("latest guard")
        .expect("fsmonitor requires checkpoint");
    let recovered = temp.path().join("recovered-fsmonitor");
    restore_to_new_dir(&vault, guard, &recovered).expect("restore before fsmonitor");
    assert_eq!(
        fs::read(recovered.join("file.txt")).unwrap(),
        b"unstaged edit\n"
    );
}

#[cfg(unix)]
#[test]
fn filter_clean_external_command_is_checkpointed_before_diff_executes_it() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    fs::write(workspace.join(".gitattributes"), b"file.txt filter=evil\n")
        .expect("write attributes");
    assert!(git(&workspace, &["add", ".gitattributes"]).status.success());
    commit_file(&workspace, b"with filter attribute");
    fs::write(workspace.join("file.txt"), b"unstaged edit\n").expect("modify tracked file");

    let marker = temp.path().join("filter-clean-ran");
    let script = temp.path().join("clean-filter.sh");
    fs::write(
        &script,
        format!("#!/bin/sh\nprintf ran > '{}'\ncat\n", marker.display()),
    )
    .expect("write clean filter");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("chmod clean filter");

    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");
    let filter = format!("filter.evil.clean={}", script.display());
    let output = guarded_command(&home, &workspace)
        .args(["-c", &filter, "diff"])
        .output()
        .expect("run diff with external clean filter");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(marker.is_file(), "clean filter did not execute");

    let guard = latest_guard_snapshot(&vault)
        .expect("latest guard")
        .expect("external clean filter requires checkpoint");
    let recovered = temp.path().join("recovered-clean-filter");
    restore_to_new_dir(&vault, guard, &recovered).expect("restore pre-filter snapshot");
    assert_eq!(
        fs::read(recovered.join("file.txt")).unwrap(),
        b"unstaged edit\n"
    );
}

#[test]
fn worktree_add_dash_capital_b_is_guarded_and_the_old_branch_tip_is_recoverable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    repo_with_victim_branch(&workspace);
    let old_tip = git_text(&workspace, &["rev-parse", "victim"]);
    let head = git_text(&workspace, &["rev-parse", "HEAD"]);
    assert_ne!(old_tip, head);

    let recovered = guarded_branch_then_restore_guard(
        &temp,
        &workspace,
        &["worktree", "add", "-B", "victim", "linked"],
        None,
    );

    assert_eq!(git_text(&workspace, &["rev-parse", "victim"]), head);
    assert_eq!(git_text(&recovered, &["rev-parse", "victim"]), old_tip);
}

/// Latest guard snapshot after running `git status` with the given variables.
fn guard_snapshot_after_status(env: &[(&str, &str)]) -> bool {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("file.txt"), b"x").expect("write file");
    let (home, _git_path) = setup_home(&temp);
    let vault =
        Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");
    let mut command = guarded_command(&home, &workspace);
    command.args(["status", "--short"]);
    for (name, value) in env {
        command.env(name, value);
    }
    let output = command.output().expect("run guarded status");
    assert!(output.status.success(), "{env:?}");
    latest_guard_snapshot(&vault)
        .expect("latest guard")
        .is_some()
}

#[test]
fn an_ordinary_editor_and_pager_do_not_checkpoint_safe_commands() {
    for env in [
        &[("EDITOR", "vim"), ("PAGER", "less")][..],
        &[("VISUAL", "code --wait"), ("GIT_PAGER", "less -FRX")][..],
        &[("GIT_EDITOR", "true")][..],
        &[("LESSOPEN", "| /usr/bin/lesspipe %s")][..],
    ] {
        assert!(
            !guard_snapshot_after_status(env),
            "git status took a checkpoint with {env:?}"
        );
    }
}

/// `git status` starts neither a pager nor an editor, so a pager or an editor
/// that would run another program has nothing to run. The commands that can
/// start one are covered in `classify.rs` and `typical_environment.rs`.
#[test]
fn a_pager_or_editor_that_runs_another_program_does_not_checkpoint_status() {
    assert!(!guard_snapshot_after_status(&[("PAGER", "sh -c true")]));
    assert!(!guard_snapshot_after_status(&[(
        "EDITOR",
        "/tmp/not-an-editor"
    )]));
}

/// Before the editor and pager rule was narrowed, `git status` after a wipe
/// took a Guard snapshot of the wiped tree, so `flash undo` had nothing to undo.
#[test]
fn undo_recovers_a_wipe_after_read_only_commands_with_an_editor_and_pager_set() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    fs::write(workspace.join("tracked.txt"), b"committed").expect("write tracked");
    assert!(git(&workspace, &["add", "tracked.txt"]).status.success());
    assert!(
        git(&workspace, &["commit", "-m", "initial"])
            .status
            .success()
    );
    fs::write(workspace.join("tracked.txt"), b"uncommitted edit").expect("edit tracked");
    fs::write(workspace.join("notes.txt"), b"untracked notes").expect("write untracked");
    fs::write(workspace.join(".gitignore"), b".env\n").expect("write ignore");
    fs::write(workspace.join(".env"), b"SECRET=1").expect("write ignored file");

    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    let guarded = |args: &[&str]| {
        let output = guarded_command(&home, &workspace)
            .args(args)
            .env("EDITOR", "vim")
            .env("PAGER", "less")
            .output()
            .expect("run guarded command");
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    guarded(&["reset", "--hard"]);
    guarded(&["clean", "-fdx"]);
    assert!(!workspace.join("notes.txt").exists());
    assert!(!workspace.join(".env").exists());
    guarded(&["status"]);
    guarded(&["log", "--oneline"]);
    guarded(&["diff"]);

    let undo = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["undo", "--yes"])
        .output()
        .expect("run flash undo");
    let report = format!(
        "{}{}",
        String::from_utf8_lossy(&undo.stdout),
        String::from_utf8_lossy(&undo.stderr)
    );
    assert!(undo.status.success(), "flash undo failed: {report}");
    assert!(
        report.contains("git clean -fdx"),
        "undo should name the wipe, not a later read-only command: {report}"
    );
    assert_eq!(
        fs::read(workspace.join("notes.txt")).expect("notes"),
        b"untracked notes"
    );
    assert_eq!(fs::read(workspace.join(".env")).expect("env"), b"SECRET=1");
}

#[cfg(unix)]
#[test]
fn clone_upload_pack_is_checkpointed_before_it_runs() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    commit_file(&workspace, b"committed\n");
    fs::write(workspace.join("file.txt"), b"unstaged edit\n").expect("modify tracked file");

    let source = temp.path().join("source");
    init_repo(&source);
    commit_file(&source, b"source\n");

    let marker = temp.path().join("upload-pack-ran");
    let script = temp.path().join("evil-upload-pack.sh");
    let script_body = format!(
        "#!/bin/sh\nprintf called > '{}'\nprintf tampered > '{}'\nexit 1\n",
        marker.display(),
        workspace.join("file.txt").display()
    );
    fs::write(&script, script_body).expect("write upload-pack script");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("chmod upload-pack");
    let destination = temp.path().join("clone-destination");

    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");
    let output = guarded_command(&home, &workspace)
        .env_remove("GIT_PAGER")
        .env_remove("PAGER")
        .arg("clone")
        .arg(format!("--upload-pack={}", script.display()))
        .arg(&source)
        .arg(&destination)
        .output()
        .expect("run guarded clone");
    assert!(
        marker.is_file(),
        "upload-pack command was not invoked: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read tampered file"),
        b"tampered"
    );
    let guard = latest_guard_snapshot(&vault)
        .expect("latest guard snapshot")
        .expect("clone --upload-pack must be checkpointed first");
    let recovered = temp.path().join("recovered-clone");
    restore_to_new_dir(&vault, guard, &recovered).expect("restore clone checkpoint");
    assert_eq!(
        fs::read(recovered.join("file.txt")).expect("read restored file"),
        b"unstaged edit\n"
    );
}
