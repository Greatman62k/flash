#![forbid(unsafe_code)]
#![cfg(target_os = "linux")]

//! A process an agent started cannot switch protection off by leaving the
//! agent's process tree and bringing a terminal of its own.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use flash_cli::project;

mod common;

/// Stands for Flash's own mark, so that the tests also pass when an agent runs
/// them: a lower value can still be set over the real one.
const MARK: &str = "4242";

/// Runs `flash off` on a new terminal and answers yes, as `$OUT` records.
const OFF: &str = r#"(sleep 1; echo y; sleep 1) | script -qec '"$FLASH" off' /dev/null > "$OUT" 2>&1
: > "$DONE""#;

/// Run `script` with `shell`, and return what `flash off` printed once it ends.
fn run(machine: &common::Machine, shell: &Path, script: &str) -> String {
    let base = machine.temp.path();
    let (out, done) = (base.join("out"), base.join("done"));
    let _ = fs::remove_file(&done);
    fs::write(base.join("off.sh"), OFF).expect("write off.sh");
    let payload = serde_json::json!({
        "tool_name": "Bash",
        "tool_input": { "command": "ls" },
        "cwd": machine.workspace
    });
    fs::write(base.join("payload.json"), payload.to_string()).expect("write payload");
    fs::write(base.join("run.sh"), script).expect("write run.sh");
    let status = Command::new(shell)
        .arg(base.join("run.sh"))
        .current_dir(&machine.workspace)
        .env_clear()
        .env("HOME", base)
        .env("PATH", "/usr/bin:/bin")
        .env("SHELL", "/bin/sh")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("FLASH_TRUST_DIR", &machine.home)
        .env("FLASH_TEST_AGENT_MARK", MARK)
        .env("FLASH", env!("CARGO_BIN_EXE_flash"))
        .env("BASE", base)
        .env("OUT", &out)
        .env("DONE", &done)
        .stdin(Stdio::null())
        .status()
        .expect("run the script");
    assert!(status.success(), "{status}");
    let started = Instant::now();
    while !done.exists() {
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "`flash off` never ran"
        );
        thread::sleep(Duration::from_millis(50));
    }
    fs::read_to_string(&out).expect("read what flash off printed")
}

fn is_off(machine: &common::Machine) -> bool {
    project::is_disabled(&machine.vault_root())
}

/// A program that is not a shell by name, as an agent is.
fn agent(machine: &common::Machine) -> std::path::PathBuf {
    let path = machine.temp.path().join("some-agent");
    symlink("/bin/sh", &path).expect("link the agent");
    path
}

/// The agent runs its hook, then a command that detaches from it.
fn after_a_hook(detach: &str) -> String {
    format!(
        r#""$FLASH" hook --agent claude < "$BASE/payload.json" > /dev/null 2>&1 || exit 1
{detach}"#
    )
}

#[test]
fn a_detached_process_cannot_switch_protection_off() {
    for detach in [
        r#"setsid -f sh "$BASE/off.sh""#,
        r#"env -u CLAUDECODE setsid -f env -i HOME="$HOME" PATH="$PATH" SHELL=/bin/sh FLASH="$FLASH" \
            FLASH_TRUST_DIR="$FLASH_TRUST_DIR" FLASH_TEST_AGENT_MARK="$FLASH_TEST_AGENT_MARK" \
            OUT="$OUT" DONE="$DONE" sh "$BASE/off.sh""#,
        // Lowers the limit that marks it, which any process may do.
        r#"bash -c 'ulimit -x 0; exec setsid -f sh "$BASE/off.sh"'"#,
        // Waits until the agent has gone.
        r#"setsid -f sh -c 'while kill -0 "$1" 2>/dev/null; do sleep 0.1; done; sh "$BASE/off.sh"' x $$"#,
    ] {
        let machine = common::machine();
        let said = run(&machine, &agent(&machine), &after_a_hook(detach));
        assert!(said.contains("an agent started this"), "{detach}: {said}");
        assert!(!is_off(&machine), "{detach}: {said}");
    }
}

/// The same detached command does switch Flash off where no agent ran a hook,
/// so the refusals above are not the terminal failing.
#[test]
fn without_an_agent_the_same_command_works() {
    let machine = common::machine();
    let said = run(&machine, &agent(&machine), r#"setsid -f sh "$BASE/off.sh""#);
    assert!(is_off(&machine), "{said}");
}

#[test]
fn a_person_can_still_switch_off_after_an_agent_has_run() {
    let machine = common::machine();
    run(
        &machine,
        &agent(&machine),
        &after_a_hook(r#": > "$OUT"; : > "$DONE""#),
    );
    let said = run(&machine, Path::new("/bin/sh"), r#"sh "$BASE/off.sh""#);
    assert!(is_off(&machine), "{said}");
}
