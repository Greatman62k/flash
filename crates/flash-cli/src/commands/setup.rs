use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::confirm;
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
    run_setup_for_home(flash_home.clone(), no_service, system_home, &mut ui)?;
    finish_setup(&mut ui, &flash_home, system_home)
}

/// After a direct `flash setup`, offer the next steps on an interactive
/// terminal: protect the current project folder and start a fresh login shell.
fn finish_setup(ui: &mut Ui, flash_home: &Path, system_home: bool) -> Result<()> {
    if !ui.is_interactive() {
        return Ok(());
    }
    if !system_home && confirm::terminal_available() {
        offer_next_steps(ui, flash_home)?;
    }
    print_next_hint(ui)
}

fn offer_next_steps(ui: &mut Ui, flash_home: &Path) -> Result<()> {
    let current = std::env::current_dir().context("read current directory")?;
    if let Ok(workspace) = project::find_workspace_from_vault(flash_home, &current) {
        let prompt = project_prompt(&workspace);
        if confirm::ask(&prompt).context("`flash on` after setup")? {
            // `on` prints its own steps, warnings and errors; setup has already
            // succeeded, so a watcher warning is not turned into a setup error.
            let _ = crate::commands::on::run();
        }
    }
    if let Some(shell) = login_shell_for_reload() {
        let prompt = shell_prompt(&shell);
        if confirm::ask(&prompt).context("start a new shell after setup")? {
            let _ = ui.styled_line(
                Tone::Muted,
                format_args!("flash: starting a new login shell; exit it to return to this shell"),
            )?;
            if let Err(error) = exec_login_shell(&shell) {
                let _ = ui.styled_line(
                    Tone::Warn,
                    format_args!(
                        "flash: could not start {}: {error}; reload manually with `exec $SHELL -l`",
                        shell.display()
                    ),
                )?;
            }
        }
    }
    Ok(())
}

fn project_prompt(workspace: &Path) -> String {
    format!(
        "This is the project folder: {}. Run `flash on` to protect it now? [y/N] ",
        workspace.display()
    )
}

fn shell_prompt(shell: &Path) -> String {
    format!(
        "Start a new login shell now with `{} -l` so the Flash wrapper is active? [y/N] ",
        shell.display()
    )
}

fn login_shell_for_reload() -> Option<PathBuf> {
    let shell = std::env::var_os("SHELL")?;
    let path = PathBuf::from(shell);
    if path.as_os_str().is_empty() {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    matches!(name, "bash" | "zsh").then_some(path)
}

#[cfg(unix)]
fn exec_login_shell(shell: &Path) -> Result<()> {
    use std::os::unix::process::CommandExt;

    let error = std::process::Command::new(shell).arg("-l").exec();
    Err(anyhow::Error::new(error).context(format!("start {} -l", shell.display())))
}

#[cfg(not(unix))]
fn exec_login_shell(_shell: &Path) -> Result<()> {
    anyhow::bail!("starting a new shell is not supported on this platform")
}

fn print_next_hint(ui: &mut Ui) -> Result<()> {
    let _ = ui.styled_line(
        Tone::Muted,
        format_args!("  next: reload this shell with `exec $SHELL -l` (or open a new terminal) so `git` uses the Flash wrapper, then run `flash on` in your project"),
    )?;
    Ok(())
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
    // All of them at once, and before any file is written.
    ui.long_step("Checking Flash links", || {
        crate::setup::links::check(&paths, &crate::setup::system_bin_dir())
    })?;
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
    let agents = ui.long_step("Detecting coding agents", || {
        Ok(crate::agent_hooks::detect(&home))
    })?;
    let names = agents
        .iter()
        .map(|agent| agent.name())
        .collect::<Vec<_>>()
        .join(", ");
    let summary = if names.is_empty() {
        "none detected".to_string()
    } else {
        names
    };
    let _ = ui.styled_line(Tone::Muted, format_args!("  agent hooks: {summary}"))?;
    for agent in &agents {
        let label = format!("Installing agent hook: {}", agent.name());
        ui.long_step(&label, || {
            crate::agent_hooks::install(&home, &paths.current_exe, *agent)
        })?;
        if let Some(change) = crate::agent_hooks::started_with(&home, *agent) {
            let _ = ui.styled_line(Tone::Warn, format_args!("  note: {change}"))?;
        }
        if let Some(note) = agent.adapter().note {
            let _ = ui.styled_line(Tone::Muted, format_args!("  note: {note}"))?;
        }
    }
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
    // The daemon's first start reads the event log from here.
    if let Err(error) = crate::events::seed_position(&paths.flash_home) {
        eprintln!("flash: could not save the event log position: {error:#}");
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
    let _ = ui.styled_line(
        Tone::Muted,
        format_args!("  flash home: {}", paths.flash_home.display()),
    )?;
    if no_service {
        let _ = ui.styled_line(
            Tone::Warn,
            format_args!(
                "flash: background service skipped; guarded Git checkpoints still work, but timeline watching is inactive until `flash daemon` runs"
            ),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_name_the_project_and_the_new_shell() {
        let project = project_prompt(Path::new("/tmp/demo-codebase"));
        assert!(project.contains("/tmp/demo-codebase"), "{project}");
        assert!(project.contains("flash on"), "{project}");
        assert!(project.contains("[y/N]"), "{project}");
        let shell = shell_prompt(Path::new("/bin/zsh"));
        assert!(shell.contains("/bin/zsh -l"), "{shell}");
        assert!(shell.contains("[y/N]"), "{shell}");
    }
}
