#![forbid(unsafe_code)]
// These tests drive GNU coreutils `mv` and `rm` (long-option abbreviations and
// `rm DIR-SYMLINK/`), which BSD tools on macOS do not implement.
#![cfg(target_os = "linux")]

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use flash_cli::events::{self, UNPROTECTED_RUN};
use flash_cli::project::{self, vault_path};
use flash_cli::setup::{SetupPaths, setup_machine, shell_files_for};
use flash_engine::Vault;
use flash_engine::history::latest_guard_snapshot;
use tempfile::{TempDir, tempdir};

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

struct Fixture {
    _temp: TempDir,
    home: PathBuf,
    flash_home: PathBuf,
    workspace: PathBuf,
    outside: PathBuf,
}

fn fixture() -> Fixture {
    let temp = tempdir().expect("temp dir");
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
    let workspace = fs::canonicalize(temp.path())
        .expect("canonical temp dir")
        .join("repo");
    fs::create_dir_all(&workspace).expect("create workspace");
    let vault_root = vault_path(&flash_home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    project::write_workspace(&vault_root, &workspace).expect("write workspace");
    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).expect("create outside directory");
    Fixture {
        _temp: temp,
        home,
        flash_home,
        workspace,
        outside,
    }
}

impl Fixture {
    fn run(&self, args: &[String]) -> std::process::Output {
        self.run_with(&self.outside, &[], args)
    }

