use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::output::{Tone, Ui};
use crate::uninstall::{self, BinaryOutcome, UninstallPaths, UninstallReport};
use crate::{confirm, project, setup, trust};

/// Printed when the integration is removed but the program itself is still
/// installed. The exact wording is part of the command's contract.
const STILL_INSTALLED: &str = "Flash is still installed. Run `flash uninstall --binary` or `cargo uninstall flash-cli` to remove the program.";

pub fn run(system: bool, system_home: bool, purge: bool, yes: bool, binary: bool) -> u8 {
    let result = if system {
        run_system_uninstall()
    } else {
        run_uninstall(system_home, purge, yes, binary)
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flash: {error:#}");
            1
        }
    }
}

fn run_system_uninstall() -> Result<()> {
    let mut ui = Ui::detect();
    let current_exe = std::env::current_exe().context("find current executable")?;
    let dir = setup::system_bin_dir();
    match uninstall::remove_system_wrapper(&dir, &current_exe)? {
        Some(path) => {
            let _ = ui.styled_line(
                Tone::Ok,
                format_args!("flash: removed system Git wrapper at {}", path.display()),
            )?;
        }
        None => {
            let _ = ui.styled_line(
                Tone::Muted,
                format_args!(
                    "flash: no system Git wrapper at {}",
                    dir.join("git").display()
                ),
            )?;
        }
    }
    Ok(())
}

fn run_uninstall(system_home: bool, purge: bool, yes: bool, binary: bool) -> Result<()> {
    let mut ui = Ui::detect();
    let trust_dir = trust::trust_dir()?;
    let system_registration = trust::is_system_trust_directory(trust_dir.as_deref());
    if system_registration && !system_home {
        bail!(
            "this account uses the system Flash home registration; run `flash uninstall --system-home` as root"
        );
    }
    if system_home {
        trust::require_root("`flash uninstall --system-home` must be run as root")?;
    }
    let home = resolve_home(trust_dir.as_deref(), system_home, &mut ui)?;
    let user_home = setup::home_dir()?;
    let mut shell_files = setup::shell_files_for(&user_home);
    let default_fish = setup::fish::default_hook_file(&user_home);
    if !shell_files.contains(&default_fish) && default_fish.is_file() {
        shell_files.push(default_fish);
    }
    let paths = UninstallPaths {
        flash_home: home.clone(),
        shell_files,
        user_home,
        current_exe: std::env::current_exe().context("find current executable")?,
    };
    if !confirm_uninstall(&mut ui, &home, purge, yes)? {
        return Ok(());
    }
    let _ = ui.running("Uninstalling Flash, please wait")?;
    ui.long_step("Checking what to remove", || {
        uninstall::preflight(&paths, trust_dir.as_deref(), system_home)
    })?;
    let mut progress = UiProgress(&mut ui);
    let report = uninstall::apply(
        &paths,
        trust_dir.as_deref(),
        system_home,
        purge,
        &mut progress,
    )?;
    print_report(&mut ui, &report, &home, purge)?;
    let binary_removed = if binary {
        let target = binary_path()?;
        match ui.long_step("Removing Flash binary", || {
            uninstall::remove_binary(&target)
        }) {
            Ok(outcome) => {
                print_binary_outcome(&mut ui, &outcome)?;
                true
            }
            Err(error) => {
                if !purge {
                    print_kept(&mut ui, &home, false)?;
                }
                return Err(error);
            }
        }
    } else {
        false
    };
    if !purge {
        print_kept(&mut ui, &home, binary_removed)?;
    }
    print_final(&mut ui, &report, &home, purge, binary_removed)?;
    Ok(())
}

fn confirm_uninstall(ui: &mut Ui, home: &Path, purge: bool, yes: bool) -> Result<bool> {
    if purge && yes {
        confirm::require_terminal().context("`flash uninstall --purge --yes`")?;
        return Ok(true);
    }
    let (prompt, context) = if purge {
        (
            format!(
                "Remove Flash's integration and delete all Flash snapshots and history in {}? This cannot be undone. [y/N] ",
                home.display()
            ),
            "`flash uninstall --purge`",
        )
    } else {
        (
            "Remove Flash's integration (service, Git wrapper, shell hooks, run shims, agent hooks and home registration)? Snapshots stay. [y/N] "
                .to_string(),
            "`flash uninstall`",
        )
    };
    if confirm::ask_person(&prompt).context(context)? {
        Ok(true)
    } else {
        let _ = ui.styled_line(Tone::Muted, format_args!("flash: uninstall cancelled"))?;
        Ok(false)
    }
}

fn binary_path() -> Result<PathBuf> {
    #[cfg(feature = "test-seams")]
    if let Some(path) = std::env::var_os("FLASH_TEST_EXE").filter(|path| !path.is_empty()) {
        return Ok(PathBuf::from(path));
    }
    std::env::current_exe().context("find current executable")
}

struct UiProgress<'a>(&'a mut Ui);

impl uninstall::Progress for UiProgress<'_> {
    fn step<T>(&mut self, label: &str, action: impl FnOnce() -> Result<T>) -> Result<T> {
        self.0.step(label, action)
    }

    fn long_step<T>(&mut self, label: &str, action: impl FnOnce() -> Result<T>) -> Result<T> {
        self.0.long_step(label, action)
    }
}

