use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use flash_engine::{ProjectStatus, Vault, project_status};

use super::status_headline::{Headline, headline};
use crate::external_git;
use crate::json;
use crate::output::{CheckState, Tone, Ui};
use crate::project;
use crate::setup::{
    DoctorCheckState, DoctorReport, SetupPaths, doctor_machine, find_block, home_dir, hook_block,
    is_executable_file, path_from_bytes, render_env_file, resolve_link_target, shell_files_for,
    trim_newline,
};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

pub fn run(json_output: bool) -> u8 {
    let mut ui = Ui::detect();
    if !json_output {
        let _ = ui.running("Checking Flash protection, please wait");
    }
    let report = match run_doctor() {
        Ok(report) => report,
        Err(error) => return json::emit_error(json_output, &error),
    };
    if json_output {
        return print_json_report(&report);
    }
    run_report(report, &mut ui)
}

fn print_json_report(report: &DoctorReport) -> u8 {
    let checks: Vec<serde_json::Value> = report
        .checks
        .iter()
        .map(|check| {
            serde_json::json!({
                "name": check.name,
                "state": check.state.as_str(),
                "problems": check.problems,
            })
        })
        .collect();
    let value = serde_json::json!({
        "version": 1,
        "ok": report.problems.is_empty(),
        "problems": report.problems,
        "warnings": report.warnings,
        "checks": checks,
    });
    match json::write_line(&value) {
        Ok(true) => {
            if report.problems.is_empty() {
                0
            } else {
                1
            }
        }
        Ok(false) => 0,
        Err(error) => {
            eprintln!("flash: {error}");
            1
        }
    }
}

fn run_report(report: DoctorReport, ui: &mut Ui) -> u8 {
    match report {
        DoctorReport {
            problems,
            warnings,
            checks,
        } if problems.is_empty() && warnings.is_empty() => {
            match ui.styled_line(Tone::Ok, format_args!("flash: doctor found no problems")) {
                Ok(_) => {
                    print_checks(ui, &checks);
                    0
                }
                Err(error) => {
                    let _ = ui.error_line(Tone::Fail, format_args!("flash: {error}"));
                    1
                }
            }
        }
        DoctorReport {
            problems,
            warnings,
            checks,
        } if problems.is_empty() => {
            if ui.is_interactive() {
                let _ = ui.styled_line(
                    Tone::Warn,
                    format_args!("flash: doctor found {} warning(s)", warnings.len()),
                );
            }
            print_checks(ui, &checks);
            for warning in warnings {
                match ui.error_line(Tone::Warn, format_args!("warning: {warning}")) {
                    Ok(true) => {}
                    Ok(false) => return 0,
                    Err(_) => return 1,
                }
            }
            0
        }
        DoctorReport {
            problems,
            warnings,
            checks,
        } => {
            if ui.is_interactive() {
                let _ = ui.styled_line(
                    Tone::Fail,
                    format_args!("flash: doctor found {} problem(s)", problems.len()),
                );
            }
            print_checks(ui, &checks);
            for problem in problems {
                match ui.error_line(Tone::Fail, format_args!("problem: {problem}")) {
                    Ok(true) => {}
                    Ok(false) => return 0,
                    Err(_) => return 1,
                }
            }
            for warning in warnings {
                match ui.error_line(Tone::Warn, format_args!("warning: {warning}")) {
                    Ok(true) => {}
                    Ok(false) => return 0,
                    Err(_) => return 1,
                }
            }
            1
        }
    }
}

fn print_checks(ui: &mut Ui, checks: &[crate::setup::DoctorCheck]) {
    for check in checks {
        let state = match check.state {
            DoctorCheckState::Ok => CheckState::Ok,
            DoctorCheckState::Warn => CheckState::Warn,
            DoctorCheckState::Fail => CheckState::Fail,
            DoctorCheckState::Skip => CheckState::Skip,
        };
        let _ = ui.check(state, check.name);
    }
}

