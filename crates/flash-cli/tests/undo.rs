#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use flash_cli::project::vault_path;
use flash_engine::vault::Vault;
use flash_engine::{SnapshotKind, checkpoint};
use tempfile::tempdir;

fn find_git() -> PathBuf {
    let current = fs::canonicalize(env!("CARGO_BIN_EXE_flash")).ok();
    let path = std::env::var_os("PATH").expect("PATH is set");
    for dir in std::env::split_paths(&path) {
        if !dir.is_absolute() {
            continue;
        }
        let candidate = dir.join("git");
        if !candidate.is_file() {
            continue;
        }
        if let Some(current) = &current
            && fs::canonicalize(&candidate).ok().as_ref() == Some(current)
        {
            continue;
        }
        if let Ok(target) = fs::read_link(&candidate)
            && target.file_stem() == Some(OsStr::new("flash"))
        {
            continue;
        }
        return candidate;
    }
    panic!("git not found on PATH");
}

fn git_output(dir: &Path, args: &[&str]) -> std::process::Output {
    let flash_home = dir
        .parent()
        .map(|parent| parent.join("flash-home"))
        .unwrap_or_else(|| dir.join(".flash-home"));
    Command::new(find_git())
        .env("FLASH_HOME", flash_home)
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("run git")
}

fn git(dir: &Path, args: &[&str]) {
    let output = git_output(dir, args);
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

#[test]
fn flash_undo_yes_removes_files_created_by_the_guarded_command() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    git(&workspace, &["config", "user.email", "flash@example.com"]);
    git(&workspace, &["config", "user.name", "Flash Test"]);
    fs::write(workspace.join("file.txt"), b"before").expect("write before");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "initial"]);

    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault = Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: before guarded command".to_string()),
    )
    .expect("guard checkpoint");
    fs::write(workspace.join("created-by-guard.txt"), b"extra").expect("create extra file");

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
    assert!(
        !workspace.join("created-by-guard.txt").exists(),
        "exact undo must remove files created after the guard snapshot"
    );
}

#[test]
fn flash_undo_yes_removes_rebase_state_directory() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    git(&workspace, &["config", "user.email", "flash@example.com"]);
    git(&workspace, &["config", "user.name", "Flash Test"]);
    fs::write(workspace.join("file.txt"), b"base").expect("write base");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "base"]);
    git(&workspace, &["checkout", "-b", "feature"]);
    fs::write(workspace.join("file.txt"), b"feature").expect("write feature");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "feature"]);
    git(&workspace, &["checkout", "main"]);
    fs::write(workspace.join("file.txt"), b"main").expect("write main");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "main"]);
    git(&workspace, &["checkout", "feature"]);

    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault = Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: before rebase".to_string()),
    )
    .expect("guard checkpoint");
    let rebase = git_output(&workspace, &["rebase", "main"]);
    assert!(!rebase.status.success(), "rebase should conflict");
    assert!(workspace.join(".git/rebase-merge").is_dir());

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
    assert!(
        !workspace.join(".git/rebase-merge").exists(),
        "undo left .git/rebase-merge behind"
    );
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read file"),
        b"feature"
    );
    let status = git_output(&workspace, &["status", "--porcelain"]);
    assert!(status.status.success());
    assert!(status.stdout.is_empty(), "working tree should be clean");
}

struct TwoGuards {
    _temp: tempfile::TempDir,
    workspace: PathBuf,
    home: PathBuf,
    reset_guard: String,
}

