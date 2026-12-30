#![forbid(unsafe_code)]
// Terminals and shells are found through /proc here; macOS uses ps and lsof.
#![cfg(target_os = "linux")]

//! Folders a line reaches that neither its text nor the payload names: through a
//! jump tool or a shell function, a terminal that replaced `TERM_PROGRAM`, a
//! `tmux` or `screen` session, SSH to this machine, a container mount, or a
//! program that changes folder itself.
//!
//! A test whose tool is not installed says so and passes.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

mod common;

struct Setup {
    machine: common::Machine,
    home: PathBuf,
    other: PathBuf,
}

fn setup() -> Setup {
    let machine = common::machine();
    let other = machine.other_project();
    fs::write(other.join("notes.txt"), "n").expect("write");
    let home = machine.temp.path().canonicalize().expect("home");
    Setup {
        machine,
        home,
        other,
    }
}

impl Setup {
    /// The warning, if any, for an agent's line.
    fn run(&self, command: &str) -> String {
        let payload = json!({
            "hook_event_name": "PreToolUse",
            "session_id": "s",
            "tool_name": "run_in_terminal",
            "tool_input": {"command": command},
            "cwd": self.machine.workspace,
        });
        let output = common::hook_with_stdin(&self.machine, "copilot", &payload.to_string());
        common::assert_success(&output);
        serde_json::from_slice::<Value>(&output.stdout)
            .ok()
            .and_then(|v| v["systemMessage"].as_str().map(ToOwned::to_owned))
            .unwrap_or_default()
    }

    /// Whether running `command` takes a new save of the other project.
    fn saves_other(&self, command: &str) -> bool {
        let before = self.machine.saves_in(&self.other);
        self.run(command);
        self.machine.saves_in(&self.other) > before
    }

    fn command(&self, program: &str, terminal: &str) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(&self.machine.workspace)
            .env_clear()
            .env("HOME", self.machine.temp.path())
            .env("PATH", "/usr/bin:/bin")
            .env("TERM", "xterm")
            .env("SHELL", "/bin/sh")
            .env("TERM_PROGRAM", terminal);
        command
    }
}

fn installed(program: &str) -> bool {
    let found = ["/usr/bin", "/bin", "/usr/sbin"]
        .iter()
        .any(|dir| Path::new(dir).join(program).exists());
    if !found {
        eprintln!("skipped: {program} is not installed");
    }
    found
}

/// A process with a terminal of its own, running `line`.
struct Pty(Child);

