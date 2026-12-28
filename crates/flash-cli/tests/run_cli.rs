#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use flash_cli::enrolled;
use flash_cli::project::{self, vault_path};
use flash_cli::setup::{SetupPaths, setup_machine, shell_files_for};
use flash_engine::Vault;
use tempfile::tempdir;

fn find_git() -> PathBuf {
    let current = fs::canonicalize(env!("CARGO_BIN_EXE_flash")).ok();
    let path = std::env::var_os("PATH").expect("PATH is set");
    for dir in std::env::split_paths(&path) {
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
    panic!("real git not found on PATH");
}

fn setup_for(temp: &tempfile::TempDir) -> (PathBuf, PathBuf, PathBuf) {
    let home = temp.path().join("home");
    fs::create_dir_all(&home).expect("create home");
    let flash_home = temp.path().join("flash-home");
    let paths = SetupPaths {
        flash_home: flash_home.clone(),
        real_git: find_git(),
        current_exe: PathBuf::from(env!("CARGO_BIN_EXE_flash")),
        shell_files: shell_files_for(&home),
    };
    setup_machine(&paths).expect("setup machine");
    (home, flash_home, temp.path().join("work"))
}

fn flash_run(home: &Path, flash_home: &Path, args: &[&str]) -> std::process::Output {
    let work = home.parent().expect("parent").join("work");
    fs::create_dir_all(&work).expect("create work");
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(work)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_HOME", flash_home)
        .arg("run")
        .arg("--")
        .args(args)
        .output()
        .expect("run flash run")
}

#[test]
fn run_warns_when_the_service_is_not_beating() {
    let temp = tempdir().expect("temp dir");
    let (home, flash_home, work) = setup_for(&temp);
    fs::create_dir_all(&work).expect("create work");
    let init = Command::new(find_git())
        .args(["init", "-q"])
        .current_dir(&work)
        .status()
        .expect("git init");
    assert!(init.success());

    let output = flash_run(&home, &flash_home, &["true"]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(
        stderr.contains("background service is not responding"),
        "{stderr}"
    );
}

#[test]
fn run_sets_path_bash_env_and_flash_home() {
    let temp = tempdir().expect("temp dir");
    let (home, flash_home, _work) = setup_for(&temp);
    let output = flash_run(
        &home,
        &flash_home,
        &[
            "bash",
            "-c",
            "printf '%s\\n' \"$(command -v git)\" \"$BASH_ENV\" \"$FLASH_HOME\"",
        ],
    );
    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 3, "{stdout}");
    assert_eq!(lines[0], flash_home.join("bin/git").display().to_string());
    assert_eq!(lines[1], flash_home.join("env.sh").display().to_string());
    assert_eq!(lines[2], flash_home.display().to_string());

    let sh = flash_run(&home, &flash_home, &["sh", "-c", "command -v git"]);
    assert!(sh.status.success());
    assert_eq!(
        String::from_utf8_lossy(&sh.stdout).trim(),
        flash_home.join("bin/git").display().to_string()
    );
}

#[test]
fn run_dedupes_wrapper_directory_in_path() {
    let temp = tempdir().expect("temp dir");
    let (home, flash_home, _work) = setup_for(&temp);
    let work = home.parent().expect("parent").join("work");
    fs::create_dir_all(&work).expect("create work");
    let bin = flash_home.join("bin");
    let path_env = std::env::join_paths([
        bin.as_path(),
        Path::new("/usr/bin"),
        bin.as_path(),
        Path::new("/bin"),
    ])
    .expect("join PATH");
    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&work)
        .env_clear()
        .env("HOME", &home)
        .env("PATH", path_env)
        .env("FLASH_HOME", &flash_home)
        .args(["run", "--", "sh", "-c", "printf '%s' \"$PATH\""])
        .output()
        .expect("run flash run");
    assert!(output.status.success());
    let path = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        path.matches(&bin.display().to_string()).count(),
        1,
        "{path}"
    );
}

#[test]
fn run_preserves_exit_code_and_arguments() {
    let temp = tempdir().expect("temp dir");
    let (home, flash_home, _work) = setup_for(&temp);
    let code = flash_run(&home, &flash_home, &["sh", "-c", "exit 7"]);
    assert_eq!(code.status.code(), Some(7));

    let args = flash_run(&home, &flash_home, &["printf", "%s|%s\\n", "a b", "c"]);
    assert!(args.status.success());
    assert_eq!(String::from_utf8_lossy(&args.stdout), "a b|c\n");

    let missing = flash_run(&home, &flash_home, &["/nonexistent/flash-test-command"]);
    assert_eq!(missing.status.code(), Some(127));
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("cannot run"),
        "{}",
        String::from_utf8_lossy(&missing.stderr)
    );
}

