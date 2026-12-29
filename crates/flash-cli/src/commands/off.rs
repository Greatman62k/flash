use anyhow::{Context, Result};

use crate::output::{Tone, Ui};
use crate::{confirm, events, project, trust};

pub fn run() -> u8 {
    match run_off() {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flash: {error:#}");
            1
        }
    }
}

fn run_off() -> Result<()> {
    let mut ui = Ui::detect();
    let current = std::env::current_dir().context("read current directory")?;
    let home = trust::cli_home()?;
    let workspace = project::find_workspace_from_vault(&home, &current)?;
    let vault_root = project::vault_path(&home, &workspace)?;
    if !vault_root.is_dir() {
        let _ = ui.styled_line(
            Tone::Muted,
            format_args!("flash: {} is not protected", workspace.display()),
        )?;
        return Ok(());
    }
    if project::is_disabled(&vault_root) {
        let _ = ui.styled_line(
            Tone::Muted,
            format_args!(
                "flash: protection is already off for {}",
                workspace.display()
            ),
        )?;
        return Ok(());
    }
    // A person has to say yes at a terminal; a caller with no terminal is refused.
    let prompt = format!(
        "Turn protection OFF for {}? Git commands there will run with no checkpoint. [y/N] ",
        workspace.display()
    );
    if !confirm::ask_person(&prompt).context("`flash off`")? {
        let _ = ui.styled_line(Tone::Muted, format_args!("flash: protection stays on"))?;
        return Ok(());
    }
    // Log first, and refuse if the log cannot be written: no silent disablement.
    events::record(&home, "off", Some(&workspace), "")
        .context("refusing to turn protection off without recording it")?;
    project::disable(&vault_root)?;
    let _ = ui.styled_line(
        Tone::Warn,
        format_args!("flash: protection is OFF for {}", workspace.display()),
    )?;
    Ok(())
}
