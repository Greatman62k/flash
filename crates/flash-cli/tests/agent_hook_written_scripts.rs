#![forbid(unsafe_code)]
#![cfg(unix)]

//! A script the line writes is not on disk when the hook runs, but its text is
//! on the line. What it names is saved, and nothing more is refused.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::json;

#[allow(dead_code)]
mod agent_hook_machine;
mod agent_hook_util;
mod common;

use agent_hook_machine::{Machine, blocked, machine};

fn said(output: &Output) -> String {
    format!("{}{}", common::stdout(output), common::stderr(output))
}

fn log(machine: &Machine, dir: &Path) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(dir)
        .env_clear()
        .env("HOME", &machine.home)
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_HOME", &machine.flash_home)
        .env("FLASH_TRUST_DIR", &machine.trust_dir)
        .arg("log")
        .output()
        .expect("log");
    said(&output)
}

/// A loose file in the home folder, which is in no project.
fn loose(machine: &Machine) -> PathBuf {
    let file = machine.home.join("loose/notes.txt");
    fs::create_dir_all(file.parent().expect("parent")).expect("dir");
    fs::write(&file, "precious").expect("file");
    file
}

fn assert_copied(lines: &[&str]) {
    let mut missed = Vec::new();
    for line in lines {
        let machine = machine();
        loose(&machine);
        let output = machine.shell(line);
        assert!(!blocked(&output), "{line}: {}", said(&output));
        if !said(&output).contains("Flash copied 1 file") {
            missed.push(*line);
        }
    }
    assert!(missed.is_empty(), "not copied: {missed:#?}");
}

#[test]
fn a_script_written_and_run_on_one_line_has_its_files_copied() {
    assert_copied(&[
        "echo 'rm ~/loose/notes.txt' > s.sh; sh s.sh",
        "echo 'rm ~/loose/notes.txt' >s.sh && bash -e ./s.sh",
        "printf 'rm %s\\n' '~/loose/notes.txt' > s.sh; . ./s.sh",
        "printf '#!/bin/sh\\nrm ~/loose/notes.txt\\n' > s.sh; chmod +x s.sh; ./s.sh",
        "echo 'rm ~/loose/notes.txt' | tee s.sh >/dev/null; sh s.sh",
        "{ echo 'rm ~/loose/notes.txt'; } > s.sh; sh s.sh",
        "cat <<< 'rm ~/loose/notes.txt' > s.sh; sh s.sh",
        "echo 'cd ~/loose' > s.sh; echo 'rm notes.txt' >> s.sh; sh s.sh",
    ]);
}

#[test]
fn a_written_script_run_by_another_program_has_its_files_copied() {
    assert_copied(&[
        "echo 'rm ~/loose/notes.txt' > s.sh; echo s.sh | xargs sh",
        "echo 'rm ~/loose/notes.txt' > s.sh; find . -name s.sh -exec sh {} \\;",
        "printf 'all:\\n\\trm ~/loose/notes.txt\\n' > Makefile; make",
        "echo 'all:; rm ~/loose/notes.txt' > Makefile && make -s all",
        "bash -c \"echo 'rm ~/loose/notes.txt' > s.sh; sh s.sh\"",
    ]);
}

#[test]
fn a_project_a_written_script_reaches_is_saved_first() {
    let machine = machine();
    let other = machine.home.join("other");
    fs::create_dir_all(&other).expect("dir");
    common::new_repo(&other);
    fs::write(other.join("work.txt"), "work").expect("file");
    let payload = json!({ "tool_name": "Bash", "cwd": other, "tool_input": { "command": "ls" } });
    common::assert_success(&machine.hook("claude", &other, &payload));
    fs::write(other.join("work.txt"), "later work").expect("file");
    let before = log(&machine, &other).lines().count();
    let output = machine.shell("echo 'rm ~/other/work.txt' > s.sh; sh s.sh");
    assert!(!blocked(&output), "{}", said(&output));
    assert!(
        log(&machine, &other).lines().count() > before,
        "no snapshot: {}",
        said(&output)
    );
}

/// Text that is only printed, or written and never run, is left alone.
#[test]
fn printed_text_is_not_read_as_commands() {
    for line in [
        "echo 'rm ~/loose/notes.txt'; sh -c true",
        "echo 'rm ~/loose/notes.txt' > note.md",
    ] {
        let machine = machine();
        loose(&machine);
        let output = machine.shell(line);
        assert!(!blocked(&output), "{line}: {}", said(&output));
        assert!(
            !said(&output).contains("Flash copied"),
            "{line}: {}",
            said(&output)
        );
    }
}

/// The warning for a script the hook could not read before the line runs.
const UNWRITTEN: &str = "a script this line writes";

/// The lines that are warned about, in a project that holds `s.sh`.
fn warned<'a>(lines: &[&'a str]) -> Vec<&'a str> {
    let machine = machine();
    fs::write(machine.project.join("s.sh"), "true\n").expect("script");
    lines
        .iter()
        .copied()
        .filter(|line| {
            let output = machine.shell(line);
            assert!(!blocked(&output), "{line}: {}", said(&output));
            said(&output).contains(UNWRITTEN)
        })
        .collect()
}

#[test]
fn a_script_a_program_makes_and_the_line_runs_is_warned_about() {
    let lines = [
        "python3 -c \"open('g.sh','w').write('x')\"; sh g.sh",
        "python3 gen.py && bash -e ./g.sh",
        "python3 gen.py; ./g.sh",
        "tar xf a.tar && . ./env.sh",
        "python3 gen.py; sh < g.sh",
        "bash -c 'python3 gen.py; sh g.sh'",
        // Already there, so what the hook reads is the old text.
        "python3 -c \"open('s.sh','w').write('x')\"; sh s.sh",
    ];
    assert_eq!(warned(&lines), lines);
}

#[test]
fn running_scripts_no_program_on_the_line_makes_is_not_warned_about() {
    let lines = [
        "sh s.sh",
        "chmod +x s.sh && ./s.sh",
        "python3 -c 'print(1)'; sh s.sh",
        "sh missing.sh",
        "sh < missing.sh",
        "cat missing.sh | sh",
        "sh < s.sh",
        "cd . && sh missing.sh",
        "[ -f .env ] && . ./.env",
        "test -f x.sh && sh x.sh",
        "if [ -f x.sh ]; then . ./x.sh; fi",
        ". ./.venv/bin/activate && python3 -V",
        "cargo build && ./target/debug/tool",
    ];
    assert_eq!(warned(&lines), Vec::<&str>::new());
}
