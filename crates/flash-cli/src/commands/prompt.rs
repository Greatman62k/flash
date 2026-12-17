use std::io::{self, IsTerminal, Write};

use anyhow::{Context, Result, bail};
use flash_engine::{RestoreAction, RestorePreview};

pub fn print_preview(preview: &RestorePreview) {
    for change in &preview.changes {
        let marker = match change.action {
            RestoreAction::Add => '+',
            RestoreAction::Modify => '~',
            RestoreAction::Remove => '-',
        };
        println!("{marker} {}", change.path.display());
    }
}

pub fn confirm() -> Result<bool> {
    if !io::stdin().is_terminal() {
        bail!("restore needs an interactive terminal; pass --yes to confirm");
    }
    print!("Restore these changes? [y/N] ");
    io::stdout().flush().context("flush confirmation prompt")?;
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .context("read confirmation")?;
    let answer = line.trim().to_ascii_lowercase();
    Ok(answer == "y" || answer == "yes")
}
