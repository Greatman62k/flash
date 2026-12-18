use std::io::{self, IsTerminal, Write};

use anyhow::{Context, Result, bail};
use flash_engine::{RestoreAction, RestorePreview};

use crate::output::{Tone, Ui};

pub fn print_preview(preview: &RestorePreview) -> Result<bool> {
    let mut ui = Ui::detect();
    if ui.is_interactive() {
        let (mut adds, mut modifies, mut removes) = (0usize, 0usize, 0usize);
        for change in &preview.changes {
            match change.action {
                RestoreAction::Add => adds += 1,
                RestoreAction::Modify => modifies += 1,
                RestoreAction::Remove => removes += 1,
            }
        }
        let _ = ui.styled_line(
            Tone::Normal,
            format_args!(
                "Restore preview: {adds} to add, {modifies} to modify, {removes} to remove"
            ),
        )?;
    }
    for change in &preview.changes {
        let (marker, tone) = match change.action {
            RestoreAction::Add => ('+', Tone::Ok),
            RestoreAction::Modify => ('~', Tone::Warn),
            RestoreAction::Remove => ('-', Tone::Fail),
        };
        if !ui.styled_line(tone, format_args!("{marker} {}", change.path.display()))? {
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
