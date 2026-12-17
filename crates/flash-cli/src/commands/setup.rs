use anyhow::{Context, Result};

use crate::output;
use crate::project;
use crate::setup::{SetupPaths, home_dir, setup_machine, shell_files_for};

pub fn run() -> u8 {
    match run_setup() {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flash: {error}");
            1
        }
    }
}

fn run_setup() -> Result<()> {
    let flash_home = project::flash_home()?;
    let real_git = project::find_real_git(&flash_home)?;
    let current_exe = std::env::current_exe().context("find current executable")?;
    let home = home_dir()?;
    let paths = SetupPaths {
        flash_home,
        real_git,
        current_exe,
        shell_files: shell_files_for(&home),
    };
    setup_machine(&paths)?;
    if let Err(error) = crate::service::install(&paths.flash_home, &paths.current_exe) {
        return Err(error.context(
            "background service was not installed; protection is not active until the service runs",
        ));
    }
    let _ = output::line(format_args!(
        "flash: setup complete; wrapper at {}",
        paths.flash_home.join("bin/git").display()
    ))?;
    Ok(())
}