fn resolve_home(trust_dir: Option<&Path>, system_home: bool, ui: &mut Ui) -> Result<PathBuf> {
    let registered = if system_home {
        trust::registered_system_home().ok().flatten()
    } else {
        trust::registered_home(trust_dir).ok().flatten()
    };
    let Some(home) = registered else {
        return project::flash_home();
    };
    if let Some(requested) = std::env::var_os("FLASH_HOME").filter(|value| !value.is_empty()) {
        let requested = PathBuf::from(requested);
        if requested != home && !trust::same_directory(&requested, &home) {
            let _ = ui.styled_line(
                Tone::Muted,
                format_args!(
                    "flash: using the registered home {} (ignoring FLASH_HOME={})",
                    home.display(),
                    requested.display()
                ),
            )?;
        }
    }
    Ok(home)
}

fn print_report(ui: &mut Ui, report: &UninstallReport, home: &Path, purge: bool) -> Result<()> {
    let nothing = report.service.is_none()
        && report.shell_files.is_empty()
        && report.wrappers.is_empty()
        && report.agent_hooks.is_empty()
        && report.registration.is_empty()
        && report.purged.is_empty();
    if nothing && !purge {
        let _ = ui.styled_line(Tone::Muted, format_args!("flash: nothing to remove"))?;
        return Ok(());
    }
    if let Some(path) = &report.service {
        let _ = ui.styled_line(
            Tone::Ok,
            format_args!("flash: removed background service {}", path.display()),
        )?;
    }
    for file in &report.shell_files {
        let _ = ui.styled_line(
            Tone::Ok,
            format_args!("flash: removed shell hook from {}", file.display()),
        )?;
    }
    for path in &report.wrappers {
        let _ = ui.styled_line(Tone::Ok, format_args!("flash: removed {}", path.display()))?;
    }
    for path in &report.agent_hooks {
        let _ = ui.styled_line(
            Tone::Ok,
            format_args!("flash: removed agent hook from {}", path.display()),
        )?;
    }
    for path in &report.registration {
        let _ = ui.styled_line(
            Tone::Ok,
            format_args!("flash: removed registration {}", path.display()),
        )?;
    }
    if purge {
        if !report.purged.is_empty() {
            let _ = ui.styled_line(
                Tone::Ok,
                format_args!("flash: removed Flash data from {}", home.display()),
            )?;
        }
        if report.home_removed {
            let _ = ui.styled_line(
                Tone::Ok,
                format_args!("flash: removed empty Flash home {}", home.display()),
            )?;
        } else if report.home_leftover {
            let _ = ui.styled_line(
                Tone::Warn,
                format_args!("flash: left other files in {}", home.display()),
            )?;
        }
    }
    if report.daemon_running {
        let _ = ui.styled_line(
            Tone::Warn,
            format_args!(
                "flash: warning: a flash daemon still appears to be running for {}; stop it",
                home.display()
            ),
        )?;
    }
    if shell_uses_wrapper(home) {
        let _ = ui.styled_line(
            Tone::Muted,
            format_args!("flash: reload this shell with `exec $SHELL -l` (or open a new terminal) to stop using the Flash wrapper in this session"),
        )?;
    }
    Ok(())
}

fn print_binary_outcome(ui: &mut Ui, outcome: &BinaryOutcome) -> Result<()> {
    match outcome {
        BinaryOutcome::Cargo { path, .. } => {
            let _ = ui.styled_line(
                Tone::Ok,
                format_args!(
                    "flash: removed Flash binary {} (via cargo uninstall flash-cli)",
                    path.display()
                ),
            )?;
        }
        BinaryOutcome::Deleted(path) => {
            let _ = ui.styled_line(
                Tone::Ok,
                format_args!("flash: removed Flash binary {}", path.display()),
            )?;
        }
        BinaryOutcome::AlreadyGone(path) => {
            let _ = ui.styled_line(
                Tone::Muted,
                format_args!("flash: Flash binary {} was already gone", path.display()),
            )?;
        }
    }
    Ok(())
}

fn print_final(
    ui: &mut Ui,
    report: &UninstallReport,
    home: &Path,
    purge: bool,
    binary_removed: bool,
) -> Result<()> {
    if !binary_removed {
        let _ = ui.styled_line(Tone::Warn, format_args!("{STILL_INSTALLED}"))?;
        return Ok(());
    }
    let message = if purge && !report.purged.is_empty() {
        format!("flash: uninstalled and purged data from {}", home.display())
    } else {
        "flash: uninstalled".to_string()
    };
    let _ = ui.styled_line(Tone::Ok, format_args!("{message}"))?;
    Ok(())
}

fn print_kept(ui: &mut Ui, home: &Path, binary_removed: bool) -> Result<()> {
    if !uninstall::purge_has_data(home) {
        return Ok(());
    }
    if binary_removed {
        let quoted =
            setup::shell_quote_path(home).unwrap_or_else(|_| format!("'{}'", home.display()));
        let _ = ui.styled_line(
            Tone::Muted,
            format_args!(
                "flash: snapshots kept in {}; the Flash binary is gone, so delete them yourself with `rm -rf {quoted}` (this removes anything else in that directory) if you no longer need them",
                home.display()
            ),
        )?;
    } else {
        let _ = ui.styled_line(
            Tone::Muted,
            format_args!(
                "flash: snapshots kept in {}; run `flash uninstall --purge` with the same FLASH_HOME to delete them (add `--binary` to remove the program too)",
                home.display()
            ),
        )?;
    }
    Ok(())
}

fn shell_uses_wrapper(home: &Path) -> bool {
    let wrapper_dir = home.join("bin");
    let env_path = home.join("env.sh");
    let path_has = std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir == wrapper_dir));
    let bash_env = std::env::var_os("BASH_ENV").is_some_and(|value| Path::new(&value) == env_path);
    path_has || bash_env
}
