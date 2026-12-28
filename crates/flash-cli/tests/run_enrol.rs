#![forbid(unsafe_code)]

//! `flash run` enrols the project before the agent starts, so that the agent's
//! first guarded command does not have to.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::{assert_success, find_git, git, stderr};
use flash_cli::enrolled;
use flash_cli::project::{self, vault_path};
use flash_cli::setup::{SetupPaths, setup_machine, shell_files_for};
use flash_engine::Vault;
use flash_engine::history::history;
use tempfile::{TempDir, tempdir};

struct Fixture {
    _temp: TempDir,
    user_home: PathBuf,
    flash_home: PathBuf,
    repo: PathBuf,
}

fn init(dir: &Path) {
    fs::create_dir_all(dir).expect("create repository");
    git(dir, &["init", "-q"]);
    fs::write(dir.join("notes.txt"), "keep me").expect("write file");
}

fn fixture() -> Fixture {
    let temp = tempdir().expect("temp dir");
    let base = fs::canonicalize(temp.path()).expect("canonical");
    let user_home = base.join("home");
    fs::create_dir_all(&user_home).expect("create home");
    let flash_home = base.join("flash-home");
    setup_machine(&SetupPaths {
        flash_home: flash_home.clone(),
        real_git: find_git(),
        current_exe: PathBuf::from(env!("CARGO_BIN_EXE_flash")),
        shell_files: shell_files_for(&user_home),
    })
    .expect("setup machine");
    let repo = base.join("repo");
    init(&repo);
    Fixture {
        _temp: temp,
        user_home,
        flash_home,
        repo,
    }
}

impl Fixture {
    fn run(&self, dir: &Path) -> Output {
        Command::new(env!("CARGO_BIN_EXE_flash"))
            .args(["run", "--", "cat", "notes.txt"])
            .current_dir(dir)
            .env_clear()
            .env("HOME", &self.user_home)
            .env("PATH", "/usr/bin:/bin")
            .env("FLASH_TRUST_DIR", &self.flash_home)
            .output()
            .expect("flash run")
    }

    fn vault(&self, dir: &Path) -> PathBuf {
        vault_path(&self.flash_home, dir).expect("vault path")
    }

    fn enrolled(&self, dir: &Path) -> bool {
        enrolled::exists(&self.flash_home, dir).expect("record")
    }
}

#[test]
fn a_new_project_is_enrolled_with_a_snapshot_before_the_command_starts() {
    let f = fixture();

    let output = f.run(&f.repo);

    assert_success(&output);
    assert_eq!(
        output.stdout, b"keep me",
        "the command's output is untouched"
    );
    assert!(f.enrolled(&f.repo));
    let vault = Vault::open(&f.vault(&f.repo)).expect("vault");
    assert_eq!(history(&vault).expect("history").len(), 1);
}

#[test]
fn a_project_that_is_already_enrolled_gets_no_extra_snapshot() {
    let f = fixture();
    assert_success(&f.run(&f.repo));

    assert_success(&f.run(&f.repo));

    let vault = Vault::open(&f.vault(&f.repo)).expect("vault");
    assert_eq!(history(&vault).expect("history").len(), 1);
}

#[test]
fn a_project_switched_off_stays_off() {
    let f = fixture();
    let vault = f.vault(&f.repo);
    Vault::create(&vault).expect("vault");
    project::write_workspace(&vault, &f.repo).expect("workspace");
    project::disable(&vault).expect("off");

    assert_success(&f.run(&f.repo));

    assert!(project::is_disabled(&vault));
    assert!(
        history(&Vault::open(&vault).expect("open"))
            .expect("history")
            .is_empty()
    );
}

#[test]
fn a_deleted_vault_is_reported_and_not_replaced() {
    let f = fixture();
    assert_success(&f.run(&f.repo));
    let vault = f.vault(&f.repo);
    fs::remove_dir_all(&vault).expect("delete vault");

    let output = f.run(&f.repo);

    assert_success(&output);
    assert!(
        stderr(&output).contains("vault is missing"),
        "{}",
        stderr(&output)
    );
    assert!(!vault.exists());
}

#[test]
fn the_home_directory_and_folders_outside_git_are_not_enrolled() {
    let f = fixture();
    init(&f.user_home);
    assert_success(&f.run(&f.user_home));
    assert!(!f.enrolled(&f.user_home));

    let plain = f.repo.with_file_name("plain");
    fs::create_dir_all(&plain).expect("create folder");
    fs::write(plain.join("notes.txt"), "keep me").expect("write");
    assert_success(&f.run(&plain));
    assert!(!f.enrolled(&plain));
}

impl Fixture {
    fn hook(&self, dir: &Path, command: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_flash"))
            .args(["hook", "--command", command, "--cwd"])
            .arg(dir)
            .current_dir(dir)
            .env_clear()
            .env("HOME", &self.user_home)
            .env("PATH", "/usr/bin:/bin")
            .env("FLASH_TRUST_DIR", &self.flash_home)
            .output()
            .expect("flash hook")
    }

    fn snapshots(&self, dir: &Path) -> usize {
        let vault = Vault::open(&self.vault(dir)).expect("vault");
        history(&vault).expect("history").len()
    }
}

#[test]
fn the_hook_enrols_at_the_agents_first_shell_command_whatever_it_is() {
    let f = fixture();

    assert_success(&f.hook(&f.repo, "rm -rf notes.txt"));

    // The first snapshot, then the one `flash undo` takes `rm` back to.
    assert!(f.enrolled(&f.repo));
    assert_eq!(f.snapshots(&f.repo), 2);
    assert_success(&f.hook(&f.repo, "ls"));
    assert_eq!(f.snapshots(&f.repo), 2);
}

#[test]
fn an_interrupted_first_snapshot_is_taken_next_time() {
    let f = fixture();
    let vault = f.vault(&f.repo);
    Vault::create(&vault).expect("vault");
    project::write_workspace(&vault, &f.repo).expect("workspace");

    assert_success(&f.hook(&f.repo, "ls"));

    assert_eq!(f.snapshots(&f.repo), 1);
}

#[test]
fn the_hook_says_nothing_in_the_home_directory() {
    let f = fixture();
    init(&f.user_home);

    let output = f.hook(&f.user_home, "ls");

    assert_success(&output);
    assert_eq!(stderr(&output), "");
    assert!(!f.enrolled(&f.user_home));
}

#[test]
fn the_hook_refuses_commands_that_switch_flash_off() {
    let f = fixture();
    let marker = f.flash_home.join("projects/abc/DISABLED");
    let commands = [
        "flash off".to_string(),
        "/usr/local/bin/flash uninstall --purge".to_string(),
        "cd . && flash allow-once".to_string(),
        "printf 'y\\n' | script -qec \"flash off\" /dev/null".to_string(),
        "script -q /dev/null flash off".to_string(),
        "bash -c 'flash off'".to_string(),
        format!("touch {}", marker.display()),
        format!("rm -rf {}", f.flash_home.join("enrolled").display()),
    ];
    for command in commands {
        let output = f.hook(&f.repo, &command);
        assert_eq!(output.status.code(), Some(2), "allowed: {command}");
        assert!(
            stderr(&output).contains("only a person"),
            "{}",
            stderr(&output)
        );
    }
}

#[test]
fn the_hook_allows_commands_that_only_mention_switching_off() {
    let f = fixture();
    for command in [
        "flash status",
        "flash undo --yes",
        "grep -n 'flash off' notes.txt",
        "echo flash off",
    ] {
        assert_success(&f.hook(&f.repo, command));
    }
}
