//! `rm` and `mv` shims used only under `flash run`.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use flash_engine::{SnapshotKind, Vault, checkpoint};

use crate::project;

pub fn run(args: Vec<OsString>) -> u8 {
    let Some(argv0) = args.first() else {
        eprintln!("flash: shim invoked without a tool name");
        return 1;
    };
    let Some(tool) = Path::new(argv0).file_stem().and_then(OsStr::to_str) else {
        eprintln!("flash: shim tool name is not valid UTF-8");
        return 1;
    };
    let tool_args = &args[1..];
    let real = match find_real_tool(tool) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("flash: {error}");
            return 127;
        }
    };
    if let Err(error) = checkpoint_if_needed(tool, tool_args) {
        eprintln!(
            "flash: BLOCKED {tool} {}\n  reason: {error}\n  next: fix the problem or run the real tool directly",
            arguments_text(tool_args)
        );
        return 1;
    }
    exec_real(&real, tool_args)
}

fn checkpoint_if_needed(tool: &str, args: &[OsString]) -> Result<()> {
    let current = std::env::current_dir().context("read current directory")?;
    let home = project::flash_home()?;
    let Ok(workspace) = project::find_workspace_from_vault(&home, &current) else {
        return Ok(());
    };
    let vault_root = project::vault_path(&home, &workspace)?;
    if !vault_root.is_dir() || project::is_disabled(&vault_root) {
        return Ok(());
    }
    if !targets_protected(&workspace, &current, args) {
        return Ok(());
    }
    let vault = Vault::open(&vault_root)?;
    checkpoint(
        &vault,
        &workspace,
        SnapshotKind::Guard,
        Some(format!("{tool} shim")),
    )?;
    Ok(())
}

fn targets_protected(workspace: &Path, _current: &Path, args: &[OsString]) -> bool {
    let workspace = fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let mut after_separator = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if !after_separator && arg == "--" {
            after_separator = true;
            continue;
        }
        let text = arg.to_str();
        if !after_separator && text.is_some_and(|value| value.starts_with('-')) {
            if matches!(text, Some("-t") | Some("--target-directory")) {
                if let Some(directory) = iter.next()
                    && path_in_workspace(&workspace, directory)
                {
                    return true;
                }
            } else if let Some(value) =
                text.and_then(|value| value.strip_prefix("--target-directory="))
                && path_in_workspace(&workspace, OsStr::new(value))
            {
                return true;
            }
            continue;
        }
        if path_in_workspace(&workspace, arg) {
            return true;
        }
    }
    false
}

fn path_in_workspace(workspace: &Path, arg: &OsStr) -> bool {
    let path = Path::new(arg);
    if !path.is_absolute() {
        return true;
    }
    let candidate = fs::canonicalize(path).unwrap_or_else(|_| {
        path.parent()
            .and_then(|parent| fs::canonicalize(parent).ok())
            .and_then(|parent| path.file_name().map(|name| parent.join(name)))
            .unwrap_or_else(|| path.to_path_buf())
    });
    candidate.starts_with(workspace)
}

fn find_real_tool(tool: &str) -> Result<PathBuf> {
    let current = std::env::current_exe()
        .ok()
        .and_then(|path| fs::canonicalize(path).ok());
    let path_env = std::env::var_os("PATH").context("PATH is not set")?;
    for dir in std::env::split_paths(&path_env) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(tool);
        if !crate::setup::is_executable_file(&candidate) {
            continue;
        }
        let canonical = fs::canonicalize(&candidate).ok();
        if canonical.as_ref() == current.as_ref() {
            continue;
        }
        return Ok(candidate);
    }
    bail!("real {tool} not found on PATH; remove the Flash shim or fix PATH")
}

fn exec_real(real: &Path, args: &[OsString]) -> u8 {
    let mut command = Command::new(real);
    command.args(args);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = command.exec();
        eprintln!("flash: cannot run {}: {error}", real.display());
        match error.kind() {
            std::io::ErrorKind::NotFound => 127,
            std::io::ErrorKind::PermissionDenied => 126,
            _ => 1,
        }
    }
    #[cfg(not(unix))]
    {
        match command.status() {
            Ok(status) => status
                .code()
                .and_then(|code| u8::try_from(code).ok())
                .unwrap_or(1),
            Err(error) => {
                eprintln!("flash: cannot run {}: {error}", real.display());
                1
            }
        }
    }
}

fn arguments_text(args: &[OsString]) -> String {
    let mut out = String::new();
    for arg in args {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&Path::new(arg).display().to_string());
    }
    out
}