/// An agent ran `git reset --hard` and then `git clean -fdx` back to back.
fn two_guarded_commands() -> TwoGuards {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    git(&workspace, &["config", "user.email", "flash@example.com"]);
    git(&workspace, &["config", "user.name", "Flash Test"]);
    fs::write(workspace.join("file.txt"), b"committed").expect("write committed");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "initial"]);
    fs::write(workspace.join("file.txt"), b"uncommitted work").expect("write uncommitted");

    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault = Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    let reset_guard = checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: git reset --hard HEAD".to_string()),
    )
    .expect("reset guard")
    .to_hex();
    git(&workspace, &["reset", "--hard", "HEAD"]);
    fs::write(workspace.join("scratch.txt"), b"scratch").expect("write scratch");
    checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: git clean -fdx".to_string()),
    )
    .expect("clean guard");
    fs::remove_file(workspace.join("scratch.txt")).expect("simulate git clean");
    TwoGuards {
        _temp: temp,
        workspace,
        home,
        reset_guard,
    }
}

fn flash(fixture: &TwoGuards, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&fixture.workspace)
        .env("FLASH_HOME", &fixture.home)
        .args(args)
        .output()
        .expect("run flash")
}

#[test]
fn undo_points_at_the_earlier_guarded_command_it_did_not_reverse() {
    let fixture = two_guarded_commands();
    let restore_hint = format!("flash restore {}", fixture.reset_guard);

    let first = flash(&fixture, &["undo", "--yes"]);
    assert!(first.status.success(), "{first:?}");
    let stdout = String::from_utf8_lossy(&first.stdout);
    assert!(stdout.contains("earlier guarded command"), "{stdout}");
    assert!(stdout.contains("guard: git reset --hard HEAD"), "{stdout}");
    assert!(stdout.contains(&restore_hint), "{stdout}");
    assert!(!stdout.contains('\x1b'), "piped output must stay plain");
    assert!(fixture.workspace.join("scratch.txt").exists());
    assert_eq!(
        fs::read(fixture.workspace.join("file.txt")).expect("read file"),
        b"committed",
        "undo reverses only the last guarded command"
    );

    // Running undo again is the natural next move. It must not be a dead end.
    let again = flash(&fixture, &["undo", "--yes"]);
    assert!(again.status.success(), "{again:?}");
    let stdout = String::from_utf8_lossy(&again.stdout);
    assert!(stdout.contains("nothing to undo"), "{stdout}");
    assert!(stdout.contains(&restore_hint), "{stdout}");

    // The advertised command really does bring the lost edit back.
    let restore = flash(&fixture, &["restore", &fixture.reset_guard, "--yes"]);
    assert!(restore.status.success(), "{restore:?}");
    assert_eq!(
        fs::read(fixture.workspace.join("file.txt")).expect("read file"),
        b"uncommitted work"
    );
}

#[test]
fn undo_prints_no_hint_when_there_is_no_earlier_guarded_command() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    fs::write(workspace.join("file.txt"), b"before").expect("write before");
    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault = Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: only one".to_string()),
    )
    .expect("guard checkpoint");
    fs::write(workspace.join("file.txt"), b"after").expect("write after");

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["undo", "--yes"])
        .output()
        .expect("run flash undo");
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("earlier"), "{stdout}");
    assert!(!stdout.contains("flash restore"), "{stdout}");
}

#[test]
fn undo_json_output_is_unchanged_by_the_earlier_guard_hint() {
    let fixture = two_guarded_commands();
    let output = flash(&fixture, &["undo", "--json", "--yes"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    let value: serde_json::Value =
        serde_json::from_str(stdout.trim()).expect("stdout is one JSON object");
    assert_eq!(value["ok"], true);
    assert_eq!(value["nothing_to_undo"], false);
}

#[test]
fn undo_skips_a_no_op_read_only_guard_and_reverses_the_previous_command() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    git(&workspace, &["config", "user.email", "flash@example.com"]);
    git(&workspace, &["config", "user.name", "Flash Test"]);
    fs::write(workspace.join("file.txt"), b"committed").expect("write committed");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "initial"]);
    fs::write(workspace.join("file.txt"), b"uncommitted work").expect("write uncommitted");

    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault = Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: git reset --hard HEAD".to_string()),
    )
    .expect("reset guard");
    git(&workspace, &["reset", "--hard", "HEAD"]);
    // A read-only command guarded because of an external pager (for example
    // GIT_PAGER=cat) captures the post-reset state without changing it.
    checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: git status".to_string()),
    )
    .expect("status guard");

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
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("guard: git reset --hard HEAD"), "{stdout}");
    assert!(stdout.contains("changed nothing"), "{stdout}");
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read file"),
        b"uncommitted work"
    );
}

