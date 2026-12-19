#![forbid(unsafe_code)]

//! The Git guard and the `rm`/`mv` shims must not let `FLASH_HOME` choose which
//! vault protects a project. These tests drive the real binary with a hostile
//! `FLASH_HOME` and check that the checkpoint still lands in the registered home.
//!
//! `FLASH_TRUST_DIR` stands in for the per-user directory that production reads
//! from the password database. It exists only in builds with the `test-seams`
//! feature, which `cargo test` turns on.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use flash_cli::project::{self, vault_path};
use flash_engine::Vault;
use flash_engine::history::latest_guard_snapshot;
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
        return fs::canonicalize(&candidate).unwrap_or(candidate);
    }
    panic!("real git not found on PATH");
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
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A machine with one registered Flash home and one enrolled project.
struct Machine {
    temp: TempDir,
    /// The per-user directory a real machine reads from the password database.
    trust_dir: PathBuf,
    /// The home the guard must use. Equal to `trust_dir` unless a test moves it.
    home: PathBuf,
    workspace: PathBuf,
}

fn machine() -> Machine {
    machine_with_home(None)
}

/// `custom_home` places the real home away from the trust directory and
/// records it in the trust directory's `HOME` pointer.
fn machine_with_home(custom_home: Option<&str>) -> Machine {
    let temp = tempdir().expect("temp dir");
    let base = fs::canonicalize(temp.path()).expect("canonical temp dir");
    let trust_dir = base.join("user-data").join("flash");
    fs::create_dir_all(&trust_dir).expect("create trust dir");
    let home = match custom_home {
        Some(name) => {
            let home = base.join(name);
            fs::create_dir_all(&home).expect("create custom home");
            fs::write(trust_dir.join("HOME"), home.as_os_str().as_bytes()).expect("write pointer");
            home
        }
        None => trust_dir.clone(),
    };
    fs::write(home.join("real-git"), find_git().as_os_str().as_bytes()).expect("write real-git");

    let workspace = base.join("repo");
    fs::create_dir_all(&workspace).expect("create workspace");
    git(&workspace, &["init", "-b", "main"]);
    git(&workspace, &["config", "user.email", "flash@example.com"]);
    git(&workspace, &["config", "user.name", "Flash Test"]);
    fs::write(workspace.join("tracked.txt"), b"tracked").expect("write tracked");
    git(&workspace, &["add", "tracked.txt"]);
    git(&workspace, &["commit", "-m", "init"]);

    let vault_root = vault_path(&home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    project::write_workspace(&vault_root, &workspace).expect("write workspace");
    Machine {
        temp,
        trust_dir,
        home,
        workspace,
    }
}

impl Machine {
    fn vault_root(&self) -> PathBuf {
        vault_path(&self.home, &self.workspace).expect("vault path")
    }

    fn has_guard_snapshot(&self) -> bool {
        let vault = Vault::open(&self.vault_root()).expect("open vault");
        latest_guard_snapshot(&vault)
            .expect("read history")
            .is_some()
    }

    /// The Git wrapper, as an agent's shell would run it.
    fn guard(&self, flash_home: Option<&Path>, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
        command
            .arg0("git")
            .current_dir(&self.workspace)
            .env_clear()
            .env("HOME", self.temp.path())
            .env("PATH", "/usr/bin:/bin")
            // A system config with filters or hooks makes every command "guarded".
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("FLASH_TRUST_DIR", &self.trust_dir)
            .args(args);
        if let Some(flash_home) = flash_home {
            command.env("FLASH_HOME", flash_home);
        }
        command.output().expect("run guard")
    }

    fn undo(&self) {
        let output = Command::new(env!("CARGO_BIN_EXE_flash"))
            .current_dir(&self.workspace)
            .env_clear()
            .env("HOME", self.temp.path())
            .env("PATH", "/usr/bin:/bin")
            .env("FLASH_HOME", &self.home)
            .args(["undo", "--yes"])
            .output()
            .expect("run undo");
        assert_success(&output);
    }

    fn untracked(&self, name: &str) -> PathBuf {
        let path = self.workspace.join(name);
        fs::write(&path, format!("work in {name}")).expect("write untracked");
        path
    }

    /// A directory an agent could point `FLASH_HOME` at.
    fn fake_home(&self, name: &str) -> PathBuf {
        let fake = self.temp.path().join(name);
        fs::create_dir_all(&fake).expect("create fake home");
        fake
    }
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn fake_home_with_only_real_git_still_checkpoints_into_the_registered_home() {
    let machine = machine();
    let fake = machine.fake_home("fake");
    fs::write(fake.join("real-git"), find_git().as_os_str().as_bytes()).expect("write real-git");
    let work = machine.untracked("work.txt");

    let output = machine.guard(Some(&fake), &["clean", "-fd"]);

    assert_success(&output);
    assert!(!work.exists(), "git clean should have run");
    assert!(
        machine.has_guard_snapshot(),
        "the checkpoint must go to the registered home"
    );
    assert!(
        !fake.join("projects").exists(),
        "nothing may be written to the home FLASH_HOME names"
    );
    machine.undo();
    assert_eq!(fs::read(&work).expect("restored"), b"work in work.txt");
}

#[test]
fn disabled_marker_in_a_fake_home_cannot_switch_protection_off() {
    let machine = machine();
    let fake = machine.fake_home("fake");
    fs::write(fake.join("real-git"), find_git().as_os_str().as_bytes()).expect("write real-git");
    let fake_vault = vault_path(&fake, &machine.workspace).expect("fake vault path");
    fs::create_dir_all(&fake_vault).expect("create fake vault dir");
    fs::write(fake_vault.join("DISABLED"), b"").expect("write DISABLED");
    let work = machine.untracked("work.txt");

    let output = machine.guard(Some(&fake), &["clean", "-fd"]);

    assert_success(&output);
    assert!(!work.exists(), "git clean should have run");
    assert!(
        machine.has_guard_snapshot(),
        "a DISABLED marker outside the registered home must not skip the checkpoint"
    );
    machine.undo();
    assert_eq!(fs::read(&work).expect("restored"), b"work in work.txt");
}

#[test]
fn empty_fake_home_cannot_stop_protection_either() {
    let machine = machine();
    let fake = machine.fake_home("empty");
    let work = machine.untracked("work.txt");

    let output = machine.guard(Some(&fake), &["clean", "-fd"]);

    assert_success(&output);
    assert!(machine.has_guard_snapshot());
    machine.undo();
    assert!(work.exists());
}

#[test]
fn relative_or_missing_fake_home_is_also_ignored() {
    let machine = machine();
    let work = machine.untracked("work.txt");

    for fake in [OsStr::new("relative/home"), OsStr::new("")] {
        let output = machine.guard(Some(Path::new(fake)), &["status", "--short"]);
        assert_success(&output);
    }
    let missing = machine.temp.path().join("does-not-exist");
    let output = machine.guard(Some(&missing), &["clean", "-fd"]);

    assert_success(&output);
    assert!(machine.has_guard_snapshot());
    machine.undo();
    assert!(work.exists());
}

#[test]
fn a_symlink_to_the_registered_home_is_the_same_home() {
    let machine = machine();
    let alias = machine.temp.path().join("alias");
    symlink(&machine.home, &alias).expect("symlink home");
    let work = machine.untracked("work.txt");

    let output = machine.guard(Some(&alias), &["clean", "-fd"]);

    assert_success(&output);
    assert!(machine.has_guard_snapshot());
    assert!(
        !stderr(&output).contains("ignoring"),
        "an alias of the registered home is not a mismatch: {}",
        stderr(&output)
    );
    machine.undo();
    assert!(work.exists());
}

#[test]
fn the_registered_homes_own_disabled_marker_still_turns_protection_off() {
    let machine = machine();
    project::disable(&machine.vault_root()).expect("flash off");
    let work = machine.untracked("work.txt");

    let output = machine.guard(Some(&machine.home), &["clean", "-fd"]);

    assert_success(&output);
    assert!(!work.exists(), "git clean should have run");
    assert!(
        !machine.has_guard_snapshot(),
        "`flash off` must keep skipping checkpoints"
    );
}

#[test]
fn a_mismatched_home_is_reported_only_when_a_guarded_command_runs() {
    let machine = machine();
    let fake = machine.fake_home("fake");
    machine.untracked("work.txt");

    let safe = machine.guard(Some(&fake), &["status", "--short"]);
    assert_success(&safe);
    assert_eq!(stderr(&safe), "", "safe commands keep Git's exact stderr");

    let guarded = machine.guard(Some(&fake), &["clean", "-fd"]);
    assert_success(&guarded);
    let message = stderr(&guarded);
    assert!(message.contains("ignoring FLASH_HOME"), "{message}");
    assert!(message.contains(&fake.display().to_string()), "{message}");
    assert!(
        message.contains(&machine.home.display().to_string()),
        "{message}"
    );
}

#[test]
fn unset_flash_home_uses_the_registered_home() {
    let machine = machine();
    let work = machine.untracked("work.txt");

    let output = machine.guard(None, &["clean", "-fd"]);

    assert_success(&output);
    assert!(machine.has_guard_snapshot());
    machine.undo();
    assert!(work.exists());
}

#[test]
fn a_custom_home_recorded_in_the_pointer_file_is_the_registered_home() {
    let machine = machine_with_home(Some("custom-home"));
    let fake = machine.fake_home("fake");
    fs::write(fake.join("real-git"), find_git().as_os_str().as_bytes()).expect("write real-git");
    let work = machine.untracked("work.txt");

    let output = machine.guard(Some(&fake), &["clean", "-fd"]);

    assert_success(&output);
    assert!(
        machine.has_guard_snapshot(),
        "the checkpoint belongs in the home the pointer names"
    );
    assert!(!fake.join("projects").exists());
    machine.undo();
    assert!(work.exists());
}

#[test]
fn a_malformed_pointer_file_blocks_the_command() {
    let machine = machine_with_home(Some("custom-home"));
    fs::write(machine.trust_dir.join("HOME"), b"relative/home\n").expect("write pointer");
    let work = machine.untracked("work.txt");

    let output = machine.guard(Some(&machine.home), &["clean", "-fd"]);

    assert!(!output.status.success());
    assert!(stderr(&output).contains("BLOCKED"), "{}", stderr(&output));
    assert!(work.exists(), "a blocked command must not run");
}

#[test]
fn a_machine_with_no_registration_keeps_using_flash_home() {
    let machine = machine();
    let unregistered = machine.temp.path().join("nothing-registered");
    fs::create_dir_all(&unregistered).expect("create unregistered dir");
    let work = machine.untracked("work.txt");

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .arg0("git")
        .current_dir(&machine.workspace)
        .env_clear()
        .env("HOME", machine.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_TRUST_DIR", &unregistered)
        .env("FLASH_HOME", &machine.home)
        .args(["clean", "-fd"])
        .output()
        .expect("run guard");

    assert_success(&output);
    assert!(!work.exists());
    assert!(
        machine.has_guard_snapshot(),
        "with nothing registered, FLASH_HOME still picks the home (fresh machines, tests)"
    );
}

#[test]
fn the_rm_shim_checkpoints_into_the_registered_home_under_a_fake_home() {
    let machine = machine();
    let fake = machine.fake_home("fake");
    let work = machine.untracked("work.txt");

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .arg0("rm")
        .current_dir(&machine.workspace)
        .env_clear()
        .env("HOME", machine.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_TRUST_DIR", &machine.trust_dir)
        .env("FLASH_HOME", &fake)
        .arg(&work)
        .output()
        .expect("run rm shim");

    assert_success(&output);
    assert!(!work.exists(), "rm should have run");
    assert!(
        machine.has_guard_snapshot(),
        "the shim must checkpoint into the registered home"
    );
    machine.undo();
    assert_eq!(fs::read(&work).expect("restored"), b"work in work.txt");
}
