use std::io::{self, IsTerminal, Write};

use anyhow::{Context, Result, bail};

use crate::output::{Tone, Ui};
use crate::project;

pub fn run() -> u8 {
    match run_allow_once() {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flash: {error}");
            1
        }
    }
}

fn run_allow_once() -> Result<()> {
    let current = std::env::current_dir().context("read current directory")?;
    let home = project::flash_home()?;
    let workspace = project::find_workspace_from_vault(&home, &current)?;
    let vault_root = project::vault_path(&home, &workspace)?;
    if !vault_root.is_dir() {
        bail!(
            "project {} is not protected; run `flash on` there",
            workspace.display()
        );
    }
    if project::is_disabled(&vault_root) {
        bail!(
            "protection is off for {}; run `flash on` instead",
            workspace.display()
        );
    }
    if !io::stdin().is_terminal() {
        bail!("`flash allow-once` needs an interactive terminal");
    }
    let prompt = format!(
        "Allow the next blocked Git command in {}? [y/N] ",
        workspace.display()
    );
    let mut stdout = io::stdout().lock();
    if let Err(error) = stdout
        .write_all(prompt.as_bytes())
        .and_then(|()| stdout.flush())
    {
        if error.kind() == io::ErrorKind::BrokenPipe {
            return Ok(());
        }
        return Err(error).context("write confirmation prompt");
    }
    drop(stdout);
    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .context("read confirmation")?;
    let answer = line.trim().to_ascii_lowercase();
    let mut ui = Ui::detect();
    if answer != "y" && answer != "yes" {
        let _ = ui.styled_line(Tone::Muted, format_args!("flash: not allowed"))?;
        return Ok(());
    }
    project::write_allow_once(&vault_root)?;
    let _ = ui.styled_line(
        Tone::Warn,
        format_args!("flash: the next blocked Git command will run once"),
    )?;
    Ok(())
}
