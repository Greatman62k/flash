use anyhow::{Context, Result};
use std::path::Path;

use crate::output::{Tone, Ui};
use crate::project;
use crate::setup::{SetupPaths, home_dir, shell_files_for};

pub fn run(system: bool) -> u8 {
    let result = if system {
        run_system_setup()
    } else {
        run_setup()
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flash: {error}");
            1
        }
    }
}

fn run_system_setup() -> Result<()> {
    let mut ui = Ui::detect();
    let current_exe = std::env::current_exe().context("find current executable")?;
    let path = crate::setup::install_system_wrapper(Path::new("/usr/local/bin"), &current_exe)?;
    let _ = ui.styled_line(
        Tone::Ok,
        format_args!("flash: system Git wrapper installed at {}", path.display()),
    )?;
    Ok(())
}

fn run_setup() -> Result<()> {
    let mut ui = Ui::detect();
    let flash_home = project::flash_home()?;
    let real_git = ui.step("Checking Git", || project::find_real_git(&flash_home))?;
    let current_exe = ui.step("Finding Flash binary", || {
        std::env::current_exe().context("find current executable")
    })?;
    let home = ui.step("Reading home directory", home_dir)?;
    let paths = SetupPaths {
        flash_home,
        real_git,
        current_exe,
        shell_files: shell_files_for(&home),
    };
    ui.step("Installing Git wrapper", || {
        crate::setup::setup_wrapper(&paths)
    })?;
    ui.step("Writing shell environment", || {
        crate::setup::setup_env(&paths)
    })?;
    ui.step("Updating shell hooks", || {
        crate::setup::setup_shell_hooks(&paths)
    })?;
    ui.step("Installing run shims", || {
        crate::setup::setup_run_shims(&paths)
    })?;
    ui.long_step("Installing background service", || {
        crate::service::install(&paths.flash_home, &paths.current_exe).map_err(|error| {
            error.context(
                "background service was not installed; protection is not active until the service runs",
            )
        })
    })?;
    let _ = ui.styled_line(
        Tone::Ok,
        format_args!(
            "flash: setup complete; wrapper at {}",
            paths.flash_home.join("bin/git").display()
        ),
    )?;
    if ui.is_interactive() {
        let _ = ui.styled_line(
            Tone::Muted,
            format_args!("  next: open a new shell, then run `flash on` in a project"),
        )?;
    }
    Ok(())
}
