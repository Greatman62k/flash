//! Terminal output that treats a closed stdout pipe as a normal stop.
//!
//! Commands print plain lines when stdout is not a terminal. On an interactive
//! terminal they may add a small inline step UI; no raw mode or alternate
//! screen is used.

use std::fmt;
use std::io::{self, IsTerminal, Write};

/// Buffered-free line printer that remembers when the reader closed the pipe.
#[derive(Default)]
pub struct Printer {
    broken: bool,
}

impl Printer {
    /// Create a new printer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Write one line. Returns `Ok(false)` after the reader closes the pipe.
    pub fn line(&mut self, args: fmt::Arguments<'_>) -> io::Result<bool> {
        if self.broken {
            return Ok(false);
        }
        let mut stdout = io::stdout().lock();
        match stdout
            .write_fmt(args)
            .and_then(|()| stdout.write_all(b"\n"))
        {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                self.broken = true;
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    /// Write raw bytes without adding a newline.
    pub fn raw(&mut self, bytes: &[u8]) -> io::Result<bool> {
        if self.broken {
            return Ok(false);
        }
        let mut stdout = io::stdout().lock();
        match stdout.write_all(bytes) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                self.broken = true;
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    /// Flush stdout, treating a closed pipe as a normal stop.
    pub fn flush(&mut self) -> io::Result<bool> {
        if self.broken {
            return Ok(false);
        }
        let mut stdout = io::stdout().lock();
        match stdout.flush() {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                self.broken = true;
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }
}

/// Write one stderr line. Returns `Ok(false)` after a closed pipe and `Err` for other failures.
pub fn error_line(args: fmt::Arguments<'_>) -> io::Result<bool> {
    let mut stderr = io::stderr().lock();
    match stderr
        .write_fmt(args)
        .and_then(|()| stderr.write_all(b"\n"))
    {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(false),
        Err(error) => Err(error),
    }
}

/// Visual state of one inline step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepState {
    Running,
    Ok,
    Fail,
}

/// Semantic colour for a line on a colour terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Normal,
    Ok,
    Warn,
    Fail,
    Muted,
}

const RESET: &str = "\x1b[0m";
const CLEAR_LINE: &str = "\r\x1b[2K";

fn tone_code(tone: Tone) -> &'static str {
    match tone {
        Tone::Normal => "",
        Tone::Ok => "\x1b[32m",
        Tone::Warn => "\x1b[33m",
        Tone::Fail => "\x1b[31m",
        Tone::Muted => "\x1b[2m",
    }
}

fn step_symbol(state: StepState) -> &'static str {
    match state {
        StepState::Running => "…",
        StepState::Ok => "✓",
        StepState::Fail => "✗",
    }
}

fn step_tone(state: StepState) -> Tone {
    match state {
        StepState::Running => Tone::Muted,
        StepState::Ok => Tone::Ok,
        StepState::Fail => Tone::Fail,
    }
}

/// Format one step line. Pure so tests can check both plain and colour modes.
pub fn format_step(state: StepState, label: &str, color: bool) -> String {
    let plain = format!("{} {label}", step_symbol(state));
    if !color {
        return plain;
    }
    let code = tone_code(step_tone(state));
    if code.is_empty() {
        plain
    } else {
        format!("{code}{plain}{RESET}")
    }
}

/// Format a progress line with elapsed seconds. Pure for tests.
pub fn format_progress(label: &str, elapsed: std::time::Duration, color: bool) -> String {
    let label = format!("{label} ({:.1}s)", elapsed.as_secs_f64());
    format_step(StepState::Running, &label, color)
}

/// Interactive inline renderer. In non-TTY mode step methods are no-ops and
/// ordinary lines stay plain, so scripts and tests see the same output.
pub struct Ui {
    tty: bool,
    color: bool,
    printer: Printer,
}

impl Ui {
    /// Detect whether stdout is an interactive terminal.
    pub fn detect() -> Self {
        let force_plain = std::env::var_os("FLASH_UI").is_some_and(|value| value == "plain")
            || std::env::var_os("TERM").is_some_and(|value| value == "dumb")
            || std::env::var_os("CI").is_some();
        let tty = !force_plain && io::stdout().is_terminal();
        let color = tty && std::env::var_os("NO_COLOR").is_none();
        Self {
            tty,
            color,
            printer: Printer::new(),
        }
    }