fn run_doctor() -> Result<DoctorReport> {
    let flash_home = crate::trust::cli_home()?;
    let current_exe = std::env::current_exe().context("find current executable")?;
    let home = home_dir()?;
    let trust_dir = crate::trust::trust_dir()?;
    let container_uid = crate::trust::is_system_trust_directory(trust_dir.as_deref());
    let paths = SetupPaths {
        real_git: flash_home.join("real-git"),
        flash_home: flash_home.clone(),
        current_exe,
        // A uid without a passwd entry has no per-user startup-file context.
        // Container images provide PATH/BASH_ENV directly instead.
        shell_files: if container_uid {
            Vec::new()
        } else {
            shell_files_for(&home)
        },
    };
    let current_path = std::env::var_os("PATH");
    let mut report = doctor_machine(&paths, current_path.as_deref());
    crate::shell_probe::check_shells(&paths, current_path.as_deref(), &mut report, container_uid);
    if crate::setup::service_was_skipped(&flash_home) {
        if crate::service::daemon_is_fresh(&flash_home) {
            report.add_state(
                "Background service",
                DoctorCheckState::Ok,
                vec!["daemon heartbeat is fresh; the foreground daemon may be managed by an external supervisor".to_string()],
            );
        } else {
            report.add_state(
                "Background service",
                DoctorCheckState::Skip,
                vec![
                    "service installation was intentionally skipped; run `flash daemon` under a supervisor to enable filesystem timeline capture".to_string(),
                ],
            );
        }
    } else if let Err(error) = crate::service::check(&flash_home) {
        report.add("Background service", vec![error.to_string()]);
    }
    let (state, problems) = crate::trust::check_registration(trust_dir.as_deref(), &flash_home);
    report.add_state("Flash home registration", state, problems);

    if let Ok(current) = std::env::current_dir()
        && let Ok(workspace) = project::find_workspace_from_vault(&flash_home, &current)
    {
        let mut project_problems = Vec::new();
        let vault_root = project::vault_path(&flash_home, &workspace)?;
        if !vault_root.is_dir() {
            project_problems.push(format!(
                "project {} is not protected; run `flash on`",
                workspace.display()
            ));
        } else if project::is_disabled(&vault_root) {
            project_problems.push(format!(
                "protection is off for {}; run `flash on`",
                workspace.display()
            ));
        } else {
            match Vault::open(&vault_root).and_then(|vault| vault.harden().map(|()| vault)) {
                Ok(vault) => match project_status(&vault, current_ms(), 5_000) {
                    Ok(status) => {
                        let guard_blocked =
                            external_git::warning_for(&flash_home, &workspace).is_some();
                        let state = project_protection_diagnostic(
                            &status,
                            false,
                            guard_blocked,
                            crate::setup::guard_wrapper_is_installed(&flash_home)
                                || crate::setup::system_wrapper_is_installed(),
                            crate::service::daemon_is_fresh(&flash_home),
                        );
                        match state {
                            (DoctorCheckState::Ok, _) => {}
                            (state, messages) => {
                                report.add_state("Project protection", state, messages);
                            }
                        }
                    }
                    Err(error) => project_problems.push(format!(
                        "cannot read protection status for {}: {error}",
                        workspace.display()
                    )),
                },
                Err(error) => project_problems.push(format!(
                    "cannot open vault for {}: {error}",
                    workspace.display()
                )),
            }
        }
        if !project_problems.is_empty() {
            report.add("Project protection", project_problems);
        } else if !report
            .checks
            .iter()
            .any(|check| check.name == "Project protection")
        {
            // The successful project state was added above only when it was
            // non-OK; make the ordinary protected case visible as an OK row.
            report.add("Project protection", Vec::new());
        }
        if let Some(warning) = external_git::warning_for(&flash_home, &workspace) {
            report.add_state(
                "Git metadata location",
                DoctorCheckState::Warn,
                vec![warning.to_string()],
            );
        }
    }
    crate::pair::add_to_report(&mut report, &flash_home);
    Ok(report)
}

fn project_protection_diagnostic(
    status: &ProjectStatus,
    disabled: bool,
    guard_blocked: bool,
    guard_installed: bool,
    daemon_running: bool,
) -> (DoctorCheckState, Vec<String>) {
    let headline = headline(
        status,
        disabled,
        guard_blocked,
        guard_installed,
        daemon_running,
    );
    match headline {
        Headline::Protected => (DoctorCheckState::Ok, Vec::new()),
        Headline::GuardOnly | Headline::TimelineOnly | Headline::MissingGuard => {
            (DoctorCheckState::Warn, vec![headline.line()])
        }
        Headline::Degraded(_) | Headline::NotProtected(_) => {
            (DoctorCheckState::Fail, vec![headline.line()])
        }
    }
}

fn current_ms() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        Err(_) => 0,
    }
}