    /// `flash run -- args` from `dir` with extra environment variables.
    fn run_with(&self, dir: &Path, env: &[(&str, &str)], args: &[String]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_flash"))
            .current_dir(dir)
            .env_clear()
            .env("HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("FLASH_HOME", &self.flash_home)
            .envs(env.iter().copied())
            .arg("run")
            .arg("--")
            .args(args)
            .output()
            .expect("run flash run")
    }

    fn has_guard_snapshot(&self) -> bool {
        let vault_root = vault_path(&self.flash_home, &self.workspace).expect("vault path");
        let vault = Vault::open(&vault_root).expect("open vault");
        latest_guard_snapshot(&vault)
            .expect("read history")
            .is_some()
    }

    fn undo(&self) {
        let output = Command::new(env!("CARGO_BIN_EXE_flash"))
            .current_dir(&self.workspace)
            .env("FLASH_HOME", &self.flash_home)
            .args(["undo", "--yes"])
            .output()
            .expect("run undo");
        assert!(
            output.status.success(),
            "stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn text(path: &Path) -> String {
    path.to_str().expect("utf-8 path").to_string()
}

fn assert_success(output: &std::process::Output) {
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Run `mv` from outside the workspace so it overwrites `nested/target.txt`,
/// then require a Guard snapshot and that `flash undo` restores the original.
fn assert_mv_overwrite_is_checkpointed(build: impl Fn(&Path, &Path) -> Vec<String>) {
    let fixture = fixture();
    let nested = fixture.workspace.join("nested");
    fs::create_dir_all(&nested).expect("create nested");
    let target = nested.join("target.txt");
    fs::write(&target, b"original").expect("write original");
    let source = fixture.outside.join("target.txt");
    fs::write(&source, b"replacement").expect("write replacement");

    let output = fixture.run(&build(&nested, &source));

    assert_success(&output);
    assert_eq!(fs::read(&target).expect("read overwritten"), b"replacement");
    assert!(
        fixture.has_guard_snapshot(),
        "no Guard snapshot before mv overwrote an enrolled file"
    );
    fixture.undo();
    assert_eq!(fs::read(&target).expect("read restored"), b"original");
}

#[test]
fn mv_full_attached_target_directory_is_checkpointed() {
    assert_mv_overwrite_is_checkpointed(|dir, source| {
        vec![
            "mv".into(),
            format!("--target-directory={}", dir.display()),
            text(source),
        ]
    });
}

#[test]
fn mv_abbreviated_attached_target_directory_is_checkpointed() {
    assert_mv_overwrite_is_checkpointed(|dir, source| {
        vec![
            "mv".into(),
            format!("--target-dir={}", dir.display()),
            text(source),
        ]
    });
}

#[test]
fn mv_abbreviated_separate_target_directory_is_checkpointed() {
    assert_mv_overwrite_is_checkpointed(|dir, source| {
        vec!["mv".into(), "--target".into(), text(dir), text(source)]
    });
}

#[test]
fn mv_shortest_unambiguous_target_directory_prefix_is_checkpointed() {
    assert_mv_overwrite_is_checkpointed(|dir, source| {
        vec!["mv".into(), format!("--t={}", dir.display()), text(source)]
    });
}

#[test]
fn mv_abbreviation_after_the_operand_is_checkpointed() {
    // GNU getopt permutes arguments, so options may follow operands.
    assert_mv_overwrite_is_checkpointed(|dir, source| {
        vec![
            "mv".into(),
            text(source),
            format!("--targ={}", dir.display()),
        ]
    });
}

#[test]
fn mv_abbreviation_with_other_long_options_is_checkpointed() {
    assert_mv_overwrite_is_checkpointed(|dir, source| {
        vec![
            "mv".into(),
            "--verb".into(),
            "--interact".into(),
            "--no-clo".into(),
            "--force".into(),
            "--target-dir".into(),
            text(dir),
            text(source),
        ]
    });
}

#[test]
fn rm_of_a_symlink_to_an_enrolled_directory_with_trailing_slash_is_checkpointed() {
    let fixture = fixture();
    let dir = fixture.workspace.join("dir");
    fs::create_dir_all(&dir).expect("create dir");
    let precious = dir.join("precious.txt");
    fs::write(&precious, b"precious").expect("write precious");
    let link = fixture.outside.join("link");
    symlink(&dir, &link).expect("create link");

    // GNU rm follows a symlink operand that ends in `/`: this removes the
    // contents of the enrolled directory even though the link lives outside it.
    let output = fixture.run(&["rm".into(), "-rf".into(), format!("{}/", link.display())]);

    assert_success(&output);
    assert!(
        fixture.has_guard_snapshot(),
        "no Guard snapshot before rm followed a trailing-slash symlink into the workspace"
    );
    fixture.undo();
    assert_eq!(fs::read(&precious).expect("read restored"), b"precious");
}

#[test]
fn rm_of_a_relative_trailing_slash_symlink_is_checkpointed() {
    let fixture = fixture();
    let dir = fixture.workspace.join("dir");
    fs::create_dir_all(&dir).expect("create dir");
    let precious = dir.join("precious.txt");
    fs::write(&precious, b"precious").expect("write precious");
    symlink(&dir, fixture.outside.join("link")).expect("create link");

    let output = fixture.run(&["rm".into(), "-rf".into(), "link/".into()]);

    assert_success(&output);
    assert!(fixture.has_guard_snapshot());
    fixture.undo();
    assert_eq!(fs::read(&precious).expect("read restored"), b"precious");
}

#[test]
fn rm_of_the_symlink_itself_does_not_checkpoint_the_workspace() {
    let fixture = fixture();
    let dir = fixture.workspace.join("dir");
    fs::create_dir_all(&dir).expect("create dir");
    fs::write(dir.join("kept.txt"), b"kept").expect("write kept");
    let link = fixture.outside.join("link");
    symlink(&dir, &link).expect("create link");

    // Without the trailing slash `rm` unlinks the symlink and never touches
    // the enrolled directory, so no checkpoint is needed.
    let output = fixture.run(&["rm".into(), "-f".into(), text(&link)]);

    assert_success(&output);
    assert!(!link.exists());
    assert_eq!(fs::read(dir.join("kept.txt")).expect("read kept"), b"kept");
    assert!(
        !fixture.has_guard_snapshot(),
        "removing only a symlink must not take a Guard snapshot"
    );
}

// ---- POSIXLY_CORRECT ---------------------------------------------------------
//
// With `POSIXLY_CORRECT` set, GNU tools stop reading options at the first
// operand, so `rm other -rf` removes a file named `-rf`. The commands below run
// in the workspace and name only paths outside it, so the one thing inside is
// reachable only through an argument that looks like an option.

const POSIX: &[(&str, &str)] = &[("POSIXLY_CORRECT", "1")];

fn rm_after_operand(fixture: &Fixture, env: &[(&str, &str)]) -> (PathBuf, std::process::Output) {
    let dashed = fixture.workspace.join("-rf");
    fs::write(&dashed, b"precious").expect("write the dash-named file");
    let elsewhere = fixture.outside.join("x.txt");
    fs::write(&elsewhere, b"x").expect("write x");
    let args = ["rm".into(), text(&elsewhere), "-rf".into()];
    (dashed, fixture.run_with(&fixture.workspace, env, &args))
}

#[test]
fn rm_of_a_dash_named_file_after_an_operand_is_checkpointed_under_posixly_correct() {
    let fixture = fixture();
    let (dashed, output) = rm_after_operand(&fixture, POSIX);

    assert_success(&output);
    assert!(
        !dashed.exists(),
        "rm should have removed the file named -rf"
    );
    assert!(
        fixture.has_guard_snapshot(),
        "no Guard snapshot before rm removed an enrolled file"
    );
    fixture.undo();
    assert_eq!(fs::read(&dashed).expect("read restored"), b"precious");
}

#[test]
fn the_same_rm_without_posixly_correct_reads_the_option_and_touches_nothing_inside() {
    // The control: this is why the variable matters, and that the checkpoint
    // is not simply taken whenever an option follows an operand.
    let fixture = fixture();
    let (dashed, output) = rm_after_operand(&fixture, &[]);

    assert_success(&output);
    assert_eq!(fs::read(&dashed).expect("read kept"), b"precious");
    assert!(!fixture.has_guard_snapshot());
}

#[test]
fn mv_of_a_dash_named_file_after_an_operand_is_checkpointed_under_posixly_correct() {
    let fixture = fixture();
    let dashed = fixture.workspace.join("-f");
    fs::write(&dashed, b"precious").expect("write the dash-named file");
    let source = fixture.outside.join("a.txt");
    fs::write(&source, b"a").expect("write a");
    let directory = fixture.outside.join("dir");
    fs::create_dir_all(&directory).expect("create dir");

    // POSIX order: operands `a.txt` and `-f` go into the last one, `dir`.
    let args = ["mv".into(), text(&source), "-f".into(), text(&directory)];
    let output = fixture.run_with(&fixture.workspace, POSIX, &args);

    assert_success(&output);
    assert!(!dashed.exists(), "mv should have moved the file named -f");
    assert!(fixture.has_guard_snapshot());
    fixture.undo();
    assert_eq!(fs::read(&dashed).expect("read restored"), b"precious");
}

#[test]
fn posixly_correct_alone_does_not_checkpoint_a_command_that_names_nothing_inside() {
    let fixture = fixture();
    let elsewhere = fixture.outside.join("x.txt");
    fs::write(&elsewhere, b"x").expect("write x");

    let output = fixture.run_with(&fixture.outside, POSIX, &["rm".into(), text(&elsewhere)]);

    assert_success(&output);
    assert!(!elsewhere.exists());
    assert!(!fixture.has_guard_snapshot());
}

// ---- protection off ----------------------------------------------------------

fn disable(fixture: &Fixture) {
    let vault_root = vault_path(&fixture.flash_home, &fixture.workspace).expect("vault path");
    project::disable(&vault_root).expect("disable");
}

#[test]
fn rm_with_protection_off_runs_and_is_recorded() {
    let fixture = fixture();
    disable(&fixture);
    let target = fixture.workspace.join("scratch.txt");
    fs::write(&target, b"scratch").expect("write scratch");

    let output = fixture.run(&["rm".into(), text(&target)]);

    assert_success(&output);
    assert!(!target.exists(), "the command still runs");
    assert!(String::from_utf8_lossy(&output.stderr).contains("protection is OFF"));
    let (all, _) = events::read_since(&fixture.flash_home, 0).expect("read events");
    let runs: Vec<_> = all.iter().filter(|e| e.kind == UNPROTECTED_RUN).collect();
    assert_eq!(runs.len(), 1, "{all:?}");
    assert_eq!(runs[0].project, fixture.workspace.display().to_string());
    assert_eq!(runs[0].detail, format!("rm {}", target.display()));
}

#[test]
fn rm_that_cannot_be_recorded_does_not_run_unprotected() {
    let fixture = fixture();
    disable(&fixture);
    fs::create_dir(fixture.flash_home.join(events::FILE)).expect("block the log");
    let target = fixture.workspace.join("scratch.txt");
    fs::write(&target, b"scratch").expect("write scratch");

    let output = fixture.run(&["rm".into(), text(&target)]);

    assert!(!output.status.success());
    assert!(target.exists(), "rm must not have run");
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(
        message.contains("BLOCKED") && message.contains(events::FILE),
        "{message}"
    );
}

#[test]
fn rm_outside_a_disabled_project_records_nothing() {
    let fixture = fixture();
    disable(&fixture);
    let target = fixture.outside.join("elsewhere.txt");
    fs::write(&target, b"x").expect("write");

    assert_success(&fixture.run(&["rm".into(), text(&target)]));

    let (all, _) = events::read_since(&fixture.flash_home, 0).expect("read events");
    assert!(all.iter().all(|e| e.kind != UNPROTECTED_RUN), "{all:?}");
}

#[test]
fn mv_with_protection_off_runs_and_is_recorded() {
    let fixture = fixture();
    disable(&fixture);
    let source = fixture.workspace.join("scratch.txt");
    fs::write(&source, b"scratch").expect("write scratch");
    let moved = fixture.outside.join("scratch.txt");

    let output = fixture.run(&["mv".into(), text(&source), text(&moved)]);

    assert_success(&output);
    assert!(moved.exists() && !source.exists(), "the command still runs");
    let (all, _) = events::read_since(&fixture.flash_home, 0).expect("read events");
    let runs: Vec<_> = all.iter().filter(|e| e.kind == UNPROTECTED_RUN).collect();
    assert_eq!(runs.len(), 1, "{all:?}");
    assert_eq!(
        runs[0].detail,
        format!("mv {} {}", source.display(), moved.display())
    );
}
