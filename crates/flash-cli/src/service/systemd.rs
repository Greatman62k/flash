use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::project;

pub fn render(exec: &Path, flash_home: &Path) -> String {
    format!(
        "[Unit]\nDescription=Flash workspace watcher\nAfter=default.target\n\n[Service]\nType=simple\nExecStart={} daemon\nRestart=on-failure\nRestartSec=2\nEnvironment=FLASH_HOME={}\n\n[Install]\nWantedBy=default.target\n",
        systemd_quote(exec),
        systemd_quote(flash_home)
    )
}

pub fn install(flash_home: &Path, current_exe: &Path) -> Result<()> {
    let path = unit_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    fs::write(&path, render(current_exe, flash_home))
        .with_context(|| format!("write {}", path.display()))?;
    run_systemctl(&["daemon-reload"])?;
    run_systemctl(&["enable", "--now", "flash.service"])?;
    Ok(())
}

pub fn check() -> Result<()> {
    let path = unit_path()?;
    if path.is_file() {
        Ok(())
    } else {
        bail!(
            "systemd user service is not installed at {}; run `flash setup`",
            path.display()
        )
    }
}

fn unit_path() -> Result<PathBuf> {
    Ok(project::home_dir()?.join(".config/systemd/user/flash.service"))
}

fn run_systemctl(args: &[&str]) -> Result<()> {
    let output = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .context("run systemctl --user")?;
    if !output.status.success() {
        bail!(
            "systemctl --user {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

fn systemd_quote(path: &Path) -> String {
    let text = path.to_string_lossy();
    if text
        .chars()
        .any(|character| character.is_whitespace() || character == '"' || character == '\\')
    {
        format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        text.into_owned()
    }
}
