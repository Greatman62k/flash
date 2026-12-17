//! Line output that treats a closed stdout pipe as a normal stop.

use std::fmt;
use std::io::{self, Write};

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

/// Write one stdout line, stopping quietly if the reader closed the pipe.
pub fn line(args: fmt::Arguments<'_>) -> io::Result<bool> {
    Printer::new().line(args)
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