    /// Whether interactive step output is active.
    pub fn is_interactive(&self) -> bool {
        self.tty
    }

    /// Write one plain stdout line.
    pub fn line(&mut self, args: fmt::Arguments<'_>) -> io::Result<bool> {
        self.printer.line(args)
    }

    /// Write one stdout line, colouring it only on a colour terminal.
    pub fn styled_line(&mut self, tone: Tone, args: fmt::Arguments<'_>) -> io::Result<bool> {
        if !self.color {
            return self.printer.line(args);
        }
        let text = format!("{args}");
        let code = tone_code(tone);
        if code.is_empty() {
            self.printer.line(format_args!("{text}"))
        } else {
            self.printer.line(format_args!("{code}{text}{RESET}"))
        }
    }

    /// Write one stderr line, colouring it only on a colour terminal.
    pub fn error_line(&self, tone: Tone, args: fmt::Arguments<'_>) -> io::Result<bool> {
        if !self.color || !io::stderr().is_terminal() {
            return error_line(args);
        }
        let text = format!("{args}");
        let code = tone_code(tone);
        if code.is_empty() {
            error_line(format_args!("{text}"))
        } else {
            error_line(format_args!("{code}{text}{RESET}"))
        }
    }

    fn write_progress(&mut self, text: &str) -> io::Result<bool> {
        if !self.tty {
            return Ok(true);
        }
        let line = format!("{CLEAR_LINE}{text}");
        if !self.printer.raw(line.as_bytes())? {
            return Ok(false);
        }
        self.printer.flush()
    }

    /// Show a running step in place. No output when stdout is not a terminal.
    pub fn running(&mut self, label: &str) -> io::Result<bool> {
        if !self.tty {
            return Ok(true);
        }
        self.write_progress(&format_step(StepState::Running, label, self.color))
    }

    /// Replace the running line with a finished step.
    pub fn finish(&mut self, state: StepState, label: &str) -> io::Result<bool> {
        if !self.tty {
            return Ok(true);
        }
        let text = format_step(state, label, self.color);
        let line = format!("{CLEAR_LINE}{text}\n");
        if !self.printer.raw(line.as_bytes())? {
            return Ok(false);
        }
        self.printer.flush()
    }

    /// Mark the current step successful.
    pub fn done(&mut self, label: &str) -> io::Result<bool> {
        self.finish(StepState::Ok, label)
    }

    /// Mark the current step failed.
    pub fn failed(&mut self, label: &str) -> io::Result<bool> {
        self.finish(StepState::Fail, label)
    }

    /// Update a progress line while waiting.
    pub fn progress(&mut self, label: &str, elapsed: std::time::Duration) -> io::Result<bool> {
        if !self.tty {
            return Ok(true);
        }
        self.write_progress(&format_progress(label, elapsed, self.color))
    }

    /// Run an action while showing one inline step. Non-TTY callers still get
    /// the action's result and no extra output.
    pub fn step<T>(
        &mut self,
        label: &str,
        action: impl FnOnce() -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let _ = self.running(label)?;
        match action() {
            Ok(value) => {
                let _ = self.done(label)?;
                Ok(value)
            }
            Err(error) => {
                let _ = self.failed(label)?;
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn plain_step_output_has_no_escape_codes() {
        let text = format_step(StepState::Ok, "Checking Git", false);
        assert_eq!(text, "✓ Checking Git");
        assert!(!text.contains('\x1b'));
    }

    #[test]
    fn colored_step_output_wraps_the_text() {
        let text = format_step(StepState::Fail, "Installing service", true);
        assert!(text.starts_with("\x1b[31m"));
        assert!(text.ends_with(RESET));
        assert!(text.contains("✗ Installing service"));
    }

    #[test]
    fn progress_includes_elapsed_seconds() {
        let text = format_progress("Waiting for watcher", Duration::from_millis(1234), false);
        assert!(text.contains("Waiting for watcher (1.2s)"));
        assert!(!text.contains('\x1b'));
    }
}