#[test]
fn undo_reverses_a_reset_after_an_agents_background_reads() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    git(&workspace, &["config", "user.email", "flash@example.com"]);
    git(&workspace, &["config", "user.name", "Flash Test"]);
    fs::write(workspace.join("file.txt"), b"committed").expect("write committed");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "initial"]);
    fs::write(workspace.join("file.txt"), b"uncommitted work").expect("write uncommitted");

    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault = Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    let save = |label: &str| {
        checkpoint(
            &vault,
            &workspace,
            SnapshotKind::Guard,
            Some(label.to_string()),
        )
        .expect("guard");
    };
    save("guard: git reset --hard HEAD");
    git(&workspace, &["reset", "--hard", "HEAD"]);
    // The shapes Claude Code 2.1 runs in the background.
    save(
        "guard: git -c core.askPass= -c core.alternateRefsCommand=f() {\n git --git-dir=\"$1\" for-each-ref --format='%(objectname)'; }; f -c core.fsmonitor= config --includes -z --show-scope --list",
    );
    save("guard: git -c core.fsmonitor= -c core.hooksPath=/dev/null log -n 1000 --name-only -z");
    save("guard: git -c core.fsmonitor= -c core.hooksPath=/dev/null config --includes -z --list");

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["undo", "--yes"])
        .output()
        .expect("run flash undo");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read file"),
        b"uncommitted work",
        "{stdout}"
    );
}

#[test]
fn undo_does_not_skip_a_read_only_guard_that_has_changes_to_restore() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    git(&workspace, &["config", "user.email", "flash@example.com"]);
    git(&workspace, &["config", "user.name", "Flash Test"]);
    fs::write(workspace.join("file.txt"), b"before").expect("write before");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "initial"]);

    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault = Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: git status".to_string()),
    )
    .expect("status guard");
    fs::write(workspace.join("file.txt"), b"after").expect("write after");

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
        b"before"
    );
}

#[test]
fn undo_json_reports_the_skipped_read_only_guard() {
    let temp = tempdir().expect("temp dir");
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create repo");
    git(&workspace, &["init", "-b", "main"]);
    git(&workspace, &["config", "user.email", "flash@example.com"]);
    git(&workspace, &["config", "user.name", "Flash Test"]);
    fs::write(workspace.join("file.txt"), b"committed").expect("write committed");
    git(&workspace, &["add", "-A"]);
    git(&workspace, &["commit", "-m", "initial"]);
    fs::write(workspace.join("file.txt"), b"uncommitted work").expect("write uncommitted");

    let home = temp.path().join("flash-home");
    fs::create_dir_all(&home).expect("create home");
    let vault = Vault::create(&vault_path(&home, &workspace).expect("vault path")).expect("vault");
    checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: git reset --hard HEAD".to_string()),
    )
    .expect("reset guard");
    git(&workspace, &["reset", "--hard", "HEAD"]);
    checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some("guard: git status".to_string()),
    )
    .expect("status guard");

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &home)
        .args(["undo", "--json", "--yes"])
        .output()
        .expect("run flash undo");
    assert!(
        output.status.success(),
        "flash undo failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("undo json output");
    assert_eq!(value["snapshot_label"], "guard: git reset --hard HEAD");
    assert_eq!(value["skipped_snapshot_label"], "guard: git status");
    assert_eq!(
        fs::read(workspace.join("file.txt")).expect("read file"),
        b"uncommitted work"
    );
}