#[test]
fn run_requires_setup() {
    let temp = tempdir().expect("temp dir");
    let home = temp.path().join("home");
    let flash_home = temp.path().join("missing-flash-home");
    fs::create_dir_all(&home).expect("create home");
    let output = flash_run(&home, &flash_home, &["echo", "hi"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("flash setup"), "{stderr}");
}

#[test]
fn run_requires_the_setup_run_shims() {
    let temp = tempdir().expect("temp dir");
    let (home, flash_home, _work) = setup_for(&temp);
    fs::remove_file(flash_home.join("run-bin/rm")).expect("remove rm shim");
    let output = flash_run(&home, &flash_home, &["echo", "hi"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("flash setup"), "{stderr}");
}

fn flash_run_in(
    workdir: &Path,
    home: &Path,
    flash_home: &Path,
    args: &[&str],
) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(workdir)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_HOME", flash_home)
        .arg("run")
        .arg("--")
        .args(args)
        .output()
        .expect("run flash run")
}

#[test]
fn run_exposes_rm_and_mv_shims() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (home, flash_home, _work) = setup_for(&temp);
    for tool in ["rm", "mv"] {
        let shim = flash_home.join("run-bin").join(tool);
        assert!(
            fs::symlink_metadata(&shim)
                .expect("shim metadata")
                .file_type()
                .is_symlink(),
            "{} must be a symlink",
            shim.display()
        );
        assert_eq!(
            fs::canonicalize(&shim).expect("canonical shim"),
            fs::canonicalize(env!("CARGO_BIN_EXE_flash")).expect("canonical flash")
        );
    }
    let output = flash_run(
        &home,
        &flash_home,
        &["sh", "-c", "command -v rm; command -v mv"],
    );
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 2, "{stdout}");
    assert_eq!(
        lines[0],
        flash_home.join("run-bin/rm").display().to_string()
    );
    assert_eq!(
        lines[1],
        flash_home.join("run-bin/mv").display().to_string()
    );
}

fn enrolled_workspace(temp: &tempfile::TempDir) -> (PathBuf, PathBuf, PathBuf) {
    let (home, flash_home, _work) = setup_for(temp);
    let workspace = temp.path().join("repo");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault_root = vault_path(&flash_home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    project::write_workspace(&vault_root, &workspace).expect("write workspace");
    (home, flash_home, workspace)
}

#[test]
fn run_shims_fail_closed_when_a_recorded_workspace_vault_has_vanished() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (home, flash_home, workspace) = enrolled_workspace(&temp);
    let file = workspace.join("important.txt");
    let moved = workspace.join("moved.txt");
    fs::write(&file, b"keep this file").expect("write file");
    enrolled::refresh(&flash_home, &workspace).expect("write enrolment record");
    let vault = vault_path(&flash_home, &workspace).expect("vault path");
    fs::remove_dir_all(&vault).expect("remove vault");

    let rm = flash_run_in(&workspace, &home, &flash_home, &["rm", "important.txt"]);
    assert!(!rm.status.success(), "rm unexpectedly succeeded");
    assert!(String::from_utf8_lossy(&rm.stderr).contains("vault is missing"));
    assert!(
        file.exists(),
        "rm must not delete the file without a checkpoint"
    );

    let mv = flash_run_in(
        &workspace,
        &home,
        &flash_home,
        &["mv", "important.txt", "moved.txt"],
    );
    assert!(!mv.status.success(), "mv unexpectedly succeeded");
    assert!(String::from_utf8_lossy(&mv.stderr).contains("vault is missing"));
    assert!(
        file.exists(),
        "mv must not move the file without a checkpoint"
    );
    assert!(!moved.exists());
}

#[test]
fn run_shim_checkpoints_rm_and_mv_for_undo() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (home, flash_home, workspace) = enrolled_workspace(&temp);
    let file = workspace.join("keep.txt");
    fs::write(&file, b"keep").expect("write file");
    let rm = flash_run_in(&workspace, &home, &flash_home, &["rm", "keep.txt"]);
    assert!(
        rm.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&rm.stderr)
    );
    assert!(!file.exists());
    let undo = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .args(["undo", "--yes"])
        .output()
        .expect("run undo");
    assert!(
        undo.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&undo.stdout),
        String::from_utf8_lossy(&undo.stderr)
    );
    assert_eq!(fs::read(&file).expect("read restored"), b"keep");

    fs::write(&file, b"move me").expect("write file");
    let mv = flash_run_in(
        &workspace,
        &home,
        &flash_home,
        &["mv", "keep.txt", "moved.txt"],
    );
    assert!(
        mv.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&mv.stderr)
    );
    assert!(!file.exists());
    assert!(workspace.join("moved.txt").exists());
    let undo = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&workspace)
        .env("FLASH_HOME", &flash_home)
        .args(["undo", "--yes"])
        .output()
        .expect("run undo");
    assert!(undo.status.success());
    assert_eq!(fs::read(&file).expect("read restored"), b"move me");
    assert!(!workspace.join("moved.txt").exists());
}