pub(crate) fn check_env_file(paths: &SetupPaths, env_path: &Path, problems: &mut Vec<String>) {
    let bin = paths.flash_home.join("bin");
    let user_bin = crate::setup::user_bin(paths);
    let expected = match render_env_file(&paths.flash_home, &bin, user_bin.as_deref()) {
        Ok(bytes) => bytes,
        Err(error) => {
            problems.push(format!("cannot render expected env.sh: {error}"));
            return;
        }
    };
    match fs::read(env_path) {
        Ok(contents) if contents == expected => {}
        Ok(_) => problems.push(format!(
            "shell environment file {} is outdated; run `flash setup`",
            env_path.display()
        )),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => problems.push(format!(
            "shell environment file is missing at {}; run `flash setup`",
            env_path.display()
        )),
        Err(error) => problems.push(format!("cannot read {}: {error}", env_path.display())),
    }
}

pub(crate) fn check_shell_hooks(files: &[PathBuf], env_path: &Path, problems: &mut Vec<String>) {
    for file in files {
        let expected = match hook_block(file, env_path) {
            Ok(block) => block,
            Err(error) => {
                problems.push(format!("cannot render Flash shell hook: {error}"));
                return;
            }
        };
        match fs::read(file) {
            Ok(bytes) => match find_block(&bytes) {
                Ok(Some((start, end))) if &bytes[start..end] == expected.as_slice() => {}
                Ok(Some(_)) => problems.push(format!(
                    "shell file {} has an outdated Flash hook; run `flash setup`",
                    file.display()
                )),
                Ok(None) => problems.push(format!(
                    "shell file {} is missing the Flash PATH hook; run `flash setup`",
                    file.display()
                )),
                Err(_) => problems.push(format!(
                    "shell file {} has a malformed Flash hook; run `flash setup`",
                    file.display()
                )),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => problems.push(format!(
                "shell file {} is missing the Flash PATH hook; run `flash setup`",
                file.display()
            )),
            Err(error) => problems.push(format!(
                "cannot read shell file {}: {error}",
                file.display()
            )),
        }
    }
}

fn read_wrapper_target(wrapper: &Path, problems: &mut Vec<String>) -> Option<PathBuf> {
    let metadata = match fs::symlink_metadata(wrapper) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            problems.push(format!(
                "Git wrapper is missing at {}; run `flash setup`",
                wrapper.display()
            ));
            return None;
        }
        Err(error) => {
            problems.push(format!(
                "cannot stat wrapper {}: {error}",
                wrapper.display()
            ));
            return None;
        }
    };
    if !metadata.file_type().is_symlink() {
        problems.push(format!(
            "Git wrapper {} is not a symlink; run `flash setup`",
            wrapper.display()
        ));
        return None;
    }
    match fs::read_link(wrapper) {
        Ok(target) => Some(resolve_link_target(wrapper, target)),
        Err(error) => {
            problems.push(format!(
                "cannot read wrapper {}: {error}",
                wrapper.display()
            ));
            None
        }
    }
}

pub(crate) fn check_wrapper(
    paths: &SetupPaths,
    wrapper: &Path,
    problems: &mut Vec<String>,
) -> Option<PathBuf> {
    let target = read_wrapper_target(wrapper, problems)?;
    let canonical_target = fs::canonicalize(&target).ok();
    if !is_executable_file(&target) {
        problems.push(format!(
            "Git wrapper {} points to a missing or non-executable target {}; run `flash setup`",
            wrapper.display(),
            target.display()
        ));
    }
    if let Ok(current) = fs::canonicalize(&paths.current_exe)
        && canonical_target.as_ref() != Some(&current)
    {
        problems.push(format!(
            "Git wrapper {} points to {}, not this Flash binary {}; run `flash setup`",
            wrapper.display(),
            target.display(),
            paths.current_exe.display()
        ));
    }
    if target == wrapper {
        problems.push(format!(
            "Git wrapper {} points to itself; run `flash setup`",
            wrapper.display()
        ));
    }
    Some(target)
}

fn read_real_git(paths: &SetupPaths, problems: &mut Vec<String>) -> Option<PathBuf> {
    let real_git_file = paths.flash_home.join("real-git");
    let bytes = match fs::read(&real_git_file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            problems.push(format!(
                "real Git path is missing at {}; run `flash setup`",
                real_git_file.display()
            ));
            return None;
        }
        Err(error) => {
            problems.push(format!("cannot read {}: {error}", real_git_file.display()));
            return None;
        }
    };
    let trimmed = trim_newline(&bytes);
    match path_from_bytes(trimmed) {
        Ok(path) if !path.as_os_str().is_empty() => Some(path),
        _ => {
            problems.push(format!(
                "real Git path is empty or invalid at {}; run `flash setup`",
                real_git_file.display()
            ));
            None
        }
    }
}

