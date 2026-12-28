#![forbid(unsafe_code)]

//! Files outside every project are copied before a call that may change them,
//! and `flash home restore` brings them back.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde_json::json;

#[allow(dead_code)] // Only part of the shared fixture is used here.
mod agent_hook_machine;
mod agent_hook_util;
mod common;

use agent_hook_machine::{Machine, blocked, machine};

/// Run `line` through the hook as Claude Code would, from `cwd` under home.
fn hook(machine: &Machine, cwd: &str, line: &str) -> String {
    let cwd = machine.home.join(cwd);
    let payload = json!({
        "tool_name": "Bash",
        "cwd": cwd,
        "tool_input": { "command": machine.line(line) }
    });
    let output = machine.hook("claude", &cwd, &payload);
    common::assert_success(&output);
    common::stdout(&output)
}

fn write(machine: &Machine, name: &str, text: &str) -> PathBuf {
    let path = machine.home.join(name);
    fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    fs::write(&path, text).expect("write");
    path
}

fn flash(machine: &Machine, args: &[&str]) -> String {
    let output = agent_hook_util::run_flash(
        &machine.home,
        &machine.flash_home,
        &machine.trust_dir,
        "y\n",
        args,
    );
    common::assert_success(&output);
    common::stdout(&output)
}

/// Put back every listed copy, newest first, so the oldest content wins.
fn restore_all(machine: &Machine) {
    let listed = flash(machine, &["home"]);
    let ids: Vec<&str> = listed
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|word| word.len() == 64)
        .collect();
    assert!(!ids.is_empty(), "{listed}");
    for id in ids {
        flash(machine, &["home", "restore", id, "--yes"]);
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|error| format!("<{error}>"))
}

#[test]
fn a_named_file_is_copied_and_comes_back() {
    let machine = machine();
    let notes = write(&machine, "notes.txt", "plan");
    let said = hook(&machine, "project", "rm ~/notes.txt");
    assert!(said.contains("flash home restore"), "{said}");
    fs::remove_file(&notes).expect("the command");

    restore_all(&machine);
    assert_eq!(read(&notes), "plan");
}

#[test]
fn a_copy_is_listed_with_its_real_age() {
    let machine = machine();
    write(&machine, "notes.txt", "plan");
    hook(&machine, "project", "rm ~/notes.txt");

    let listed = flash(&machine, &["home"]);
    let age = listed.split_whitespace().nth(1).expect("an age");
    let seconds = age.strip_suffix('s').and_then(|n| n.parse::<u64>().ok());
    assert!(seconds.is_some_and(|n| n < 60), "{listed}");
}

#[test]
fn folders_and_patterns_are_copied_whole() {
    let machine = machine();
    let deep = write(&machine, "Documents/a/b/deep.txt", "deep");
    let log = write(&machine, "logs/x.log", "x");
    let other = write(&machine, "logs/keep.txt", "keep");
    hook(&machine, "project", "rm -rf ~/Documents ~/logs/*.log");
    fs::remove_dir_all(machine.home.join("Documents")).expect("command");
    fs::remove_file(&log).expect("command");
    fs::write(&other, "newer").expect("unrelated change");

    restore_all(&machine);
    assert_eq!(read(&deep), "deep");
    assert_eq!(read(&log), "x");
    assert_eq!(read(&other), "newer", "the pattern does not name it");
}

#[test]
fn a_program_run_in_the_home_folder_has_its_files_copied() {
    let machine = machine();
    let dot = write(&machine, ".profile-notes", "dot");
    let loose = write(&machine, "todo", "todo");
    let below = write(&machine, "Music/song", "la");
    // The line names no file at all.
    hook(&machine, "", "python3 tidy.py");
    fs::write(&dot, "gone").expect("command");
    fs::remove_file(&loose).expect("command");
    fs::write(&below, "gone").expect("command");

    restore_all(&machine);
    assert_eq!(read(&dot), "dot");
    assert_eq!(read(&loose), "todo");
    assert_eq!(
        read(&below),
        "gone",
        "subfolders of the home folder are not"
    );
}