fn flash_undo(workspace: &Path, flash_home: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(workspace)
        .env("FLASH_HOME", flash_home)
        .args(["undo", "--yes"])
        .output()
        .expect("run undo")
}

#[test]
fn run_shim_checkpoints_absolute_rm_from_outside_the_workspace() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (home, flash_home, workspace) = enrolled_workspace(&temp);
    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).expect("create outside directory");
    let removed = workspace.join("absolute-rm.txt");
    fs::write(&removed, b"rm recovery").expect("write rm target");

    let output = flash_run_in(
        &outside,
        &home,
        &flash_home,
        &["rm", removed.to_str().expect("utf-8 path")],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!removed.exists());
    let undo = flash_undo(&workspace, &flash_home);
    assert!(
        undo.status.success(),
        "{}",
        String::from_utf8_lossy(&undo.stderr)
    );
    assert_eq!(
        fs::read(&removed).expect("read restored target"),
        b"rm recovery"
    );
}

#[test]
fn run_shim_checkpoints_absolute_mv_source_from_outside_the_workspace() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (home, flash_home, workspace) = enrolled_workspace(&temp);
    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).expect("create outside directory");
    let source = workspace.join("absolute-mv-source.txt");
    let destination = outside.join("absolute-mv-source.txt");
    fs::write(&source, b"mv source recovery").expect("write source");

    let output = flash_run_in(
        &outside,
        &home,
        &flash_home,
        &[
            "mv",
            source.to_str().expect("utf-8 source"),
            destination.to_str().expect("utf-8 destination"),
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!source.exists());
    assert_eq!(
        fs::read(&destination).expect("read external destination"),
        b"mv source recovery"
    );

    let undo = flash_undo(&workspace, &flash_home);
    assert!(
        undo.status.success(),
        "{}",
        String::from_utf8_lossy(&undo.stderr)
    );
    assert_eq!(
        fs::read(&source).expect("read restored source"),
        b"mv source recovery"
    );
    // Undo restores the enrolled workspace, not side effects outside it.
    assert_eq!(
        fs::read(&destination).expect("read external destination"),
        b"mv source recovery"
    );
}

#[test]
fn run_shim_checkpoints_absolute_mv_destination_from_outside_the_workspace() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (home, flash_home, workspace) = enrolled_workspace(&temp);
    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).expect("create outside directory");
    let source = outside.join("absolute-mv-destination.txt");
    let destination = workspace.join("absolute-mv-destination.txt");
    fs::write(&source, b"mv destination recovery").expect("write source");
    let vault_root = vault_path(&flash_home, &workspace).expect("vault path");
    let vault = Vault::open(&vault_root).expect("open enrolled vault");
    let head_before = vault.read_head().expect("read HEAD before external move");

    let output = flash_run_in(
        &outside,
        &home,
        &flash_home,
        &[
            "mv",
            source.to_str().expect("utf-8 source"),
            destination.to_str().expect("utf-8 destination"),
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!source.exists());
    assert!(destination.exists());
    let head_after = vault
        .read_head()
        .expect("read HEAD after external move")
        .expect("Guard checkpoint must advance HEAD");
    assert_ne!(Some(head_after), head_before);
    let snapshot = vault
        .read_snapshot(head_after)
        .expect("read Guard snapshot");
    assert_eq!(snapshot.kind, flash_engine::SnapshotKind::Guard);
}

#[test]
fn run_shim_passes_through_outside_a_protected_workspace() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (home, flash_home, work) = setup_for(&temp);
    fs::create_dir_all(&work).expect("create work");
    let file = work.join("outside.txt");
    fs::write(&file, b"outside").expect("write file");
    let output = flash_run_in(&work, &home, &flash_home, &["rm", "outside.txt"]);
    assert!(
        output.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!file.exists());
    assert!(!flash_home.join("projects").exists());
}

#[test]
fn run_shim_blocks_when_the_checkpoint_fails() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (home, flash_home, workspace) = enrolled_workspace(&temp);
    let file = workspace.join("keep.txt");
    fs::write(&file, b"keep").expect("write file");
    let fifo = workspace.join("pipe");
    let status = Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(status.success());
    let output = flash_run_in(&workspace, &home, &flash_home, &["rm", "keep.txt"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("BLOCKED"), "{stderr}");
    assert!(file.exists(), "rm must not run after a failed checkpoint");
    // The full cause, not just the outer context, and no advice to go around Flash.
    assert!(stderr.contains("FIFO"), "{stderr}");
    assert!(stderr.contains(&fifo.display().to_string()), "{stderr}");
    assert!(!stderr.contains("run the real tool directly"), "{stderr}");
    assert!(stderr.contains("tell the user"), "{stderr}");
}
