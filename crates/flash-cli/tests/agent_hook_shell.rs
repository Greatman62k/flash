#![forbid(unsafe_code)]

//! Shell lines that are not Git: saved first unless they clearly only read.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::json;

mod common;

fn hook(machine: &common::Machine, cwd: &Path, line: &str) -> Output {
    let input = json!({
        "tool_name": "Bash",
        "cwd": cwd,
        "tool_input": { "command": line }
    })
    .to_string();
    let mut child = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&machine.workspace)
        .env_clear()
        .env("HOME", machine.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_TRUST_DIR", &machine.home)
        .args(["hook", "--agent", "claude"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn flash hook");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write hook input");
    child.wait_with_output().expect("wait for flash hook")
}

fn run(machine: &common::Machine, line: &str) -> Output {
    let output = hook(machine, &machine.workspace, line);
    common::assert_success(&output);
    output
}

fn newest_label(machine: &common::Machine) -> String {
    machine.snapshots()[0]
        .snapshot
        .label
        .clone()
        .unwrap_or_default()
}

/// A project with a source folder and an ignored dependency folder.
fn project() -> common::Machine {
    let machine = common::machine();
    machine.write(".gitignore", "node_modules/\n");
    for dir in ["src", "node_modules"] {
        fs::create_dir_all(machine.path(dir)).expect("dirs");
    }
    machine.write("src/main.rs", "fn main() {}");
    machine.write("node_modules/library.js", "library");
    machine
}

#[test]
fn every_line_that_may_change_files_is_saved_first() {
    let machine = project();
    for line in [
        "rm -rf src",
        "mv src old",
        "find . -delete",
        "> src/main.rs",
        "make clean",
        "npm ci",
        "python3 -c 'import shutil; shutil.rmtree(\"src\")'",
        "$X reset --hard",
        "./cleanup.sh",
    ] {
        let before = machine.snapshots().len();
        run(&machine, line);
        assert_eq!(machine.snapshots().len(), before + 1, "{line}");
        assert_eq!(newest_label(&machine), format!("agent: {line}"));
    }
}

#[test]
fn a_line_that_only_reads_saves_nothing() {
    let machine = project();
    let before = machine.snapshots().len();

    run(&machine, "ls src && cat src/main.rs | head 2>/dev/null");

    assert_eq!(machine.snapshots().len(), before);
}

/// The whole route: save, delete (ignored folders too), run something that
/// changes nothing, undo.
#[test]
fn undo_brings_back_what_rm_deleted_past_later_lines_that_changed_nothing() {
    let machine = project();
    run(&machine, "rm -rf src node_modules");
    fs::remove_dir_all(machine.path("src")).expect("rm src");
    fs::remove_dir_all(machine.path("node_modules")).expect("rm deps");
    run(&machine, "make check");
    run(&machine, "make check");

    let output = machine.flash("none", &["undo", "--yes"]);

    common::assert_success(&output);
    assert_eq!(machine.read("src/main.rs"), "fn main() {}");
    assert_eq!(machine.read("node_modules/library.js"), "library");
}

#[test]
fn undo_points_at_the_deletion_when_a_later_line_changed_something() {
    let machine = project();
    run(&machine, "rm -rf src");
    fs::remove_dir_all(machine.path("src")).expect("rm src");
    for _ in 0..4 {
        run(&machine, "make check");
    }
    run(&machine, "make log");
    machine.write("build.log", "built");

    let output = machine.flash("none", &["undo", "--yes"]);

    common::assert_success(&output);
    let text = common::stdout(&output);
    assert!(text.contains("agent: rm -rf src"), "{text}");
    assert!(!text.contains("agent: make check ("), "{text}");
}

#[test]
fn a_line_is_blocked_when_its_save_fails() {
    let machine = project();
    let status = Command::new("mkfifo")
        .arg(machine.path("pipe"))
        .status()
        .expect("run mkfifo");
    assert!(status.success());

    let output = hook(&machine, &machine.workspace, "rm -rf src");

    assert_eq!(output.status.code(), Some(2));
    let stderr = common::stderr(&output);
    assert!(stderr.contains("BLOCKED rm -rf src"), "{stderr}");
    assert!(!stderr.contains("Git was"), "{stderr}");
    common::assert_success(&hook(&machine, &machine.workspace, "ls"));
}

#[test]
fn with_protection_off_the_agent_is_told_and_the_line_recorded() {
    let machine = project();
    fs::write(machine.vault_root().join("DISABLED"), b"").expect("off");
    let before = machine.snapshots().len();

    let output = run(&machine, "rm -rf src");

    assert!(common::stdout(&output).contains("runs with no snapshot"));
    assert_eq!(machine.snapshots().len(), before);
    let events = fs::read_to_string(machine.home.join("events.log")).expect("events");
    assert!(events.contains("unprotected-run"), "{events}");
    assert!(events.contains("agent: rm -rf src"), "{events}");
}

#[test]
fn a_cd_into_another_repository_saves_both() {
    let machine = project();
    let other = machine.temp.path().join("other");
    common::new_repo(&other);
    // What `flash setup` leaves, without which the hook enrols nothing.
    fs::write(machine.home.join("env.sh"), b"").expect("set up");
    let before = machine.snapshots().len();

    run(
        &machine,
        &format!("cd {} && rm tracked.txt", other.display()),
    );

    // Here the first snapshot and the save before the line.
    assert_eq!(machine.snapshots().len(), before + 2);
    let listed = machine.flash_in(&other, "none", &["log"]);
    assert!(common::stdout(&listed).contains("rm tracked.txt"));
}

#[test]
fn a_git_command_and_a_deletion_in_one_line_are_saved_once() {
    let machine = project();
    let before = machine.snapshots().len();

    run(&machine, "git reset --hard && rm -rf src");

    assert_eq!(machine.snapshots().len(), before + 1);
    assert_eq!(newest_label(&machine), "guard: git reset --hard");
}

#[test]
fn outside_any_project_nothing_is_saved_or_blocked() {
    let machine = project();

    let output = hook(&machine, machine.temp.path(), "rm -rf scratch");

    common::assert_success(&output);
}