/// How many files the newest warning said were copied.
fn copied_none(said: &str) -> bool {
    !said.contains("Flash copied")
}

#[test]
fn a_program_in_a_plain_folder_copies_only_what_the_line_names() {
    let machine = machine();
    let script = write(&machine, "Downloads/tidy.py", "tidy");
    write(&machine, "Downloads/photo.jpg", "photo");
    let said = hook(&machine, "Downloads", "python3 tidy.py");
    assert!(said.contains("Flash copied 1 file there"), "{said}");
    assert!(said.contains("other files in ~/Downloads"), "{said}");
    fs::remove_file(&script).expect("command");
    restore_all(&machine);
    assert_eq!(read(&script), "tidy");
}

#[test]
fn a_line_that_names_nothing_is_only_warned_about() {
    let machine = machine();
    write(&machine, "scripts/lib/util.sh", "util");
    for (cwd, line) in [
        ("scripts", "make clean"),
        ("project", "cd ~/scripts && make clean"),
    ] {
        let said = hook(&machine, cwd, line);
        assert!(copied_none(&said), "{line}: {said}");
        assert!(said.contains("cannot be undone"), "{line}: {said}");
        assert!(said.contains("~/scripts"), "{line}: {said}");
    }
}

#[test]
fn a_file_named_in_a_plain_folder_is_copied_without_a_warning_about_the_rest() {
    let machine = machine();
    let photo = write(&machine, "Downloads/photo.jpg", "photo");
    let said = hook(&machine, "project", "rm ~/Downloads/photo.jpg");
    assert!(said.contains("Flash copied 1 file there"), "{said}");
    assert!(!said.contains("other files in"), "{said}");
    fs::remove_file(&photo).expect("command");
    restore_all(&machine);
    assert_eq!(read(&photo), "photo");
}

#[test]
fn relative_names_and_patterns_count_as_named() {
    let machine = machine();
    let file = write(&machine, "Downloads/sub/a.txt", "a");
    for line in [
        "rm sub/a.txt",
        "rm -r sub",
        "rm -r .",
        "rm sub/*.txt",
        "cd sub && rm a.txt",
        "cd sub && rm *",
    ] {
        let said = hook(&machine, "Downloads", line);
        assert!(said.contains("Flash copied 1 file there"), "{line}: {said}");
    }
    assert_eq!(read(&file), "a");
}

#[test]
fn an_edit_is_copied_first() {
    let machine = machine();
    let notes = write(&machine, "notes.txt", "before");
    let input = json!({ "file_path": notes, "content": "after" });
    common::assert_success(&machine.claude("Write", &input));
    fs::write(&notes, "after").expect("edit");

    restore_all(&machine);
    assert_eq!(read(&notes), "before");
}

#[test]
fn a_script_the_line_runs_is_read_for_where_it_goes() {
    let machine = machine();
    let data = write(&machine, "plain/data/rows.csv", "rows");
    write(
        &machine,
        "project/clean.sh",
        "#!/bin/sh\ncd ../plain\nrm -r data\n",
    );
    write(&machine, "project/env.sh", "cd \"$HOME/plain\"\n");
    for line in [
        "./clean.sh",
        "bash clean.sh",
        "source env.sh && rm -r data",
        ". ./env.sh; rm -r data",
    ] {
        fs::create_dir_all(data.parent().expect("parent")).expect("dir");
        fs::write(&data, line).expect("write");
        hook(&machine, "project", line);
        fs::remove_file(&data).expect("command");

        // The newest copy is this line's.
        let listed = flash(&machine, &["home"]);
        let id = listed.split_whitespace().next().expect("an id");
        flash(&machine, &["home", "restore", id, "--yes"]);
        assert_eq!(read(&data), line, "{line}");
    }
}

