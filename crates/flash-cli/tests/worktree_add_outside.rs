//! `git worktree add` with a destination outside the project: allowed only when
//! it is new or an empty folder, and said to have no snapshot of its own.

use std::fs;
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

mod common;

use common::linked::commit_file;
use common::{Machine, assert_success, machine, stderr};

const NOTE: &str = "has no snapshot yet";

/// A folder beside the project.
fn beside(m: &Machine, name: &str) -> PathBuf {
    m.workspace.with_file_name(name)
}

fn add(m: &Machine, destination: &str) -> Output {
    m.guard(&["worktree", "add", destination])
}

fn saves(m: &Machine) -> usize {
    common::linked::vault_of(m, &m.workspace)
        .read_head()
        .into_iter()
        .count()
        + flash_engine::history(&common::linked::vault_of(m, &m.workspace))
            .expect("history")
            .len()
}

fn assert_blocked(m: &Machine, destination: &str) {
    let output = add(m, destination);
    assert!(!output.status.success(), "{destination} was allowed");
    let text = stderr(&output);
    assert!(text.contains("outside protected project"), "{text}");
    assert!(!text.contains(NOTE), "{text}");
}

#[test]
fn a_new_sibling_folder_is_allowed_after_a_save_and_said_to_be_uncovered() {
    let m = machine();
    let before = saves(&m);
    let output = add(&m, "../feature");
    assert_success(&output);
    assert!(saves(&m) > before, "the main project was not saved first");
    assert!(beside(&m, "feature").join("tracked.txt").is_file());
    let text = stderr(&output);
    assert!(text.contains(NOTE), "{text}");
    assert!(text.contains("flash on"), "{text}");
}

#[test]
fn an_empty_folder_outside_is_allowed() {
    let m = machine();
    fs::create_dir(beside(&m, "feature")).expect("create");
    assert_success(&add(&m, "../feature"));
    assert!(beside(&m, "feature").join("tracked.txt").is_file());
}

#[test]
fn a_folder_with_anything_in_it_is_blocked_and_untouched() {
    let m = machine();
    fs::create_dir(beside(&m, "feature")).expect("create");
    fs::write(beside(&m, "feature").join(".env"), "secret").expect("write");
    assert_blocked(&m, "../feature");
    assert_eq!(
        fs::read_to_string(beside(&m, "feature").join(".env")).expect("read"),
        "secret"
    );
}

#[test]
fn a_file_or_a_symlink_outside_is_blocked() {
    let m = machine();
    fs::write(beside(&m, "file"), "keep").expect("write");
    fs::create_dir(beside(&m, "empty")).expect("create");
    symlink(beside(&m, "empty"), beside(&m, "link")).expect("symlink");
    symlink(beside(&m, "missing"), beside(&m, "dangling")).expect("symlink");
    symlink(beside(&m, "empty"), m.path("inside-link")).expect("symlink");
    assert_blocked(&m, "../file");
    assert_blocked(&m, "../link");
    assert_blocked(&m, "../link/");
    assert!(!add(&m, "../dangling").status.success());
    assert!(!beside(&m, "missing").exists());
    assert_blocked(&m, "inside-link");
    assert_eq!(fs::read_dir(beside(&m, "empty")).expect("list").count(), 0);
}

#[test]
fn a_new_folder_in_flashs_own_data_folder_is_blocked() {
    let m = machine();
    let target = m.home.join("projects").join("feature");
    assert_blocked(&m, target.to_str().expect("UTF-8"));
    assert!(!target.exists());
}

#[test]
fn a_destination_inside_the_project_gets_no_note() {
    let m = machine();
    let output = add(&m, "inside");
    assert_success(&output);
    assert!(!stderr(&output).contains(NOTE), "{}", stderr(&output));
}

/// Real Git reads `--orphan` as a flag, so the path after it is the destination.
#[test]
fn the_orphan_flag_does_not_hide_the_destination() {
    let m = machine();
    fs::create_dir(beside(&m, "full")).expect("create");
    fs::write(beside(&m, "full").join("keep"), "keep").expect("write");
    let blocked = m.guard(&["worktree", "add", "--orphan", "../full"]);
    assert!(!blocked.status.success());
    assert!(
        stderr(&blocked).contains("outside protected project"),
        "{}",
        stderr(&blocked)
    );
}

/// `flash undo` of the add restores `.git` exactly, so it takes away the new
/// branch and Git's record of the worktree. The files stay, and restoring the
/// snapshot that undo saved first brings both back.
#[test]
fn undoing_the_add_unlinks_the_worktree_and_the_saved_state_relinks_it() {
    let m = machine();
    assert_success(&add(&m, "../feature"));
    let worktree = beside(&m, "feature");
    commit_file(&worktree, "new.txt", "work");
    let admin = m.path(".git/worktrees/feature");
    let branch = m.path(".git/refs/heads/feature");
    let tip = fs::read_to_string(&branch).expect("branch");

    let output = m.flash("y\n", &["undo", "--yes"]);
    assert_success(&output);
    assert!(!admin.exists() && !branch.exists());
    assert!(worktree.join("new.txt").is_file());

    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        stderr(&output)
    );
    let saved = said
        .split("pre-restore snapshot ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .expect("the snapshot saved before the undo");
    assert_success(&m.flash("none", &["restore", saved, "--in-place", "--yes"]));
    assert_eq!(fs::read_to_string(&branch).expect("branch"), tip);
    common::git(&worktree, &["status"]);
}

/// What an agent does next: a first guarded command and a commit in there.
#[test]
fn guarded_commands_work_in_the_new_worktree() {
    let m = machine();
    assert_success(&add(&m, "../feature"));
    let worktree = beside(&m, "feature");
    fs::write(worktree.join("new.txt"), "work").expect("write");
    assert_success(&m.guard_in(&worktree, &["add", "new.txt"]));
    assert_success(&m.guard_in(&worktree, &["commit", "-m", "work"]));
    assert_success(&m.guard_in(&worktree, &["reset", "--hard", "HEAD~1"]));
}

fn hook(m: &Machine, cwd: &Path, command: &str) -> Output {
    let payload = serde_json::json!({
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "cwd": cwd,
        "tool_input": { "command": command },
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_flash"))
        .args(["hook", "--agent", "claude"])
        .current_dir(cwd)
        .env_clear()
        .env("HOME", m.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("FLASH_TRUST_DIR", &m.home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn hook");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(payload.to_string().as_bytes())
        .expect("write payload");
    child.wait_with_output().expect("run hook")
}

/// Claude Code shows the model a hook's stdout, not the stderr of an allow.
#[test]
fn an_agent_hook_passes_the_note_to_the_model_for_every_new_worktree() {
    let m = machine();
    for command in [
        "/usr/bin/git worktree add ../one",
        "/usr/bin/git reset --hard && /usr/bin/git worktree add ../two",
    ] {
        let output = hook(&m, &m.workspace, command);
        assert_success(&output);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("additionalContext"), "{stdout}");
        assert!(stdout.contains(NOTE), "{stdout}");
    }
}
