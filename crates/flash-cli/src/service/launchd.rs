use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::project;

pub fn render(exec: &Path, flash_home: &Path) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>com.flash.watcher</string>
  <key>ProgramArguments</key>
  <array>
    <string>{}</string>
    <string>daemon</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>FLASH_HOME</key>
    <string>{}</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
</dict>
</plist>
"#,
        xml_escape(exec),
        xml_escape(flash_home)
    )
}

pub fn install(flash_home: &Path, current_exe: &Path) -> Result<()> {
    let path = plist_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    fs::write(&path, render(current_exe, flash_home))
        .with_context(|| format!("write {}", path.display()))?;
    let output = Command::new("launchctl")
        .args(["load", "-w"])
        .arg(&path)
        .output()
        .context("run launchctl load")?;
    if !output.status.success() {
        bail!(
            "launchctl load failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

pub fn check() -> Result<()> {
    let path = plist_path()?;
    if path.is_file() {
        Ok(())
    } else {
        bail!(
            "launchd agent is not installed at {}; run `flash setup`",
            path.display()
        )
    }
}

fn plist_path() -> Result<PathBuf> {
    Ok(project::home_dir()?.join("Library/LaunchAgents/com.flash.watcher.plist"))
}

fn xml_escape(path: &Path) -> String {
    path.to_string_lossy()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
