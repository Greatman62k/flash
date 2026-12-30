//! Refuse a call before the agent stops waiting for the hook.
//!
//! Many agents run the call anyway once their hook times out, so a slow save
//! would leave it unsaved. Flash answers with a refusal before that happens.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use super::answer;
use crate::agent_hooks::{Adapter, Agent};
use crate::guard::hint::TooSlow;

/// Kept back from the agent's limit, whose clock starts before this process.
const MARGIN: Duration = Duration::from_secs(30);

static ANSWERED: AtomicBool = AtomicBool::new(false);
static VSCODE: AtomicBool = AtomicBool::new(false);
static WORKING_ON: Mutex<String> = Mutex::new(String::new());

pub(super) fn start(adapter: &'static Adapter) {
    VSCODE.store(adapter.agent == Agent::Copilot, Ordering::SeqCst);
    let limit = limit(adapter);
    thread::spawn(move || {
        thread::sleep(limit);
        if ANSWERED.swap(true, Ordering::SeqCst) {
            return;
        }
        // A panic here would leave the main thread waiting for this answer.
        let code = std::panic::catch_unwind(|| {
            let command = WORKING_ON
                .lock()
                .map(|label| label.clone())
                .unwrap_or_default();
            let command = if command.is_empty() {
                "<hook input>"
            } else {
                &command
            };
            let error = anyhow::Error::from(TooSlow {
                after: limit,
                folder: std::env::current_dir().unwrap_or_default(),
            });
            answer::deny(adapter, command, &error, VSCODE.load(Ordering::SeqCst))
        })
        .unwrap_or(2);
        std::process::exit(code.into());
    });
}

/// How long the hook may work. The environment variable can only shorten it.
pub(super) fn limit(adapter: &Adapter) -> Duration {
    let usual = Duration::from_secs(adapter.wait_secs()).saturating_sub(MARGIN);
    let asked = std::env::var("FLASH_HOOK_DEADLINE_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .map(Duration::from_millis);
    asked.map_or(usual, |asked| asked.min(usual))
}

/// Returns when the caller may print the answer. If the deadline got there
/// first, this waits for it to end the process.
pub(super) fn claim_answer() {
    if ANSWERED.swap(true, Ordering::SeqCst) {
        loop {
            thread::park();
        }
    }
}

/// Name the call for a refusal at the deadline.
pub(super) fn working_on(label: &str) {
    if let Ok(mut current) = WORKING_ON.lock() {
        label.clone_into(&mut current);
    }
}

pub(super) fn sent_by_vscode(vscode: bool) {
    VSCODE.store(vscode, Ordering::SeqCst);
}
