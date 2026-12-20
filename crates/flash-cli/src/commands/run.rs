use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::trust;

pub fn run(command: &[OsString]) -> u8 {
    match exec_command(command) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("flash: {error}");
            1
        }
    }
}

fn exec_command(command: &[OsString]) -> Result<u8> {
    let Some(program) = command.first() else {
        bail!("flash run needs a command; use `flash run -- <command> [args...]`");
    };
    let flash_home = trust::cli_home()?;
    let bin_dir = flash_home.join("bin");
    let env_path = flash_home.join("env.sh");
    let run_bin = flash_home.join("run-bin");
    if !bin_dir.join("git").exists()
        || !env_path.is_file()
        || !run_bin.join("rm").exists()
        || !run_bin.join("mv").exists()
    {
        bail!("Flash is not set up; run `flash setup` first");
    }
    let path_env = child_path(&run_bin, &bin_dir)?;
    let mut child = Command::new(program);
    child
        .args(&command[1..])
        .env("FLASH_HOME", &flash_home)
        .env("BASH_ENV", &env_path)
        .env("ENV", &env_path)
        .env("PATH", path_env);

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = child.exec();
        let code = match error.kind() {
            io::ErrorKind::NotFound => 127,
            io::ErrorKind::PermissionDenied => 126,
            _ => 1,
        };
        eprintln!(
            "flash: cannot run {}: {error}",
            Path::new(program).display()
        );
        Ok(code)
    }
    #[cfg(not(unix))]
    {
        let status = child
            .status()
            .with_context(|| format!("run {}", Path::new(program).display()))?;
        Ok(status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .unwrap_or(1))
    }
}

fn child_path(run_bin: &Path, bin_dir: &Path) -> Result<OsString> {
    let run_canonical = fs::canonicalize(run_bin).ok();
    let bin_canonical = fs::canonicalize(bin_dir).ok();
    let current = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = vec![run_bin.to_path_buf(), bin_dir.to_path_buf()];
    for dir in std::env::split_paths(&current) {
        if dir.as_os_str().is_empty() || dir == run_bin || dir == bin_dir {
            continue;
        }
        if let Some(canonical) = &run_canonical
            && fs::canonicalize(&dir).ok().as_ref() == Some(canonical)
        {
            continue;
        }
        if let Some(canonical) = &bin_canonical
            && fs::canonicalize(&dir).ok().as_ref() == Some(canonical)
        {
            continue;
        }
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    std::env::join_paths(dirs).context("build PATH for child command")
}
