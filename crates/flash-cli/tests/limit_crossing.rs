#![forbid(unsafe_code)]
#![cfg(unix)]

//! A command whose own save takes the vault past its size limit does not run,
//! whichever guard saved it.

use std::fs;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::process::{Command, Output, Stdio};

mod common;

use common::{Machine, assert_success, git, machine, stderr, stdout};

const ROOM: u64 = 200_000;

/// Leave `ROOM` bytes under the limit, then add a file far larger than that.
fn nearly_full(m: &Machine) {
    let limit = m.vault_root().join("MAX_BYTES");
    fs::write(&limit, "1").expect("limit");
    let said = stderr(&m.guard(&["clean", "-fdq"]));
    let used: u64 = said
        .split(" uses ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .and_then(|number| number.parse().ok())
        .unwrap_or_else(|| panic!("no size in {said}"));
    fs::write(&limit, (used + ROOM).to_string()).expect("limit");
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let noise: Vec<u8> = (0..1_000_000)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[0]
        })
        .collect();
    fs::write(m.path("big"), noise).expect("big");
}

fn assert_stopped(m: &Machine, output: &Output) {
    let said = stderr(output);
    assert!(!output.status.success(), "ran: {said}");
    assert!(said.contains("so the command was not run"), "{said}");
    assert!(m.path("big").exists(), "{said}");
}

#[test]
fn git_does_not_run_and_undo_still_reverses_the_command_before() {
    let m = machine();
    m.write("tracked.txt", "uncommitted");
    assert_success(&m.guard(&["checkout", "--", "tracked.txt"]));
    nearly_full(&m);

    assert_stopped(&m, &m.guard(&["clean", "-fdq"]));

    let undo = m.flash("y", &["undo", "--yes"]);
    assert_success(&undo);
    assert!(stdout(&undo).contains("checkout"), "{}", stdout(&undo));
    assert_eq!(m.read("tracked.txt"), "uncommitted");
}

#[test]
fn rm_under_flash_run_does_not_run() {
    let m = machine();
    git(&m.workspace, &["status"]);
    nearly_full(&m);

    let output = Command::new(env!("CARGO_BIN_EXE_flash"))
        .arg0("rm")
        .current_dir(&m.workspace)
        .env_clear()
        .env("HOME", m.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_TRUST_DIR", &m.home)
        .arg("big")
        .output()
        .expect("run rm shim");

    assert_stopped(&m, &output);
}

#[test]
fn an_agents_command_does_not_run() {
    let m = machine();
    nearly_full(&m);
    let payload = format!(
        "{{\"tool_name\":\"Bash\",\"cwd\":\"{}\",\"tool_input\":{{\"command\":\"rm big\"}}}}",
        m.workspace.display()
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_flash"))
        .current_dir(&m.workspace)
        .env_clear()
        .env("HOME", m.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_TRUST_DIR", &m.home)
        .args(["hook", "--agent", "claude"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn hook");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(payload.as_bytes())
        .expect("payload");
    let output = child.wait_with_output().expect("wait");

    // Exit 2 is what stops the agent's command.
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("so the command was not run"),
        "{}",
        stderr(&output)
    );
}
