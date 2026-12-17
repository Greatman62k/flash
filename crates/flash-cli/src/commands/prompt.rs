use std::io::{self, IsTerminal, Write};

use anyhow::{Context, Result, bail};
use flash_engine::{RestoreAction, RestorePreview};

use crate::output::Printer;

pub fn print_preview(preview: &RestorePreview) -> Result<bool> {
    let mut printer = Printer::new();
    for change in &preview.changes {
        let marker = match change.action {
            RestoreAction::Add => '+',
            RestoreAction::Modify => '~',
            RestoreAction::Remove => '-',
        };
        if !printer.line(format_args!("{marker} {}", change.path.display()))? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn confirm() -> Result<bool> {
    if !io::stdin().is_terminal() {
        bail!("restore needs an interactive terminal; pass --yes to confirm");
    }
    let mut stdout = io::stdout().lock();
    match stdout
        .write_all(b"Restore these changes? [y/N] ")
        .and_then(|()| stdout.flush())
    {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => return Ok(false),
        Err(error) => return Err(error).context("write confirmation prompt"),
    }
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .context("read confirmation")?;
    let answer = line.trim().to_ascii_lowercase();
    Ok(answer == "y" || answer == "yes")
}