#[test]
fn a_script_that_goes_to_its_own_folder_is_followed_there() {
    let machine = machine();
    let data = write(&machine, "tools/out/result", "r");
    write(
        &machine,
        "tools/wipe.sh",
        "cd \"$(dirname \"$0\")\"\nrm -r out\n",
    );
    hook(&machine, "project", "bash ~/tools/wipe.sh");
    fs::remove_file(&data).expect("command");

    restore_all(&machine);
    assert_eq!(read(&data), "r");
}

#[test]
fn reading_copies_nothing() {
    let machine = machine();
    write(&machine, "notes.txt", "plan");
    hook(&machine, "", "cat notes.txt && ls");
    assert!(!machine.flash_home.join("home-files").exists());
}

#[test]
fn a_saved_project_inside_a_named_folder_is_not_copied_again() {
    let machine = machine();
    write(&machine, "work/notes.txt", "plan");
    let repo = machine.home.join("work/repo");
    fs::create_dir_all(&repo).expect("dir");
    common::new_repo(&repo);
    write(&machine, "work/repo/code.rs", "code");
    hook(&machine, "work/repo", "rm code.rs");
    hook(&machine, "project", "rm -rf ~/work");
    let listed = flash(&machine, &["home"]);
    let id = listed.split_whitespace().next().expect("an id");
    let files = flash(&machine, &["home", "show", id]);
    assert!(files.contains("~/work/notes.txt"), "{files}");
    assert!(!files.contains("code.rs"), "{files}");
}

#[test]
fn a_restore_that_was_not_confirmed_changes_nothing() {
    let machine = machine();
    let notes = write(&machine, "notes.txt", "plan");
    hook(&machine, "project", "rm ~/notes.txt");
    fs::write(&notes, "newer").expect("change");
    let listed = flash(&machine, &["home"]);
    let id = listed.split_whitespace().next().expect("an id");
    let output = agent_hook_util::run_flash(
        &machine.home,
        &machine.flash_home,
        &machine.trust_dir,
        "n\n",
        &["home", "restore", id],
    );
    assert!(!output.status.success());
    assert_eq!(read(&notes), "newer");

    let only = flash(&machine, &["home", "restore", id, "~/notes.txt", "--yes"]);
    assert!(only.contains("Put back 1"), "{only}");
    assert_eq!(read(&notes), "plan");
}

#[test]
fn purging_removes_the_copies() {
    let machine = machine();
    write(&machine, "notes.txt", "plan");
    hook(&machine, "project", "rm ~/notes.txt");
    assert!(machine.flash_home.join("home-files").is_dir());
    flash(&machine, &["uninstall", "--purge", "--yes"]);
    assert!(!machine.flash_home.join("home-files").exists());
}

#[test]
fn a_file_too_large_to_copy_is_named() {
    let machine = machine();
    let big = machine.home.join("disk.img");
    fs::File::create(&big)
        .and_then(|file| file.set_len(60 * 1024 * 1024))
        .expect("big file");
    let said = hook(&machine, "project", "rm ~/disk.img");
    assert!(said.contains("NOT copied"), "{said}");
    assert!(said.contains("disk.img"), "{said}");
}

#[test]
fn an_agent_may_not_remove_the_copies() {
    let machine = machine();
    write(&machine, "notes.txt", "plan");
    hook(&machine, "project", "rm ~/notes.txt");
    let output = machine.shell(&machine.line("rm -rf {flash}/home-files"));
    assert!(blocked(&output), "{}", common::stderr(&output));
}

#[test]
fn a_script_that_deletes_somewhere_unknown_is_warned_about() {
    let machine = machine();
    write(
        &machine,
        "project/wipe.sh",
        "cd \"$SOMEWHERE\"\nrm -r out\n",
    );
    write(&machine, "project/build.sh", "cd \"$SOMEWHERE\"\nmake\n");
    let said = hook(&machine, "project", "bash wipe.sh");
    assert!(said.contains("could not work out"), "{said}");
    let said = hook(&machine, "project", "bash build.sh");
    assert!(!said.contains("could not work out"), "{said}");
}

