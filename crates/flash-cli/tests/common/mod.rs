//! One registered Flash home and one enrolled project, driven through the real
//! binary. `FLASH_TRUST_DIR` stands in for the per-user registration directory
//! and `FLASH_TEST_TTY` for the terminal; both exist only in `test-seams`
//! builds, which `cargo test` enables.

#![allow(dead_code)]

use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use flash_cli::enrolled;
use flash_cli::project::{self, vault_path};
use flash_engine::Vault;
use flash_engine::history::{HistoryEntry, history};
use tempfile::{TempDir, tempdir};

pub mod linked;

pub fn find_git() -> PathBuf {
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

pub fn git(dir: &Path, args: &[&str]) {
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

/// A FIFO in a project makes every save of it fail.
pub fn make_fifo(path: &Path) {
    let status = Command::new("mkfifo")
        .arg(path)
        .status()
        .expect("run mkfifo");
    assert!(status.success());
}

pub struct Machine {
    pub temp: TempDir,
    /// The per-user directory a real machine reads from the password database.
    /// It is also the Flash home here.
    pub home: PathBuf,
    pub workspace: PathBuf,
}

/// A repository with one commit, no vault and no enrolment record.
pub fn new_repo(dir: &Path) {
    new_repo_with(dir, &[]);
}

/// Like [`new_repo`], with extra `git init` options (`--object-format=sha256`).
pub fn new_repo_with(dir: &Path, init_args: &[&str]) {
    fs::create_dir_all(dir).expect("create repo");
    let mut args = vec!["init", "-b", "main"];
    args.extend_from_slice(init_args);
    git(dir, &args);
    git(dir, &["config", "user.email", "flash@example.com"]);
    git(dir, &["config", "user.name", "Flash Test"]);
    fs::write(dir.join("tracked.txt"), b"tracked").expect("write tracked");
    git(dir, &["add", "tracked.txt"]);
    git(dir, &["commit", "-m", "init"]);
}

/// A registered home and a project enrolled the way `flash on` does it.
pub fn machine() -> Machine {
    machine_with(&[])
}

/// Like [`machine`], with extra `git init` options for the project.
pub fn machine_with(init_args: &[&str]) -> Machine {
    let temp = tempdir().expect("temp dir");
    let base = fs::canonicalize(temp.path()).expect("canonical temp dir");
    let home = base.join("user-data").join("flash");
    fs::create_dir_all(&home).expect("create home");
    fs::write(home.join("real-git"), find_git().as_os_str().as_bytes()).expect("write real-git");
    let workspace = base.join("repo");
    new_repo_with(&workspace, init_args);
    let vault_root = vault_path(&home, &workspace).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    project::write_workspace(&vault_root, &workspace).expect("write workspace");
    enrolled::refresh(&home, &workspace).expect("write enrolment record");
    Machine {
        temp,
        home,
        workspace,
    }
}

impl Machine {
    pub fn vault_root(&self) -> PathBuf {
        vault_path(&self.home, &self.workspace).expect("vault path")
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.workspace.join(name)
    }

    pub fn write(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.path(name);
        fs::write(&path, contents).expect("write file");
        path
    }

    pub fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).expect("read file")
    }

    /// The Git wrapper, as an agent's shell would run it, from the workspace.
    pub fn guard(&self, args: &[&str]) -> Output {
        self.guard_in(&self.workspace, args)
    }

    pub fn guard_in(&self, dir: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_flash"))
            .arg0("git")
            .current_dir(dir)
            .env_clear()
            .env("HOME", self.temp.path())
            .env("PATH", "/usr/bin:/bin")
            // A system config with filters or hooks makes every command "guarded".
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("FLASH_TRUST_DIR", &self.home)
            .args(args)
            .output()
            .expect("run guard")
    }

    /// `flash <args>` with `answer` standing in for the terminal (`none` for
    /// no terminal; anything else is the text a person would type).
    pub fn flash(&self, answer: &str, args: &[&str]) -> Output {
        self.flash_in(&self.workspace, answer, args)
    }

    pub fn flash_in(&self, dir: &Path, answer: &str, args: &[&str]) -> Output {
        self.flash_in_with(dir, answer, args, |_| {})
    }

    /// Like [`Machine::flash_in`], with a chance to add environment variables
    /// (for example `FLASH_TEST_EXE` or a fake `PATH`).
    pub fn flash_in_with(
        &self,
        dir: &Path,
        answer: &str,
        args: &[&str],
        configure: impl FnOnce(&mut Command),
    ) -> Output {
        let tty = if answer == "none" {
            PathBuf::from("none")
        } else {
            let path = self.temp.path().join("answer");
            fs::write(&path, answer).expect("write answer");
            path
        };
        let mut command = Command::new(env!("CARGO_BIN_EXE_flash"));
        command
            .current_dir(dir)
            .env_clear()
            .env("HOME", self.temp.path())
            .env("PATH", "/usr/bin:/bin")
            .env("FLASH_TRUST_DIR", &self.home)
            .env("FLASH_TEST_TTY", tty)
            .args(args);
        configure(&mut command);
        command.output().expect("run flash")
    }

    /// A second protected project beside the machine's own.
    pub fn other_project(&self) -> PathBuf {
        let other = self.workspace.with_file_name("other");
        new_repo(&other);
        let vault_root = vault_path(&self.home, &other).expect("vault path");
        Vault::create(&vault_root).expect("create vault");
        project::write_workspace(&vault_root, &other).expect("write workspace");
        enrolled::refresh(&self.home, &other).expect("write enrolment record");
        other
    }

    /// How many snapshots the project at `dir` has.
    pub fn saves_in(&self, dir: &Path) -> usize {
        let vault_root = vault_path(&self.home, dir).expect("vault path");
        let vault = Vault::open(&vault_root).expect("open vault");
        history(&vault).expect("read history").len()
    }

    /// Snapshots in the vault, newest first.
    pub fn snapshots(&self) -> Vec<HistoryEntry> {
        let vault = Vault::open(&self.vault_root()).expect("open vault");
        history(&vault).expect("read history")
    }
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

pub fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "stdout={} stderr={}",
        stdout(output),
        stderr(output)
    );
}

