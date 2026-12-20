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

/// Visual state of one doctor check row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    Ok,
    Warn,
    Fail,
    Skip,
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

/// Format one doctor check row. Pure so tests can check both plain and colour modes.
pub fn format_check(state: CheckState, label: &str, color: bool) -> String {
    let (symbol, tone) = match state {
        CheckState::Ok => ("✓", Tone::Ok),
        CheckState::Warn => ("!", Tone::Warn),
        CheckState::Fail => ("✗", Tone::Fail),
        CheckState::Skip => ("–", Tone::Muted),
    };
    let plain = format!("{symbol} {label}");
    if !color {
        return plain;
    }
    let code = tone_code(tone);
    if code.is_empty() {
        plain
    } else {
        format!("{code}{plain}{RESET}")
    }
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
        // Tests exercise the interactive rows without a PTY through this
        // test-seams-only switch.
        #[cfg(feature = "test-seams")]
        let force_tty =
            std::env::var_os("FLASH_TEST_UI_TTY").is_some_and(|value| !value.is_empty());
        #[cfg(not(feature = "test-seams"))]
        let force_tty = false;
        let tty = force_tty || (!force_plain && io::stdout().is_terminal());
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

    /// Show a complete running step line. No output when stdout is not a
    /// terminal. This is a full line, not an in-place update, so Ctrl-C cannot
    /// leave a half-drawn line behind.
    pub fn running(&mut self, label: &str) -> io::Result<bool> {
        if !self.tty {
            return Ok(true);
        }
        let text = format_step(StepState::Running, label, self.color);
        self.printer.line(format_args!("{text}"))
    }

    /// Show a complete finished step line.
    pub fn finish(&mut self, state: StepState, label: &str) -> io::Result<bool> {
        if !self.tty {
            return Ok(true);
        }
        let text = format_step(state, label, self.color);
        self.printer.line(format_args!("{text}"))
    }

    /// Show a static doctor check row.
    pub fn check(&mut self, state: CheckState, label: &str) -> io::Result<bool> {
        if !self.tty {
            return Ok(true);
        }
        let text = format_check(state, label, self.color);
        self.printer.line(format_args!("{text}"))
    }

    /// Mark the current step successful.
    pub fn done(&mut self, label: &str) -> io::Result<bool> {
        self.finish(StepState::Ok, label)
    }

    /// Mark the current step failed.
    pub fn failed(&mut self, label: &str) -> io::Result<bool> {
        self.finish(StepState::Fail, label)
    }

    /// Run a quick action and print one completed step line. Non-TTY callers
    /// still get the action's result and no extra output.
    pub fn step<T>(
        &mut self,
        label: &str,
        action: impl FnOnce() -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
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

    /// Run a potentially long action, showing a complete running line first and
    /// a completed line afterwards. Both are normal lines, so an interrupt
    /// cannot leave a partial line.
    pub fn long_step<T>(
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
    fn running_step_is_a_complete_line() {
        let text = format_step(StepState::Running, "Waiting for watcher", false);
        assert_eq!(text, "… Waiting for watcher");
        assert!(!text.contains('\r'));
        assert!(!text.contains('\x1b'));
    }

    #[test]
    fn check_rows_use_distinct_symbols_and_colours() {
        assert_eq!(
            format_check(CheckState::Ok, "Git wrapper", false),
            "✓ Git wrapper"
        );
        assert_eq!(
            format_check(CheckState::Warn, "BASH_ENV", false),
            "! BASH_ENV"
        );
        assert_eq!(
            format_check(CheckState::Fail, "bash -c", false),
            "✗ bash -c"
        );
        assert_eq!(format_check(CheckState::Skip, "zsh -c", false), "– zsh -c");
        let warn = format_check(CheckState::Warn, "BASH_ENV", true);
        assert!(warn.starts_with("\x1b[33m"));
        assert!(warn.ends_with(RESET));
        let skip = format_check(CheckState::Skip, "zsh -c", true);
        assert!(skip.starts_with("\x1b[2m"));
    }
}
