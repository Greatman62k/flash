#![forbid(unsafe_code)]

//! `flash off` and `flash allow-once` need a person, every disablement leaves a
//! line in `events.log`, a guarded command says when protection is off, and the
//! registered home (not `FLASH_HOME`) decides where the CLI looks. These drive
//! the real binary. `FLASH_TEST_TTY` stands in for the terminal (a file holding
//! the answer, or `none` for no terminal); it exists only in `test-seams` builds.

use std::fs;
use std::os::unix::ffi::OsStrExt;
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
        self.guard_in(&self.workspace, flash_home, args)
    }

    fn guard_in(&self, dir: &Path, flash_home: Option<&Path>, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
        command
            .arg0("git")
            .current_dir(dir)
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

fn flash(machine: &Machine, flash_home: &Path, tty: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&machine.workspace)
        .env_clear()
        .env("HOME", machine.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_TRUST_DIR", &machine.trust_dir)
        .env("FLASH_HOME", flash_home)
        .env("FLASH_TEST_TTY", tty)
        .args(args)
        .output()
        .expect("run flash")
}

fn answer(machine: &Machine, text: &str) -> PathBuf {
    let path = machine.temp.path().join("answer");
    fs::write(&path, text).expect("write answer");
    path
}

fn events(machine: &Machine) -> String {
    fs::read_to_string(machine.home.join("events.log")).unwrap_or_default()
}

fn kinds(machine: &Machine) -> Vec<String> {
    events(machine)
        .lines()
        .filter_map(|line| line.split('\t').nth(1).map(str::to_string))
        .collect()
}

#[test]
fn off_without_a_terminal_is_refused_and_changes_nothing() {
    let m = machine();
    let output = flash(&m, &m.home, Path::new("none"), &["off"]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("needs a person at a terminal"),
        "{}",
        stderr(&output)
    );
    assert!(!m.vault_root().join("DISABLED").exists());
    assert!(kinds(&m).is_empty());
}

#[test]
fn off_answered_no_changes_nothing() {
    let m = machine();
    let output = flash(&m, &m.home, &answer(&m, "n\n"), &["off"]);
    assert_success(&output);
    assert!(!m.vault_root().join("DISABLED").exists());
    assert!(kinds(&m).is_empty());
}

#[test]
fn off_answered_yes_logs_the_event_and_disables() {
    let m = machine();
    let output = flash(&m, &m.home, &answer(&m, "yes\n"), &["off"]);
    assert_success(&output);
    assert!(m.vault_root().join("DISABLED").is_file());
    assert_eq!(kinds(&m), ["off"]);
    let line = events(&m);
    assert!(line.contains(&m.workspace.display().to_string()), "{line}");
}

#[test]
fn off_refuses_when_the_event_cannot_be_recorded() {
    let m = machine();
    // A directory where the log should be makes every append fail.
    fs::create_dir(m.home.join("events.log")).expect("block the log");
    let output = flash(&m, &m.home, &answer(&m, "y\n"), &["off"]);
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("without recording it"),
        "{}",
        stderr(&output)
    );
    assert!(!m.vault_root().join("DISABLED").exists());
}

#[test]
fn off_under_a_fake_home_still_acts_on_the_registered_home() {
    let m = machine();
    let fake = m.fake_home("fake");
    let output = flash(&m, &fake, &answer(&m, "y\n"), &["off"]);
    assert_success(&output);
    assert!(m.vault_root().join("DISABLED").is_file());
    assert_eq!(kinds(&m), ["home-mismatch", "off"]);
    assert_eq!(fs::read_dir(&fake).expect("read fake").count(), 0);
}

#[test]
fn allow_once_needs_a_person_and_its_use_is_logged() {
    let m = machine();
    let refused = flash(&m, &m.home, Path::new("none"), &["allow-once"]);
    assert!(!refused.status.success());
    assert!(!m.vault_root().join("ALLOW_ONCE").exists());

    let approved = flash(&m, &m.home, &answer(&m, "y\n"), &["allow-once"]);
    assert_success(&approved);
    assert!(m.vault_root().join("ALLOW_ONCE").is_file());

    // With the vault unusable the next guarded command is blocked, so the
    // approval is what lets it through.
    let blob = m.vault_root().join("objects/blob");
    fs::rename(&blob, m.vault_root().join("objects/blob.broken")).expect("move blob dir");
    fs::write(&blob, b"not a directory").expect("replace blob dir");
    m.untracked("scratch.txt");
    let output = m.guard(None, &["clean", "-fd"]);
    assert_success(&output);
    assert_eq!(kinds(&m), ["allow-once", "allow-once-used"]);
    assert!(events(&m).contains("clean -fd"), "{}", events(&m));
}

#[test]
fn a_guarded_command_says_protection_is_off_every_time() {
    let m = machine();
    project::disable(&m.vault_root()).expect("disable");
    for name in ["one.txt", "two.txt"] {
        let file = m.untracked(name);
        let output = m.guard(None, &["clean", "-fd"]);
        assert_success(&output);
        assert!(
            stderr(&output).contains("protection is OFF"),
            "{}",
            stderr(&output)
        );
        assert!(!file.exists(), "the command still runs");
    }
    assert!(!m.has_guard_snapshot());
}

