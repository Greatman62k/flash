//! Ask a person, not the process that called us.
//!
//! `flash off` and `flash allow-once` weaken protection, so they read the answer
//! from the controlling terminal (`/dev/tty`) and refuse when there is none.
//! Piped stdin cannot answer, and a caller that only captures stdout and stderr
//! has no terminal to open. A same-user agent can still allocate a pseudo
//! terminal and type `y`, so this is friction, not a lock; `events.log` and the
//! daemon's notification are what tell the user it happened.

use anyhow::{Result, bail};

const NEEDS_PERSON: &str = "needs a person at a terminal. An agent or script cannot confirm it; ask the user to run it themselves";

/// Show `prompt` on the terminal and return whether the answer was yes.
pub fn ask(prompt: &str) -> Result<bool> {
    #[cfg(feature = "test-seams")]
    if let Some(answer) = test_answer()? {
        return Ok(is_yes(&answer));
    }
    ask_terminal(prompt)
}

/// Like [`ask`], for a change that weakens protection: an agent session may not
/// answer, even through a terminal.
pub fn ask_person(prompt: &str) -> Result<bool> {
    refuse_an_agent()?;
    ask(prompt)
}

pub(crate) fn agent_session() -> bool {
    agent_sign().is_some()
}

pub(crate) fn refuse_an_agent() -> Result<()> {
    if let Some(sign) = agent_sign() {
        bail!("{NEEDS_PERSON} ({sign})");
    }
    Ok(())
}

/// How we know an agent started this. A caller can unset the variable, and
/// something outside the agent's processes can be asked to run the command, so
/// every sign is friction.
fn agent_sign() -> Option<&'static str> {
    // A test's stand-in terminal stands in for the person too, so the suite
    // runs the same when an agent runs it.
    #[cfg(feature = "test-seams")]
    if std::env::var_os("FLASH_TEST_TTY").is_some_and(|path| !path.is_empty()) {
        return None;
    }
    // Claude Code sets this in every command it runs.
    if std::env::var_os("CLAUDECODE").is_some_and(|value| !value.is_empty()) {
        return Some("CLAUDECODE is set, so an agent started this");
    }
    let below_an_agent = crate::agent_mark::carried()
        || crate::trust::trusted_home()
            .is_ok_and(|home| crate::agent_process::started_by_agent(&home.path));
    below_an_agent
        .then_some("an agent started this; run it from a terminal the agent did not start")
}

/// Refuse unless a controlling terminal is available, without prompting.
/// Used by flags that skip a prompt but still require a person at a terminal.
pub fn require_terminal() -> Result<()> {
    refuse_an_agent()?;
    if terminal_available() {
        Ok(())
    } else {
        bail!("{NEEDS_PERSON} (no terminal)")
    }
}

/// Whether `ask` could reach a person right now: a controlling terminal exists.
/// The BLOCKED hint uses this so it never offers `flash allow-once` to a caller
/// that `allow-once` would refuse.
pub fn terminal_available() -> bool {
    #[cfg(feature = "test-seams")]
    if let Some(path) = std::env::var_os("FLASH_TEST_TTY").filter(|path| !path.is_empty()) {
        return path != "none";
    }
    terminal_openable()
}

#[cfg(unix)]
fn terminal_openable() -> bool {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .is_ok()
}

#[cfg(not(unix))]
fn terminal_openable() -> bool {
    false
}

fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// Tests give the answer in a file instead of a terminal; the word `none`
/// stands for "no terminal", so a test run from a real terminal never prompts.
#[cfg(feature = "test-seams")]
fn test_answer() -> Result<Option<String>> {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // One test process can answer several prompts (setup offers `flash on` and
    // a new shell); each call takes the next line from the answer file.
    static NEXT_ANSWER: AtomicUsize = AtomicUsize::new(0);
    let Some(path) = std::env::var_os("FLASH_TEST_TTY").filter(|path| !path.is_empty()) else {
        return Ok(None);
    };
    if path == "none" {
        bail!("{NEEDS_PERSON} (no terminal: test seam)");
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|error| anyhow::anyhow!("read test answer {}: {error}", path.to_string_lossy()))?;
    let index = NEXT_ANSWER.fetch_add(1, Ordering::SeqCst);
    Ok(Some(
        text.lines().nth(index).unwrap_or_default().to_string(),
    ))
}

#[cfg(unix)]
fn ask_terminal(prompt: &str) -> Result<bool> {
    use std::fs::OpenOptions;
    use std::io::{BufRead, BufReader, Write};

    let terminal = match OpenOptions::new().read(true).write(true).open("/dev/tty") {
        Ok(terminal) => terminal,
        Err(error) => bail!("{NEEDS_PERSON} (no terminal: {error})"),
    };
    let mut out = terminal.try_clone()?;
    out.write_all(prompt.as_bytes())?;
    out.flush()?;
    let mut line = String::new();
    BufReader::new(terminal).read_line(&mut line)?;
    Ok(is_yes(&line))
}

#[cfg(not(unix))]
fn ask_terminal(_prompt: &str) -> Result<bool> {
    bail!("{NEEDS_PERSON} (no terminal on this platform)")
}

#[cfg(test)]
mod tests {
    use super::is_yes;

    #[test]
    fn only_yes_is_yes() {
        assert!(is_yes("y\n"));
        assert!(is_yes(" YES "));
        assert!(!is_yes(""));
        assert!(!is_yes("n"));
        assert!(!is_yes("yep"));
    }
}
