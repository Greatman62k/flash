use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::output::{Tone, Ui};
use crate::uninstall::{self, UninstallPaths, UninstallReport};
use crate::{confirm, project, setup, trust};

pub fn run(system: bool, system_home: bool, purge: bool, yes: bool) -> u8 {
    let result = if system {
        run_system_uninstall()
    } else {
        run_uninstall(system_home, purge, yes)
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

fn run_uninstall(system_home: bool, purge: bool, yes: bool) -> Result<()> {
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
    let paths = UninstallPaths {
        flash_home: home.clone(),
        shell_files: setup::shell_files_for(&user_home),
        current_exe: std::env::current_exe().context("find current executable")?,
    };
    uninstall::preflight(&paths, trust_dir.as_deref(), system_home)?;
    if purge && uninstall::purge_has_data(&home) && !yes {
        let prompt = format!(
            "Delete all Flash snapshots and history in {}? This cannot be undone. [y/N] ",
            home.display()
        );
        if !confirm::ask(&prompt)? {
            let _ = ui.styled_line(Tone::Muted, format_args!("flash: uninstall cancelled"))?;
            return Ok(());
        }
    }
    let report = uninstall::apply(&paths, trust_dir.as_deref(), system_home, purge)?;
    print_report(&mut ui, &report, &home, purge)?;
    Ok(())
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
        && report.registration.is_empty()
        && report.purged.is_empty();
    if nothing && !purge {
        let _ = ui.styled_line(Tone::Muted, format_args!("flash: nothing to remove"))?;
        print_kept(ui, home)?;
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
    if !purge {
        print_kept(ui, home)?;
    }
    if shell_uses_wrapper(home) {
        let _ = ui.styled_line(
            Tone::Muted,
            format_args!("flash: open a new shell to stop using the Flash wrapper in this session"),
        )?;
    }
    let message = if purge && !report.purged.is_empty() {
        format!("flash: uninstalled and purged data from {}", home.display())
    } else {
        "flash: uninstalled".to_string()
    };
    let _ = ui.styled_line(Tone::Ok, format_args!("{message}"))?;
    Ok(())
}

fn print_kept(ui: &mut Ui, home: &Path) -> Result<()> {
    if uninstall::purge_has_data(home) {
        let _ = ui.styled_line(
            Tone::Muted,
            format_args!(
                "flash: snapshots kept in {}; run `flash uninstall --purge` with the same FLASH_HOME to delete them",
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
