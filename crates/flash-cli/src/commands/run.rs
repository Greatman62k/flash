use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use flash_engine::{SnapshotKind, Vault, checkpoint};

use crate::guard::run::auto_enroll;
use crate::progress_line;
use crate::{enrolled, events, external_git, project, trust};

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
    // Best effort: the guard still enrols, or blocks, at the first guarded command.
    if let Err(error) = protect_before_start(&flash_home, "flash run") {
        eprintln!("flash: warning: this project is not protected yet: {error:#}");
    }
    if let Some(warning) = unwatched_warning(&flash_home) {
        eprintln!("flash: warning: {warning}");
    }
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
        drop(flash_engine::perf::span("run.exec"));
        flash_engine::perf::flush("Cli run-before-exec");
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

/// Enrol the project the current directory is in and save its first snapshot,
/// so that the agent's first guarded command does not have to. Does nothing
/// outside a Git repository, in the home or root directory, in a layout the
/// guard blocks, or where a vault is switched off or has a snapshot already.
pub(crate) fn protect_before_start(home: &Path, source: &str) -> Result<()> {
    let _perf_fn = flash_engine::perf::span("hook.protect_before_start");
    let current = std::env::current_dir().context("read current directory")?;
    let Ok(root) = project::find_workspace(&current) else {
        return Ok(());
    };
    if root == Path::new("/") || project::home_dir().is_ok_and(|user| user == root) {
        return Ok(());
    }
    let vault_path = project::vault_path(home, &root)?;
    let vault = if vault_path.is_dir() {
        // This runs before every agent command, so read HEAD directly.
        let saved =
            fs::read(vault_path.join("HEAD")).is_ok_and(|head| !head.trim_ascii().is_empty());
        if saved || project::is_disabled(&vault_path) {
            return Ok(());
        }
        // An agent can stop a hook before the first snapshot is saved.
        let vault = Vault::open(&vault_path)?;
        project::write_workspace(&vault_path, &root)?;
        vault
    } else {
        if external_git::warning_for(home, &root).is_some() {
            return Ok(());
        }
        // A record without a vault means the history was deleted. Never paper over it.
        if enrolled::exists(home, &root)? {
            bail!(
                "its vault is missing from {}, so the earlier history is lost; tell the user, and run `flash status` there",
                vault_path.display()
            );
        }
        let vault = auto_enroll(home, &root, &vault_path)?;
        events::record_best_effort(home, "auto-enroll", Some(&root), source);
        vault
    };
    eprintln!(
        "flash: protecting {}; saving the first snapshot",
        root.display()
    );
    enrolled::refresh(home, &root)?;
    progress_line::watch("saving the first snapshot", || {
        checkpoint(
            &vault,
            &root,
            SnapshotKind::Baseline,
            Some(source.to_string()),
        )
    })
    .context("save the first snapshot")?;
    Ok(())
}

const UNWATCHED: &str = "the Flash background service is not responding, so ordinary file changes in this project are not being captured; run `flash status`";

/// What to tell an agent's user when the project here is protected but the
/// service has no fresh heartbeat: it is stopped, stuck or was never started.
pub(crate) fn unwatched_warning(home: &Path) -> Option<&'static str> {
    let _perf_fn = flash_engine::perf::span("hook.unwatched_warning");
    let current = std::env::current_dir().ok()?;
    let root = project::find_workspace(&current).ok()?;
    let vault = project::vault_path(home, &root).ok()?;
    (vault.is_dir() && !project::is_disabled(&vault) && !crate::service::daemon_is_fresh(home))
        .then_some(UNWATCHED)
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