/// Variables through which Git starts another program, plus the config the
/// environment can inject. The guard reads them from its own environment, so a
/// developer's editor, pager or askpass must not change what a test expects.
const AMBIENT_TOOL_VARIABLES: &[&str] = &[
    "EDITOR",
    "VISUAL",
    "PAGER",
    "GIT_EDITOR",
    "GIT_SEQUENCE_EDITOR",
    "GIT_PAGER",
    "MANPAGER",
    "GIT_MAN_VIEWER",
    "BAT_PAGER",
    "LESS",
    "LESSOPEN",
    "LESSCLOSE",
    "GIT_EXTERNAL_DIFF",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "GIT_PROXY_COMMAND",
    "GIT_EXEC_PATH",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
];

/// Remove [`AMBIENT_TOOL_VARIABLES`] and every `GIT_TRACE*` variable from a
/// command that is about to run the guard.
pub fn without_ambient_tools(command: &mut Command) {
    for name in AMBIENT_TOOL_VARIABLES {
        command.env_remove(name);
    }
    for (name, _) in std::env::vars_os() {
        if name
            .to_str()
            .is_some_and(|name| name.starts_with("GIT_TRACE"))
        {
            command.env_remove(name);
        }
    }
}

/// Run `flash hook --agent <agent>` with JSON on stdin, as an agent does.
pub fn hook_with_stdin(machine: &Machine, agent: &str, input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&machine.workspace)
        .env_clear()
        .env("HOME", machine.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_TRUST_DIR", &machine.home)
        .args(["hook", "--agent", agent])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn flash hook");
    child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write hook input");
    child.wait_with_output().expect("wait for flash hook")
}

/// Number of Guard/timeline snapshots in the machine's vault.
pub fn snapshot_count(machine: &Machine) -> usize {
    machine.snapshots().len()
}