impl Pty {
    fn open(mut script: Command, line: &str) -> Self {
        let child = script
            .args(["-qfc", line, "/dev/null"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .expect("script");
        Self(child)
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Wait for `ready`, which a shell or server reaches in its own time.
fn wait_for(ready: impl Fn() -> bool) {
    let started = Instant::now();
    while !ready() {
        assert!(started.elapsed() < Duration::from_secs(10), "not ready");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Wait until a shell has made `marker`, then give it a moment to settle.
fn made(marker: &Path) {
    wait_for(|| marker.exists());
    std::thread::sleep(Duration::from_millis(200));
}

#[test]
fn a_shell_function_or_alias_that_changes_folder_is_followed() {
    let s = setup();
    fs::write(
        s.home.join(".bashrc"),
        "alias there='cd ~/other'\nwork() {\n  cd ~/\"$1\" || return\n}\n",
    )
    .expect("rc");
    assert!(!s.saves_other("rm nothing"), "no jump yet");
    for line in [
        "there && rm notes.txt",
        "work other; rm notes.txt",
        "there; git reset --hard",
    ] {
        assert!(s.saves_other(line), "{line}");
    }
    assert!(s.saves_other("rm nothing"), "the shell stayed there");
}

#[test]
fn a_fish_function_and_a_folder_typed_alone_are_followed() {
    let s = setup();
    let functions = s.home.join(".config/fish/functions");
    fs::create_dir_all(&functions).expect("dir");
    fs::write(
        functions.join("away.fish"),
        "function away\n  cd ~/$argv[1]\nend\n",
    )
    .expect("function");
    assert!(s.saves_other("away other; and rm notes.txt"));
    assert!(s.saves_other("../other && rm notes.txt"));
}

#[test]
fn a_zoxide_jump_is_followed() {
    if !installed("zoxide") {
        return;
    }
    let s = setup();
    let added = s
        .command("zoxide", "x")
        .args(["add"])
        .arg(&s.other)
        .status()
        .expect("zoxide");
    assert!(added.success());
    assert!(s.saves_other("z oth && rm notes.txt"));
    let warned = s.run("z no-such-place && rm notes.txt");
    assert!(warned.contains("jumps somewhere"), "{warned}");
}

#[test]
fn a_z_and_an_autojump_database_are_followed() {
    let s = setup();
    fs::write(s.home.join(".z"), format!("{}|5|1\n", s.other.display())).expect("z");
    assert!(s.saves_other("z other && rm notes.txt"));

    fs::remove_file(s.home.join(".z")).expect("remove");
    if !installed("autojump") {
        return;
    }
    let added = s
        .command("autojump", "x")
        .env("AUTOJUMP_SOURCED", "1")
        .arg("--add")
        .arg(&s.other)
        .stdout(Stdio::null())
        .status()
        .expect("autojump");
    assert!(added.success());
    assert!(s.saves_other("j other && rm notes.txt"));
}

#[test]
fn a_terminal_that_replaced_term_program_is_found_by_its_parents() {
    let s = setup();
    // Install the stand-in atomically so process scanning cannot observe a
    // partially copied executable.
    let code = s.home.join("code");
    let staged_code = s.home.join("code.staged");
    fs::copy("/bin/sh", &staged_code).expect("copy");
    fs::rename(staged_code, &code).expect("install stand-in");
    let marker = s.home.join("there");
    let mut vscode = s.command(code.to_str().expect("path"), "not-vscode");
    let mut child = vscode
        .args(["-c", "script -qfc 'sh -i' /dev/null; true"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start");
    let input = child.stdin.as_mut().expect("stdin");
    writeln!(input, "cd ../other && touch '{}'", marker.display()).expect("type");
    made(&marker);
    let saved = s.saves_other("rm notes.txt");
    writeln!(child.stdin.as_mut().expect("stdin"), "exit").expect("exit");
    let _ = child.wait();
    assert!(saved);
}

/// A `tmux` server of its own, ended with the test.
struct Tmux<'a>(&'a Setup, PathBuf);

impl Tmux<'_> {
    fn start<'a>(s: &'a Setup, cwd: &Path) -> Tmux<'a> {
        let socket = s.home.join("tmux.sock");
        let started = s
            .command("tmux", "tmux")
            .arg("-S")
            .arg(&socket)
            .args(["-f", "/dev/null", "new-session", "-d", "-s", "w", "-c"])
            .arg(cwd)
            .status()
            .expect("tmux");
        assert!(started.success());
        std::thread::sleep(Duration::from_millis(500));
        Tmux(s, socket)
    }
}

impl Drop for Tmux<'_> {
    fn drop(&mut self) {
        let _ = self
            .0
            .command("tmux", "tmux")
            .arg("-S")
            .arg(&self.1)
            .arg("kill-server")
            .status();
    }
}

#[test]
fn a_tmux_session_open_in_a_vscode_terminal_is_found() {
    if !installed("tmux") {
        return;
    }
    let s = setup();
    let tmux = Tmux::start(&s, &s.other);
    assert!(!s.saves_other("rm notes.txt"), "no terminal holds it");
    let attach = format!("tmux -S {} attach", tmux.1.display());
    let _terminal = Pty::open(s.command("script", "vscode"), &attach);
    std::thread::sleep(Duration::from_millis(800));
    assert!(s.saves_other("rm notes.txt"));
}

#[test]
fn keys_sent_to_a_tmux_pane_are_checked_where_the_pane_is() {
    if !installed("tmux") {
        return;
    }
    let s = setup();
    let tmux = Tmux::start(&s, &s.other);
    let socket = tmux.1.display();
    let line = format!("tmux -S {socket} send-keys -t w 'rm notes.txt' Enter");
    assert!(s.saves_other(&line));

    // Switching Flash off through a pane is still refused.
    let payload = json!({
        "tool_name": "Bash",
        "tool_input": {"command": "tmux send-keys -t w 'flash off' Enter"},
        "cwd": s.machine.workspace,
    });
    let output = common::hook_with_stdin(&s.machine, "claude", &payload.to_string());
    assert_eq!(output.status.code(), Some(2), "{}", common::stderr(&output));
}

#[test]
fn a_screen_session_is_found() {
    if !installed("screen") {
        return;
    }
    let s = setup();
    let name = format!("flash-test-{}", std::process::id());
    let started = s
        .command("screen", "x")
        .current_dir(&s.other)
        .args(["-dmS", &name, "sh"])
        .status()
        .expect("screen");
    assert!(started.success());
    std::thread::sleep(Duration::from_millis(500));
    let saved = s.saves_other(&format!("screen -S {name} -X stuff 'rm notes.txt\\n'"));
    let _ = s
        .command("screen", "x")
        .args(["-S", &name, "-X", "quit"])
        .status();
    assert!(saved);
}

#[test]
fn ssh_to_this_machine_is_followed_and_to_another_is_said() {
    let s = setup();
    assert!(s.saves_other("ssh me@localhost 'cd other && rm notes.txt'"));
    fs::create_dir_all(s.home.join(".ssh")).expect("dir");
    fs::write(
        s.home.join(".ssh/config"),
        "Host me-too\n  HostName 127.0.0.1\n",
    )
    .expect("config");
    assert!(s.saves_other("ssh me-too 'rm other/notes.txt'"));
    let warned = s.run("ssh build.example.com 'rm -rf out'");
    assert!(warned.contains("build.example.com"), "{warned}");
    assert!(!s.run("ssh build.example.com ls").contains("build.example"));
}

#[test]
fn a_folder_mounted_into_a_container_is_saved() {
    let s = setup();
    for line in [
        "docker run --rm -v \"$HOME/other:/data\" alpine rm -rf /data",
        "docker run --mount type=bind,source=../other,target=/d alpine sh -c 'rm /d/*'",
        "podman run -v ../other:/data:z alpine true",
    ] {
        assert!(s.saves_other(line), "{line}");
    }
    assert!(!s.saves_other("docker run -v ../other:/data:ro alpine ls /data"));
}

#[test]
fn a_program_that_changes_folder_is_followed() {
    let s = setup();
    fs::write(
        s.machine.path("tidy.py"),
        "import os\nos.chdir('../other')\nos.remove('notes.txt')\n",
    )
    .expect("script");
    fs::write(
        s.machine.path("tidy.js"),
        "const fs = require('fs');\nprocess.chdir(__dirname + '/../other');\nfs.rmSync('notes.txt');\n",
    )
    .expect("script");
    for line in [
        "python3 tidy.py",
        "node tidy.js",
        "python3 -c \"import os; os.chdir('../other'); os.remove('notes.txt')\"",
    ] {
        assert!(s.saves_other(line), "{line}");
    }
}

#[test]
fn a_file_in_a_plain_folder_reached_by_a_program_is_copied() {
    let s = setup();
    let plain = s.home.join("papers");
    fs::create_dir_all(&plain).expect("dir");
    fs::write(plain.join("thesis.txt"), "words").expect("write");
    fs::write(
        s.machine.path("tidy.py"),
        "import os\nos.chdir(os.path.expanduser('~/papers'))\nos.remove('thesis.txt')\n",
    )
    .expect("script");
    let trust = json!({"tool_name": "Bash", "tool_input": {"command": "python3 tidy.py"},
        "cwd": s.machine.workspace});
    // Copies are only written once set up.
    fs::write(s.machine.home.join("SETUP"), "").expect("setup");
    let output = common::hook_with_stdin(&s.machine, "claude", &trust.to_string());
    common::assert_success(&output);
    let said = format!("{}{}", common::stdout(&output), common::stderr(&output));
    assert!(said.contains("Flash copied 1 file"), "{said}");
}

#[test]
fn git_in_the_sessions_own_folder_is_left_to_the_git_guard() {
    let s = setup();
    fs::write(s.machine.path("a.txt"), "a").expect("write");
    let before = s.machine.saves_in(&s.machine.workspace);
    s.run("git add a.txt");
    assert_eq!(s.machine.saves_in(&s.machine.workspace), before);
}

#[test]
fn a_git_command_after_a_typed_cd_saves_that_project() {
    let s = setup();
    let marker = s.home.join("there");
    let mut terminal = Pty::open(s.command("script", "vscode"), "sh -i");
    let input = terminal.0.stdin.as_mut().expect("stdin");
    writeln!(input, "cd ../other && touch '{}'", marker.display()).expect("type");
    made(&marker);
    assert!(!s.saves_other("git status"));
    assert!(s.saves_other("git reset --hard"));
}
