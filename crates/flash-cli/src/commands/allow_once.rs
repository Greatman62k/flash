use anyhow::{Context, Result, bail};

use crate::output::{Tone, Ui};
use crate::{confirm, events, project, trust};

pub fn run() -> u8 {
    match run_allow_once() {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flash: {error:#}");
            1
        }
    }
}

fn run_allow_once() -> Result<()> {
    let current = std::env::current_dir().context("read current directory")?;
    let home = trust::cli_home()?;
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
    let prompt = format!(
        "Allow the next blocked Git command in {} to run with no checkpoint? [y/N] ",
        workspace.display()
    );
    let allowed = confirm::ask_person(&prompt).context("`flash allow-once`")?;
    let mut ui = Ui::detect();
    if !allowed {
        let _ = ui.styled_line(Tone::Muted, format_args!("flash: not allowed"))?;
        return Ok(());
    }
    // Log first, and refuse if the log cannot be written.
    events::record(&home, "allow-once", Some(&workspace), "")
        .context("refusing to allow a command without recording it")?;
    project::write_allow_once(&vault_root)?;
    let _ = ui.styled_line(
        Tone::Warn,
        format_args!("flash: the next blocked Git command will run once"),
    )?;
    Ok(())
}
