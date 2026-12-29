#![forbid(unsafe_code)]
#![cfg(unix)]

//! A terminal is not proof of a person: an agent can make one. A command that
//! weakens protection is refused when its environment says an agent started it.

mod common;

use common::{machine, stderr};

#[test]
fn off_is_refused_inside_an_agent_session_even_with_a_terminal() {
    let m = machine();
    let output = m.flash_in_with(&m.workspace, "y", &["off"], |command| {
        command.env("CLAUDECODE", "1").env_remove("FLASH_TEST_TTY");
    });
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("CLAUDECODE is set"),
        "{}",
        stderr(&output)
    );
    assert!(!m.vault_root().join("DISABLED").exists());
}

#[test]
fn allow_once_is_refused_inside_an_agent_session() {
    let m = machine();
    let output = m.flash_in_with(&m.workspace, "y", &["allow-once"], |command| {
        command.env("CLAUDECODE", "1").env_remove("FLASH_TEST_TTY");
    });
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("CLAUDECODE is set"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn a_first_limit_is_refused_inside_an_agent_session() {
    let m = machine();
    let output = m.flash_in_with(&m.workspace, "y", &["limit", "1"], |command| {
        command.env("CLAUDECODE", "1").env_remove("FLASH_TEST_TTY");
    });
    assert!(!output.status.success());
    assert!(
        stderr(&output).contains("CLAUDECODE is set"),
        "{}",
        stderr(&output)
    );
    assert!(!m.vault_root().join("MAX_BYTES").exists());
}
