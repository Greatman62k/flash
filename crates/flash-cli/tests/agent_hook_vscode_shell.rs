#![forbid(unsafe_code)]
// Real shells are found through /proc here; macOS uses ps and lsof.
#![cfg(target_os = "linux")]

//! A `cd` typed into a VS Code terminal is seen: the hook asks the running
//! shell where it is.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};

mod agent_hook_util;
mod common;

/// A shell like one in a VS Code terminal, taking typed lines.
struct Shell {
    child: Child,
    out: BufReader<std::process::ChildStdout>,
}

impl Shell {
    fn open(home: &Path, cwd: &Path, program: &str) -> Self {
        let mut child = Command::new(program)
            .current_dir(cwd)
            .env_clear()
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin")
            .env("TERM_PROGRAM", program_of_terminal(home))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start shell");
        let out = BufReader::new(child.stdout.take().expect("stdout"));
        let mut shell = Self { child, out };
        shell.typed("true");
        shell
    }

    /// Type a line and wait until the shell has run it.
    fn typed(&mut self, line: &str) {
        let input = self.child.stdin.as_mut().expect("stdin");
        writeln!(input, "{line}; echo __done__").expect("type");
        let mut answer = String::new();
        while !answer.contains("__done__") {
            answer.clear();
            assert!(self.out.read_line(&mut answer).expect("read") > 0);
        }
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `other-terminal` marks a home folder whose shells are not VS Code's.
fn program_of_terminal(home: &Path) -> &'static str {
    if home.join("other-terminal").exists() {
        "gnome"
    } else {
        "vscode"
    }
}

fn run(machine: &common::Machine, command: &str) -> String {
    let payload = json!({
        "hook_event_name": "PreToolUse",
        "session_id": "s",
        "tool_name": "run_in_terminal",
        "tool_input": {"command": command},
        "cwd": machine.workspace,
    });
    let output = common::hook_with_stdin(machine, "copilot", &payload.to_string());
    common::assert_success(&output);
    serde_json::from_slice::<Value>(&output.stdout)
        .ok()
        .and_then(|v| v["systemMessage"].as_str().map(ToOwned::to_owned))
        .unwrap_or_default()
}

#[test]
fn a_typed_cd_into_another_project_saves_it() {
    for program in ["bash", "sh"] {
        let machine = common::machine();
        let other = machine.other_project();
        let mut shell = Shell::open(machine.temp.path(), &machine.workspace, program);
        let before = machine.saves_in(&other);
        run(&machine, "rm notes.txt");
        assert_eq!(machine.saves_in(&other), before, "not there yet");

        shell.typed("cd ../other");
        run(&machine, "rm notes.txt");
        assert!(machine.saves_in(&other) > before, "{program}");
    }
}

#[test]
fn a_cd_inside_a_sourced_script_is_seen_on_the_next_line() {
    let machine = common::machine();
    let other = machine.other_project();
    fs::write(
        machine.temp.path().join("go.sh"),
        "target=../other\ncd \"$target\"\n",
    )
    .expect("script");
    let mut shell = Shell::open(machine.temp.path(), &machine.workspace, "bash");
    shell.typed(". ~/go.sh");
    let before = machine.saves_in(&other);
    run(&machine, "rm notes.txt");
    assert!(machine.saves_in(&other) > before);
}

#[test]
fn a_terminal_left_in_the_home_folder_has_the_named_file_copied() {
    let machine = common::machine();
    let home = machine.temp.path();
    let flash = &machine.home;
    let setup = agent_hook_util::run_flash(home, flash, flash, "n\n", &["setup", "--no-service"]);
    common::assert_success(&setup);
    fs::write(home.join("notes.txt"), "plan").expect("write");
    let mut shell = Shell::open(home, &machine.workspace, "bash");
    shell.typed("cd");
    let said = run(&machine, "rm notes.txt");
    assert!(said.contains("flash home restore"), "{said}");
}

#[test]
fn shells_of_other_terminals_are_not_followed() {
    let machine = common::machine();
    let other = machine.other_project();
    fs::write(machine.temp.path().join("other-terminal"), "").expect("mark");
    let mut shell = Shell::open(machine.temp.path(), &machine.workspace, "bash");
    shell.typed("cd ../other");
    let before = machine.saves_in(&other);
    run(&machine, "rm notes.txt");
    assert_eq!(machine.saves_in(&other), before);
}
