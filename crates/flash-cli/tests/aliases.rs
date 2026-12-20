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
    break_vault(&vault_root);

    let output = guarded_command(&home, &workspace)
        .args(["-c", "alias.reset=status", "reset", "--hard"])
        .output()
        .expect("run guarded git");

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

fn commit_file(workspace: &Path, contents: &[u8]) {
    fs::write(workspace.join("file.txt"), contents).expect("write committed");
    assert!(git(workspace, &["add", "-A"]).status.success());
    assert!(
        git(workspace, &["commit", "-m", "initial"])
            .status
            .success()
    );
}

fn guarded(home: &Path, workspace: &Path, args: &[&str]) -> std::process::Output {
    guarded_command(home, workspace)
        .args(args)
        .output()
        .expect("run guarded git")
}

fn undo(home: &Path, workspace: &Path) {
    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(workspace)
        .env("FLASH_HOME", home)
        .args(["undo", "--yes"])
        .output()
        .expect("run undo");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn quoted_alias_option_is_guarded() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    commit_file(&workspace, b"committed");
    assert!(git(&workspace, &["branch", "victim"]).status.success());
    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");

    let output = guarded(
        &home,
        &workspace,
        &["-c", "alias.x=branch \"--delete\" victim", "x"],
    );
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
fn newline_alias_in_repo_config_is_guarded() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    commit_file(&workspace, b"committed");
    assert!(git(&workspace, &["branch", "victim"]).status.success());
    assert!(
        git(
            &workspace,
            &["config", "alias.x", "branch\n--delete\nvictim"]
        )
        .status
        .success()
    );
    let (home, _git_path) = setup_home(&temp);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    let vault = Vault::create(&vault_root).expect("create vault");

    let output = guarded(&home, &workspace, &["x"]);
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
fn config_env_alias_override_is_guarded_and_undoable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    commit_file(&workspace, b"committed");
    fs::write(workspace.join("file.txt"), b"uncommitted").expect("write uncommitted");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    let output = guarded_command(&home, &workspace)
        .env("WIPE", "reset --hard")
        .args([
            "-c",
            "alias.wipe=status",
            "--config-env=alias.wipe=WIPE",
            "wipe",
        ])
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
    undo(&home, &workspace);
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read restored file"),
        b"uncommitted"
    );
}

#[test]
fn git_config_count_alias_is_guarded_and_undoable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    commit_file(&workspace, b"committed");
    fs::write(workspace.join("file.txt"), b"uncommitted").expect("write uncommitted");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    let output = guarded_command(&home, &workspace)
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "alias.co")
        .env("GIT_CONFIG_VALUE_0", "checkout")
        .args(["co", "--", "."])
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
    undo(&home, &workspace);
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read restored file"),
        b"uncommitted"
    );
}

/// Whether this Git lets `alias.whatchanged` replace the deprecated built-in.
/// Newer Git versions do; Git 2.43 resolves the built-in first and ignores the
/// alias, so the outcome of the test below depends on the Git version in use.
fn git_lets_alias_override_whatchanged(workspace: &Path) -> bool {
    let probe = git(
        workspace,
        &["-c", "alias.whatchanged=version", "whatchanged"],
    );
    String::from_utf8_lossy(&probe.stdout).starts_with("git version")
}

#[test]
fn whatchanged_repo_alias_is_guarded_and_undoable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    commit_file(&workspace, b"committed");
    assert!(
        git(&workspace, &["config", "alias.whatchanged", "checkout"])
            .status
            .success()
    );
    fs::write(workspace.join("file.txt"), b"uncommitted").expect("write uncommitted");
    let (home, _git_path) = setup_home(&temp);
    let vault = vault_path(&home, &workspace).expect("vault path");
    Vault::create(&vault).expect("create vault");
    let overridden = git_lets_alias_override_whatchanged(&workspace);

    let output = guarded(&home, &workspace, &["whatchanged", "--", "."]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    if overridden {
        // The alias runs `checkout -- .`: guarded, destructive and undoable.
        assert_eq!(
            fs::read(workspace.join("file.txt")).expect("read reset file"),
            b"committed"
        );
        undo(&home, &workspace);
    }
    // Without an override Git runs the read-only built-in. Flash still takes
    // a checkpoint (guarding too much is the safe direction) and the file is
    // untouched either way.
    let vault = Vault::open(&vault).expect("open vault");
    assert!(
        latest_guard_snapshot(&vault)
            .expect("read guard snapshot")
            .is_some(),
        "the repository alias for whatchanged must be guarded"
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read restored file"),
        b"uncommitted"
    );
}

