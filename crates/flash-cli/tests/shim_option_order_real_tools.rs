#![forbid(unsafe_code)]
//! What the system's own `rm` and `mv` do with an option-like argument that
//! follows an operand, and whether Flash checkpoints first whatever that is.
//!
//! GNU tools read options anywhere unless `POSIXLY_CORRECT` is set. BSD `rm`
//! and `mv` (macOS) are believed to stop at the first operand; nobody has run
//! them against the shim. These tests do not assume either answer. Each runs the
//! tool that `PATH=/usr/bin:/bin` finds, with no `POSIXLY_CORRECT`, from inside
//! a protected workspace, names only paths outside it, and then checks the one
//! property that matters: if the tool took a file inside the workspace (a
//! file named like an option), a Guard snapshot exists and `flash undo` brings
//! the file back. What the tool did is printed (`cargo test -- --nocapture`), so
//! a macOS CI log answers the open question in `docs/DECISIONS.md`.
#![cfg(unix)]

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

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

#[test]
fn rm_of_a_dash_named_file_after_an_operand_is_checkpointed_if_the_real_rm_removes_it() {
    let fixture = fixture();
    let dashed = fixture.workspace.join("-rf");
    fs::write(&dashed, b"precious").expect("write the dash-named file");
    let elsewhere = fixture.outside.join("x.txt");
    fs::write(&elsewhere, b"x").expect("write x");

    let output = fixture.run_with(
        &fixture.workspace,
        &[],
        &["rm".into(), text(&elsewhere), "-rf".into()],
    );

    assert_success(&output);
    assert!(!elsewhere.exists(), "rm removes its first operand");
    let removed = !dashed.exists();
    eprintln!(
        "probe: `rm OUTSIDE -rf` with no POSIXLY_CORRECT: the file named -rf was {}; snapshot taken: {}",
        if removed {
            "REMOVED (options end at the first operand)"
        } else {
            "kept (options read anywhere)"
        },
        fixture.has_guard_snapshot()
    );
    if removed {
        assert!(
            fixture.has_guard_snapshot(),
            "rm removed an enrolled file and no Guard snapshot was taken"
        );
        fixture.undo();
    }
    assert_eq!(fs::read(&dashed).expect("read the file"), b"precious");
}

#[test]
fn mv_of_a_dash_named_file_after_an_operand_is_checkpointed_if_the_real_mv_moves_it() {
    let fixture = fixture();
    let dashed = fixture.workspace.join("-f");
    fs::write(&dashed, b"precious").expect("write the dash-named file");
    let source = fixture.outside.join("a.txt");
    fs::write(&source, b"a").expect("write a");
    let directory = fixture.outside.join("dir");
    fs::create_dir_all(&directory).expect("create dir");

    let output = fixture.run_with(
        &fixture.workspace,
        &[],
        &["mv".into(), text(&source), "-f".into(), text(&directory)],
    );

    assert_success(&output);
    assert!(
        directory.join("a.txt").exists(),
        "mv moves its first operand"
    );
    let moved = !dashed.exists();
    eprintln!(
        "probe: `mv OUTSIDE -f DIR` with no POSIXLY_CORRECT: the file named -f was {}; snapshot taken: {}",
        if moved {
            "MOVED (options end at the first operand)"
        } else {
            "kept (options read anywhere)"
        },
        fixture.has_guard_snapshot()
    );
    if moved {
        assert!(
            fixture.has_guard_snapshot(),
            "mv moved an enrolled file and no Guard snapshot was taken"
        );
        fixture.undo();
    }
    assert_eq!(fs::read(&dashed).expect("read the file"), b"precious");
}