#[test]
fn a_vault_made_by_a_guarded_command_is_recorded_as_auto_enrolment() {
    let m = machine();
    // A repository Flash has never seen: no vault and no enrolment record. (A
    // project that was enrolled and lost its vault is blocked instead; see
    // `vault_missing.rs`.)
    let fresh = m.temp.path().join("fresh");
    fs::create_dir_all(&fresh).expect("create repo");
    git(&fresh, &["init", "-b", "main"]);
    fs::write(fresh.join("scratch.txt"), b"scratch").expect("write scratch");
    let output = m.guard_in(&fresh, None, &["clean", "-fd"]);
    assert_success(&output);
    assert!(
        vault_path(&m.home, &fresh).expect("vault path").is_dir(),
        "the first guarded command enrols the project"
    );
    assert_eq!(kinds(&m), ["auto-enroll"]);
    let line = events(&m);
    assert!(line.contains(&fresh.display().to_string()), "{line}");
    assert!(line.contains("git clean -fd"), "{line}");
}

#[test]
fn a_project_that_already_has_a_vault_is_not_recorded_as_auto_enrolled() {
    let m = machine();
    m.untracked("scratch.txt");
    assert_success(&m.guard(None, &["clean", "-fd"]));
    assert!(kinds(&m).is_empty());
}

#[test]
fn a_safe_command_is_not_given_the_off_notice() {
    let m = machine();
    project::disable(&m.vault_root()).expect("disable");
    let output = m.guard(None, &["status", "--short"]);
    assert_success(&output);
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
}

#[test]
fn a_mismatched_flash_home_is_recorded_in_the_registered_home_only() {
    let m = machine();
    let fake = m.fake_home("fake");
    m.untracked("scratch.txt");
    let output = m.guard(Some(&fake), &["clean", "-fd"]);
    assert_success(&output);
    assert!(m.has_guard_snapshot());
    assert_eq!(kinds(&m), ["home-mismatch"]);
    assert!(events(&m).contains(&fake.display().to_string()));
    assert_eq!(fs::read_dir(&fake).expect("read fake").count(), 0);
}

#[test]
fn an_empty_flash_home_is_the_same_as_none() {
    let m = machine();
    m.untracked("scratch.txt");
    let output = m.guard(Some(Path::new("")), &["clean", "-fd"]);
    assert_success(&output);
    assert!(
        !stderr(&output).contains("ignoring FLASH_HOME"),
        "{}",
        stderr(&output)
    );
    assert!(m.has_guard_snapshot());
    assert!(kinds(&m).is_empty());
}

#[test]
fn the_cli_looks_in_the_registered_home_even_when_flash_home_differs() {
    let m = machine();
    let file = m.untracked("precious.txt");
    assert_success(&m.guard(None, &["clean", "-fd"]));
    assert!(!file.exists());
    let fake = m.fake_home("fake");
    let output = flash(&m, &fake, Path::new("none"), &["undo", "--yes"]);
    assert_success(&output);
    assert!(file.exists(), "undo restored the file from the real vault");
}

#[test]
fn a_removed_registration_blocks_instead_of_following_flash_home() {
    let m = machine_with_home(Some("custom-home"));
    // `flash setup` leaves this marker next to the registration.
    fs::write(m.trust_dir.join("SETUP"), b"flash setup ran here\n").expect("marker");
    let fake = m.fake_home("fake");
    fs::write(fake.join("real-git"), find_git().as_os_str().as_bytes()).expect("fake real-git");
    let fake_vault = vault_path(&fake, &m.workspace).expect("fake vault path");
    fs::create_dir_all(&fake_vault).expect("fake vault dir");
    fs::write(fake_vault.join("DISABLED"), b"").expect("fake DISABLED");
    fs::remove_file(m.trust_dir.join("HOME")).expect("remove the registration");

    let file = m.untracked("precious.txt");
    let output = m.guard(Some(&fake), &["clean", "-fd"]);
    assert!(!output.status.success());
    let message = stderr(&output);
    assert!(message.contains("BLOCKED"), "{message}");
    assert!(message.contains("registration"), "{message}");
    assert!(file.exists(), "nothing ran");

    let cli = flash(&m, &fake, Path::new("none"), &["status"]);
    assert!(!cli.status.success());
    assert!(stderr(&cli).contains("registration"), "{}", stderr(&cli));
}

#[test]
fn a_machine_that_never_ran_setup_still_follows_flash_home() {
    let m = machine();
    // No SETUP marker and no registration: a fresh machine or a test.
    fs::remove_file(m.trust_dir.join("real-git")).expect("remove real-git");
    let output = flash(&m, &m.home, Path::new("none"), &["status"]);
    assert!(
        !stderr(&output).contains("registration"),
        "{}",
        stderr(&output)
    );
}
