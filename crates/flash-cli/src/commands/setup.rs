use std::path::PathBuf;

use anyhow::{Context, Result};

use crate::output::{Tone, Ui};
use crate::project;
use crate::setup::{SetupPaths, home_dir, shell_files_for};
use crate::trust;

pub fn run(system: bool, no_service: bool, system_home: bool) -> u8 {
    let result = if system {
        run_system_setup()
    } else {
        run_setup(no_service, system_home)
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
    let path = crate::setup::install_system_wrapper(&crate::setup::system_bin_dir(), &current_exe)?;
    let _ = ui.styled_line(
        Tone::Ok,
        format_args!("flash: system Git wrapper installed at {}", path.display()),
    )?;
    Ok(())
}

fn run_setup(no_service: bool, system_home: bool) -> Result<()> {
    let mut ui = Ui::detect();
    let flash_home = project::flash_home()?;
    run_setup_for_home(flash_home, no_service, system_home, &mut ui)
}

/// Run setup for an already-resolved Flash home, using the caller's UI.
pub(crate) fn run_setup_for_home(
    flash_home: PathBuf,
    no_service: bool,
    system_home: bool,
    ui: &mut Ui,
) -> Result<()> {
    if system_home && !no_service {
        anyhow::bail!(
            "`--system-home` is intended for container setup; combine it with `--no-service`"
        );
    }
    let _ = ui.running("Setting up Flash, please wait")?;
    // Refuse before changing anything if another home is already registered.
    let trust_dir = trust::trust_dir()?;
    let system_registration = trust::is_system_trust_directory(trust_dir.as_deref());
    if system_home {
        trust::plan_system_home(&flash_home)?;
    } else if system_registration && trust::registered_home(trust_dir.as_deref())?.is_none() {
        let Some(dir) = trust_dir.as_deref() else {
            anyhow::bail!("system registration directory is unavailable");
        };
        anyhow::bail!("{}", trust::missing_registration_message(dir));
    }
    ui.long_step("Checking Flash home", || {
        trust::plan_registration(trust_dir.as_deref(), &flash_home).map(|_| ())
    })?;
    let real_git = ui.long_step("Checking Git", || project::find_real_git(&flash_home))?;
    let current_exe = ui.long_step("Finding Flash binary", || {
        std::env::current_exe().context("find current executable")
    })?;
    let home = ui.long_step("Reading home directory", home_dir)?;
    let paths = SetupPaths {
        flash_home,
        real_git,
        current_exe,
        shell_files: shell_files_for(&home),
    };
    ui.long_step("Installing Git wrapper", || {
        crate::setup::setup_wrapper(&paths)
    })?;
    ui.long_step("Writing shell environment", || {
        crate::setup::setup_env(&paths)
    })?;
    ui.long_step("Updating shell hooks", || {
        crate::setup::setup_shell_hooks(&paths)
    })?;
    ui.long_step("Installing run shims", || {
        crate::setup::setup_run_shims(&paths)
    })?;
    if !(system_registration && system_home) {
        ui.long_step("Registering Flash home", || {
            trust::register_home(trust_dir.as_deref(), &paths.flash_home).map(|_| ())
        })?;
    }
    if system_home {
        ui.long_step("Pinning Flash home for container users", || {
            trust::register_system_home(&paths.flash_home)
        })?;
    }
    if no_service {
        ui.long_step("Recording that no background service was requested", || {
            crate::setup::mark_service_skipped(&paths.flash_home)
        })?;
    } else {
        crate::setup::clear_service_skipped(&paths.flash_home)?;
        ui.long_step("Installing background service", || {
            crate::service::install(&paths.flash_home, &paths.current_exe).map_err(|error| {
                error.context(
                    "background service was not installed; protection is not active until the service runs",
                )
            })
        })?;
    }
    let _ = ui.styled_line(
        Tone::Ok,
        format_args!(
            "flash: setup complete; wrapper at {}",
            paths.flash_home.join("bin/git").display()
        ),
    )?;
    if no_service {
        let _ = ui.styled_line(
            Tone::Warn,
            format_args!(
                "flash: background service skipped; guarded Git checkpoints still work, but timeline watching is inactive until `flash daemon` runs"
            ),
        )?;
    }
    if ui.is_interactive() {
        let _ = ui.styled_line(
            Tone::Muted,
            format_args!("  next: reload this shell with `exec $SHELL -l` (or open a new terminal) so `git` uses the Flash wrapper, then run `flash on` in your project"),
        )?;
    }
    Ok(())
}