/// A folder beside the home folder, in no project, holding one file.
fn elsewhere(machine: &Machine) -> (PathBuf, PathBuf) {
    let dir = machine.home.parent().expect("temp").join("elsewhere");
    fs::create_dir_all(&dir).expect("dir");
    let dir = dir.canonicalize().expect("real");
    let file = dir.join("data.csv");
    fs::write(&file, "rows").expect("write");
    (dir, file)
}

const OUTSIDE: &str = "outside your home folder";

#[test]
fn a_change_outside_the_home_folder_is_warned_about() {
    let machine = machine();
    let (dir, file) = elsewhere(&machine);
    for (cwd, line, note) in [
        (
            "project",
            format!("rm {}", file.display()),
            "Flash copied 1",
        ),
        (
            "project",
            format!("echo new > {}", file.display()),
            "Flash copied 1",
        ),
        // Only run there: nothing is named, so nothing is copied.
        (
            dir.to_str().expect("utf-8"),
            "make clean".to_string(),
            "no copy",
        ),
    ] {
        let said = hook(&machine, cwd, &line);
        assert!(said.contains(OUTSIDE), "{line}: {said}");
        assert!(said.contains("elsewhere"), "{line}: {said}");
        assert!(said.contains(note), "{line}: {said}");
    }
}

#[test]
fn an_edit_outside_the_home_folder_is_warned_about() {
    let machine = machine();
    let (_, file) = elsewhere(&machine);
    let input = json!({ "file_path": file, "content": "new" });
    let output = machine.claude("Write", &input);
    common::assert_success(&output);
    let said = common::stdout(&output);
    assert!(said.contains(OUTSIDE), "{said}");
}

#[test]
fn a_home_file_and_an_outside_file_are_both_reported() {
    let machine = machine();
    let (_, file) = elsewhere(&machine);
    write(&machine, "notes.txt", "plan");
    let line = format!("rm ~/notes.txt {}", file.display());
    let said = hook(&machine, "project", &line);
    assert!(said.contains("Flash copied 1 file there"), "{said}");
    assert!(said.contains(OUTSIDE), "{said}");
}

#[test]
fn nothing_is_said_about_reads_devices_new_files_or_projects_elsewhere() {
    let machine = machine();
    let (dir, file) = elsewhere(&machine);
    let repo = machine.home.parent().expect("temp").join("repo");
    fs::create_dir_all(&repo).expect("dir");
    common::new_repo(&repo);
    fs::write(repo.join("code.txt"), "code").expect("write");
    for line in [
        format!("cat {}", file.display()),
        "make 2>/dev/null >/dev/null".to_string(),
        format!("touch {}/new.txt", dir.display()),
        format!("rm {}/code.txt", repo.display()),
    ] {
        let said = hook(&machine, "project", &line);
        assert!(!said.contains(OUTSIDE), "{line}: {said}");
    }
}

/// Run this as a user other than root: root may change everything.
#[test]
fn system_files_are_named_only_when_the_call_could_change_them() {
    let machine = machine();
    let uid = |path: &Path| fs::metadata(path).expect("metadata").uid();
    if uid(Path::new("/etc/hosts")) == uid(&machine.home) {
        eprintln!("skipped: this user owns the system files");
        return;
    }
    for line in [
        "cp /etc/hosts .",
        ". /etc/os-release; echo done > out.txt",
        "source /etc/profile && make",
    ] {
        let said = hook(&machine, "project", line);
        assert!(!said.contains(OUTSIDE), "{line}: {said}");
    }
    let said = hook(&machine, "project", "sudo rm /etc/hosts");
    assert!(said.contains(OUTSIDE), "{said}");
    assert!(said.contains("/etc/hosts"), "{said}");
}