#[test]
fn alias_dash_c_global_checkpoints_target_repo() {
    let temp = tempdir().expect("temp dir");
    let repo_a = temp.path().join("a");
    init_repo(&repo_a);
    let repo_b = temp.path().join("b");
    init_repo(&repo_b);
    commit_file(&repo_b, b"committed");
    fs::write(repo_b.join("file.txt"), b"uncommitted").expect("write uncommitted");
    let (home, _git_path) = setup_home(&temp);

    let alias_value = format!("-C {} reset --hard", repo_b.display());
    let output = guarded(
        &home,
        &repo_a,
        &["-c", &format!("alias.evil={alias_value}"), "evil"],
    );
    // Current Git rejects aliases that change repository environment options,
    // but the guard must still resolve the alias and checkpoint the target
    // repository it names rather than the current directory.
    assert!(!output.status.success());
    assert_eq!(
        fs::read(repo_b.join("file.txt")).expect("read unchanged file"),
        b"uncommitted"
    );
    assert!(
        !vault_path(&home, &repo_a).expect("a vault path").exists(),
        "guard must checkpoint the target repository, not the current one"
    );
    let vault_b =
        Vault::open(&vault_path(&home, &repo_b).expect("b vault path")).expect("open target vault");
    let guard = latest_guard_snapshot(&vault_b)
        .expect("latest guard snapshot")
        .expect("target guard snapshot");
    let restored = temp.path().join("restored");
    restore_to_new_dir(&vault_b, guard, &restored).expect("restore target snapshot");
    assert_eq!(
        fs::read(restored.join("file.txt")).expect("read recovered file"),
        b"uncommitted"
    );
}

#[test]
fn shell_alias_is_blocked_fail_closed() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    commit_file(&workspace, b"keep");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    let output = guarded(
        &home,
        &workspace,
        &["-c", "alias.evil=!printf mutated > file.txt", "evil"],
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read unchanged file"),
        b"keep"
    );
}

#[test]
fn deep_alias_chain_is_blocked_fail_closed() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    commit_file(&workspace, b"keep");
    for index in 0..10 {
        assert!(
            git(
                &workspace,
                &[
                    "config",
                    &format!("alias.a{index}"),
                    &format!("a{}", index + 1),
                ],
            )
            .status
            .success()
        );
    }
    assert!(
        git(&workspace, &["config", "alias.a10", "status"])
            .status
            .success()
    );
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    let output = guarded(&home, &workspace, &["a0"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
}

#[test]
fn git_config_parameters_alias_is_guarded_and_undoable() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    init_repo(&workspace);
    commit_file(&workspace, b"committed");
    fs::write(workspace.join("file.txt"), b"uncommitted").expect("write uncommitted");
    let (home, _git_path) = setup_home(&temp);
    Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("create vault");

    let output = guarded_command(&home, &workspace)
        .env("GIT_CONFIG_PARAMETERS", "'alias.co=checkout'")
        .args(["co", "--", "."])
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
    undo(&home, &workspace);
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read restored file"),
        b"uncommitted"
    );
}

#[test]
fn alias_global_git_dir_and_work_tree_select_target_repo() {
    for alias_value in [
        "--git-dir={repo}/.git --work-tree={repo} reset --hard",
        "-C {repo} -c core.worktree={repo} reset --hard",
    ] {
        let temp = tempdir().expect("temp dir");
        let repo_a = temp.path().join("a");
        init_repo(&repo_a);
        let repo_b = temp.path().join("b");
        init_repo(&repo_b);
        commit_file(&repo_b, b"committed");
        fs::write(repo_b.join("file.txt"), b"uncommitted").expect("write uncommitted");
        let (home, _git_path) = setup_home(&temp);

        let expansion = alias_value.replace("{repo}", &repo_b.display().to_string());
        let output = guarded(
            &home,
            &repo_a,
            &["-c", &format!("alias.evil={expansion}"), "evil"],
        );
        assert!(!output.status.success());
        assert!(
            !vault_path(&home, &repo_a).expect("a vault path").exists(),
            "guard must checkpoint the target repository, not the current one"
        );
        let vault_b = Vault::open(&vault_path(&home, &repo_b).expect("b vault path"))
            .expect("open target vault");
        let guard = latest_guard_snapshot(&vault_b)
            .expect("latest guard snapshot")
            .expect("target guard snapshot");
        let restored = temp.path().join("restored");
        restore_to_new_dir(&vault_b, guard, &restored).expect("restore target snapshot");
        assert_eq!(
            fs::read(restored.join("file.txt")).expect("read recovered file"),
            b"uncommitted"
        );
    }
}
