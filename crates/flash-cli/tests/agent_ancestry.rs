#![forbid(unsafe_code)]
#![cfg(unix)]

//! An agent can hide a command from the hook and drop `CLAUDECODE`. Once its
//! hook has run, `flash` refuses to weaken protection for anything the same
//! process started. Here this test process plays the agent.

mod common;

use std::fs;
use std::process::{Command, Output, Stdio};

use common::{Machine, machine, stderr};

fn hook_has_run(m: &Machine) {
    let payload = format!(
        "{{\"tool_name\":\"Bash\",\"cwd\":\"{}\",\"tool_input\":{{\"command\":\"ls\"}}}}",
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
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn hook");
    std::io::Write::write_all(&mut child.stdin.take().expect("stdin"), payload.as_bytes())
        .expect("payload");
    assert!(child.wait().expect("wait").success());
}

/// `script` run by a shell, with no stand-in terminal and no `CLAUDECODE`.
fn shell(m: &Machine, script: &str) -> Output {
    Command::new("/bin/sh")
        .current_dir(&m.workspace)
        .env_clear()
        .env("HOME", m.temp.path())
        .env("PATH", "/usr/bin:/bin")
        .env("FLASH_TRUST_DIR", &m.home)
        .env("FLASH", env!("CARGO_BIN_EXE_flash"))
        .args(["-c", script])
        .stdin(Stdio::null())
        .output()
        .expect("run shell")
}

fn assert_refused(m: &Machine, script: &str) {
    let output = shell(m, script);
    let said = stderr(&output);
    assert!(!output.status.success(), "{script}: ran");
    assert!(said.contains("an agent started this"), "{script}: {said}");
    assert!(!m.vault_root().join("DISABLED").exists(), "{script}");
}

#[test]
fn a_command_the_agent_hides_cannot_weaken_protection() {
    let m = machine();
    hook_has_run(&m);
    let copy = m.temp.path().join("renamed");
    fs::copy(env!("CARGO_BIN_EXE_flash"), &copy).expect("copy");
    for script in [
        "\"$FLASH\" off",
        "echo '\"$FLASH\" off' | sh",
        // Written and run at once, so the hook cannot read it.
        "echo '\"$FLASH\" off' > off.sh; sh off.sh",
        "printf y | \"$FLASH\" allow-once",
        &format!("{} off", copy.display()),
        // A small limit would block every guarded command.
        "\"$FLASH\" limit 1",
        "echo '\"$FLASH\" limit 500GiB' | sh",
    ] {
        assert_refused(&m, script);
    }
    assert!(!m.vault_root().join("MAX_BYTES").exists());
}
