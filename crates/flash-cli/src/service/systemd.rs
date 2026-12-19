use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use anyhow::{Context, Result, bail};

pub fn render(exec: &Path, flash_home: &Path) -> Result<String> {
    Ok(format!(
        "[Unit]\nDescription=Flash workspace watcher\nAfter=default.target\n\n[Service]\nType=simple\nExecStart={} daemon\nRestart=on-failure\nRestartSec=2\nEnvironment=FLASH_HOME={}\n\n[Install]\nWantedBy=default.target\n",
        systemd_quote(exec)?,
        systemd_quote(flash_home)?
    ))
}

pub fn install(flash_home: &Path, current_exe: &Path) -> Result<()> {
    let path = unit_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let contents = render(current_exe, flash_home)?;
    crate::project::write_private_atomic(&path, contents.as_bytes())?;
    run_systemctl(&["daemon-reload"])?;
    run_systemctl(&["enable", "flash.service"])?;
    run_systemctl(&["restart", "flash.service"])?;
    Ok(())
}

pub fn installed_path() -> Result<Option<PathBuf>> {
    let path = unit_path()?;
    match fs::symlink_metadata(&path) {
        Ok(_) => Ok(Some(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("stat {}", path.display())),
    }
}

/// Stop and disable the user unit, then remove its file. A container without a
/// running user manager can still remove the unit file; the daemon lock check
/// in `uninstall` decides whether a purge is safe.
pub fn uninstall() -> Result<Option<PathBuf>> {
    let Some(path) = installed_path()? else {
        return Ok(None);
    };
    let _ = systemctl_output(&["disable", "--now", "flash.service"]);
    fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
    let _ = systemctl_output(&["daemon-reload"]);
    Ok(Some(path))
}

pub fn check(flash_home: &Path) -> Result<()> {
    let path = unit_path()?;
    if !path.is_file() {
        bail!(
            "systemd user service is not installed at {}; run `flash setup`",
            path.display()
        );
    }
    match systemctl_output(&["is-active", "flash.service"]) {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => {
            if crate::service::daemon_is_fresh(flash_home) {
                return Ok(());
            }
            let status = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let detail = if status.is_empty() {
                String::new()
            } else {
                format!(" (status: {status})")
            };
            bail!("systemd user service flash.service is not active{detail}; run `flash setup`")
        }
        Err(error) => {
            if crate::service::daemon_is_fresh(flash_home) {
                return Ok(());
            }
            bail!("cannot check systemd user service flash.service: {error}; run `flash setup`")
        }
    }
}

pub fn unit_path_for(home: &Path, xdg_config_home: Option<&OsStr>) -> PathBuf {
    let base = match xdg_config_home {
        Some(value) if !value.is_empty() => {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                path
            } else {
                home.join(".config")
            }
        }
        _ => home.join(".config"),
    };
    base.join("systemd/user/flash.service")
}

fn unit_path() -> Result<PathBuf> {
    Ok(unit_path_for(
        &crate::service::user_home()?,
        std::env::var_os("XDG_CONFIG_HOME").as_deref(),
    ))
}

fn systemctl_output(args: &[&str]) -> Result<Output> {
    Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .context("run systemctl --user")
}

fn run_systemctl(args: &[&str]) -> Result<()> {
    let output = systemctl_output(args)?;
    if !output.status.success() {
        bail!(
            "systemctl --user {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

fn systemd_quote(path: &Path) -> Result<String> {
    let text = path
        .to_str()
        .context("path is not valid UTF-8; systemd unit files require UTF-8")?;
    if text.contains(['\n', '\r', '\0']) {
        bail!("path contains a newline or NUL byte; systemd unit files cannot represent it");
    }
    let escaped = text.replace('%', "%%");
    if escaped
        .chars()
        .any(|character| character.is_whitespace() || character == '"' || character == '\\')
    {
        Ok(format!(
            "\"{}\"",
            escaped.replace('\\', "\\\\").replace('"', "\\\"")
        ))
    } else {
        Ok(escaped)
    }
}