pub(crate) fn check_real_git(
    paths: &SetupPaths,
    wrapper: &Path,
    wrapper_target: Option<&Path>,
    problems: &mut Vec<String>,
) {
    let Some(real) = read_real_git(paths, problems) else {
        return;
    };
    if !real.is_absolute() {
        problems.push(format!(
            "real Git path {} is not absolute; run `flash setup`",
            real.display()
        ));
    }
    if !is_executable_file(&real) {
        problems.push(format!(
            "real Git path {} is not executable; run `flash setup`",
            real.display()
        ));
    }
    let canonical_real = fs::canonicalize(&real).ok();
    let wrapper_canonical = fs::canonicalize(wrapper).ok();
    let current_canonical = fs::canonicalize(&paths.current_exe).ok();
    let wrapper_target_canonical = wrapper_target.and_then(|path| fs::canonicalize(path).ok());
    let points_to_wrapper = real == wrapper
        || canonical_real.is_some_and(|path| {
            Some(&path) == wrapper_canonical.as_ref()
                || Some(&path) == wrapper_target_canonical.as_ref()
                || Some(&path) == current_canonical.as_ref()
        });
    if points_to_wrapper {
        problems.push(format!(
            "real Git path {} points to the Flash wrapper or current Flash binary; run `flash setup`",
            real.display()
        ));
    }
}

pub(crate) fn check_effective_git(
    path_env: Option<&OsStr>,
    wrapper: &Path,
    wrapper_target: Option<&Path>,
    problems: &mut Vec<String>,
) {
    let Some(path_env) = path_env else {
        problems.push("PATH is not set; cannot verify the Git wrapper".to_string());
        return;
    };
    let Some(effective) = effective_git(path_env) else {
        problems.push("no executable git found on PATH; run `flash setup`".to_string());
        return;
    };
    let wrapper_canonical = fs::canonicalize(wrapper).ok();
    let target_canonical = wrapper_target.and_then(|path| fs::canonicalize(path).ok());
    let effective_canonical = fs::canonicalize(&effective).ok();
    let is_wrapper = effective == wrapper
        || effective_canonical.is_some_and(|path| {
            Some(&path) == wrapper_canonical.as_ref() || Some(&path) == target_canonical.as_ref()
        });
    if !is_wrapper {
        problems.push(format!(
            "effective git on PATH is {}, not the Flash wrapper at {}; put the wrapper directory first on PATH",
            effective.display(),
            wrapper.display()
        ));
    }
}

pub(crate) fn effective_git(path_env: &OsStr) -> Option<PathBuf> {
    for dir in std::env::split_paths(path_env) {
        let candidate = if dir.as_os_str().is_empty() {
            PathBuf::from("git")
        } else {
            dir.join("git")
        };
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

#[cfg(test)]
mod protection_tests {
    use super::*;

    fn healthy() -> ProjectStatus {
        ProjectStatus {
            protected: true,
            reason: None,
            last_snapshot_ms: Some(1),
            last_check_age_ms: 0,
            capture_lag_ms: None,
            pending: false,
            last_capture_ms: Some(1),
            last_reconcile_ms: Some(1),
            degraded: false,
            event_error: None,
            save_error: None,
            watch_error: None,
            tracked_files_error: None,
            status_error: None,
            disk_bytes: 0,
            free_bytes: u64::MAX,
            low_disk: false,
            skipped_files: Vec::new(),
        }
    }

    #[test]
    fn doctor_warns_when_the_timeline_is_available_but_the_git_guard_is_blocked() {
        let (state, messages) = project_protection_diagnostic(&healthy(), false, true, true, true);
        assert_eq!(state, DoctorCheckState::Warn);
        assert!(messages[0].contains("timeline only"));
    }

    #[test]
    fn doctor_warns_when_only_synchronous_guard_checkpoints_are_available() {
        let status = ProjectStatus {
            protected: false,
            reason: Some("watcher is not running".to_string()),
            ..healthy()
        };
        let (state, messages) = project_protection_diagnostic(&status, false, false, true, false);
        assert_eq!(state, DoctorCheckState::Warn);
        assert!(messages[0].contains("guard only"));
    }

    #[test]
    fn doctor_fails_when_the_person_has_turned_protection_off() {
        let (state, messages) = project_protection_diagnostic(&healthy(), true, false, true, true);
        assert_eq!(state, DoctorCheckState::Fail);
        assert!(messages[0].contains("protection is off"));
    }
}
