use anyhow::{Context, Result};

use crate::output::{Printer, error_line};
use crate::project;
use crate::setup::{SetupPaths, doctor_machine};

pub fn run() -> u8 {
    match run_doctor() {
        Ok(problems) if problems.is_empty() => {
            let mut printer = Printer::new();
            let _ = printer.line(format_args!("flash: doctor found no problems"));
            0
        }
        Ok(problems) => {
            for problem in problems {
                if !error_line(format_args!("problem: {problem}")) {
                    return 0;
                }
            }
            1
        }
        Err(error) => {
            let _ = error_line(format_args!("flash: {error}"));
            1
        }
    }
}

fn run_doctor() -> Result<Vec<String>> {
    let flash_home = project::flash_home()?;
    let current_exe = std::env::current_exe().context("find current executable")?;
    let home = project::home_dir()?;
    let paths = SetupPaths {
        real_git: flash_home.join("real-git"),
        flash_home: flash_home.clone(),
        current_exe,
        shell_files: vec![
            home.join(".profile"),
            home.join(".bashrc"),
            home.join(".zshrc"),
            home.join(".zshenv"),
        ],
    };
    let mut problems = doctor_machine(&paths, std::env::var_os("PATH").as_deref()).problems;
    if let Err(error) = crate::service::check() {
        problems.push(error.to_string());
    }

    if let Ok(current) = std::env::current_dir()
        && let Ok(workspace) = project::find_workspace(&current)
    {
        let vault_root = project::vault_path(&flash_home, &workspace)?;
        if !vault_root.is_dir() {
            problems.push(format!(
                "project {} is not protected; run `flash on`",
                workspace.display()
            ));
        } else if project::is_disabled(&vault_root) {
            problems.push(format!(
                "protection is off for {}; run `flash on`",
                workspace.display()
            ));
        }
    }
    Ok(problems)
}
