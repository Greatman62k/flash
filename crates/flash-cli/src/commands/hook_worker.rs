//! Run the hook's work in a second process, so a crash is still a refusal.
//!
//! Most agents run the call when their hook dies. A panic, a stack overflow,
//! an abort or a kill then ends only the worker, and this process answers.

use std::io::Write;
use std::os::unix::process::{CommandExt, parent_id};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use super::answer;
use crate::agent_hooks::{Adapter, Agent};

/// Set in the worker, to the process id of the hook that started it.
const WORKER: &str = "FLASH_HOOK_WORKER";

/// Returns the exit code once a worker has done the work. `None` means do it in
/// this process: this is the worker, or no worker could be started.
pub(super) fn hand_over(adapter: &'static Adapter) -> Option<u8> {
    if let Some(parent) = std::env::var_os(WORKER) {
        stop_with(parent.to_str().and_then(|id| id.parse().ok()));
        return None;
    }
    // Nothing has read the input yet, so this process can still do the work.
    let child = worker().ok()?.spawn().ok()?;
    let output = match child.wait_with_output() {
        Ok(output) => output,
        Err(error) => return Some(refuse(adapter, &format!("its answer was lost: {error}"))),
    };
    let _ = std::io::stderr().write_all(&output.stderr);
    // The only codes `flash hook` answers with. Anything else is a crash, and
    // whatever it had printed is not an answer.
    let Some(code @ (0 | 2)) = output
        .status
        .code()
        .and_then(|code| u8::try_from(code).ok())
    else {
        return Some(refuse(adapter, &output.status.to_string()));
    };
    let mut stdout = std::io::stdout().lock();
    let sent = stdout
        .write_all(&output.stdout)
        .and_then(|()| stdout.flush());
    Some(if sent.is_ok() { code } else { 2 })
}

fn worker() -> std::io::Result<Command> {
    // On Linux this still starts after an upgrade has replaced the file.
    let exe = if cfg!(target_os = "linux") {
        "/proc/self/exe".into()
    } else {
        std::env::current_exe()?
    };
    let mut command = Command::new(exe);
    command
        .arg0("flash")
        .args(std::env::args_os().skip(1))
        .env(WORKER, std::process::id().to_string())
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(command)
}

/// End the worker when its parent is gone. The agent may then run the call, and
/// a save that carried on meanwhile would not be a save from before it.
fn stop_with(parent: Option<u32>) {
    thread::spawn(move || {
        while parent == Some(parent_id()) {
            thread::sleep(Duration::from_millis(50));
        }
        std::process::exit(2);
    });
}

fn refuse(adapter: &Adapter, how: &str) -> u8 {
    let error = anyhow::anyhow!(
        "Flash crashed before it could answer ({how}), so nothing shows the files were saved"
    );
    // Both forms for Copilot: the input, which tells them apart, is not read here.
    answer::deny(
        adapter,
        "this tool call",
        &error,
        adapter.agent == Agent::Copilot,
    )
}

/// Stand-ins for the ways a worker can die, for tests.
#[cfg(feature = "test-seams")]
pub(super) fn crash_if_asked() {
    let Ok(how) = std::env::var("FLASH_TEST_HOOK_CRASH") else {
        return;
    };
    match how.as_str() {
        "panic" => std::panic::resume_unwind(Box::new("test crash")),
        "kill" => {
            let _ = Command::new("kill")
                .args(["-9", &std::process::id().to_string()])
                .status();
        }
        "answer-then-abort" => println!("{{\"permission\":\"allow\"}}"),
        _ => {}
    }
    std::process::abort();
}

#[cfg(not(feature = "test-seams"))]
pub(super) fn crash_if_asked() {}
