//! Linked-worktree fixtures shared by the paired-checkpoint tests.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use flash_cli::{enrolled, project};
use flash_engine::Vault;

use super::{Machine, find_git, git};

pub fn git_out(dir: &Path, args: &[&str]) -> String {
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
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// What `flash on` inside a checkout creates: its own vault and record.
pub fn enrol(m: &Machine, path: &Path) -> PathBuf {
    let path = fs::canonicalize(path).expect("canonicalize checkout");
    let vault_root = project::vault_path(&m.home, &path).expect("vault path");
    Vault::create(&vault_root).expect("create vault");
    project::write_workspace(&vault_root, &path).expect("write workspace marker");
    enrolled::refresh(&m.home, &path).expect("write enrolment record");
    path
}

/// A linked worktree of the machine's repository on a new branch `name`, with
/// its own enrolled vault.
pub fn linked(m: &Machine, name: &str) -> PathBuf {
    let path = m.temp.path().join(name);
    git(
        &m.workspace,
        &["worktree", "add", "-b", name, path.to_str().expect("UTF-8")],
    );
    enrol(m, &path)
}

pub fn commit_file(dir: &Path, name: &str, contents: &str) {
    fs::write(dir.join(name), contents).expect("write file");
    git(dir, &["add", name]);
    git(dir, &["commit", "-m", name]);
}

pub fn vault_of(m: &Machine, workspace: &Path) -> Vault {
    Vault::open(&project::vault_path(&m.home, workspace).expect("vault path")).expect("open vault")
}

pub fn undo(m: &Machine, dir: &Path) -> Output {
    m.flash_in(dir, "none", &["undo", "--yes"])
}
