use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

pub fn render(exec: &Path, flash_home: &Path) -> Result<String> {
    Ok(format!(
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
        xml_escape(exec)?,
        xml_escape(flash_home)?
    ))
}

pub fn install(flash_home: &Path, current_exe: &Path) -> Result<()> {
    let path = plist_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let contents = render(current_exe, flash_home)?;
    crate::project::write_private_atomic(&path, contents.as_bytes())?;
    let _ = Command::new("launchctl")
        .args(["unload", "-w"])
        .arg(&path)
        .output();
    run_launchctl_load(&path)?;
    let uid = current_uid()?;
    let target = format!("gui/{uid}/com.flash.watcher");
    let output = Command::new("launchctl")
        .args(["kickstart", "-k", &target])
        .output()
        .context("run launchctl kickstart")?;
    if !output.status.success() {
        bail!(
            "launchctl kickstart failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(())
}

pub fn installed_path() -> Result<Option<PathBuf>> {
    let path = plist_path()?;
    match fs::symlink_metadata(&path) {
        Ok(_) => Ok(Some(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("stat {}", path.display())),
    }
}

/// Unload the launchd agent, then remove its plist.
pub fn uninstall() -> Result<Option<PathBuf>> {
    let Some(path) = installed_path()? else {
        return Ok(None);
    };
    let _ = Command::new("launchctl")
        .args(["unload", "-w"])
        .arg(&path)
        .output();
    fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
    Ok(Some(path))
}

pub fn check(flash_home: &Path) -> Result<()> {
    let path = plist_path()?;
    if !path.is_file() {
        bail!(
            "launchd agent is not installed at {}; run `flash setup`",
            path.display()
        );
    }
    match Command::new("launchctl")
        .args(["list", "com.flash.watcher"])
        .output()
    {
        Ok(output) if output.status.success() => Ok(()),
        Ok(_) => {
            if crate::service::daemon_is_fresh(flash_home) {
                Ok(())
            } else {
                bail!("launchd agent com.flash.watcher is not loaded; run `flash setup`")
            }
        }
        Err(error) => {
            if crate::service::daemon_is_fresh(flash_home) {
                Ok(())
            } else {
                bail!("cannot check launchd agent com.flash.watcher: {error}; run `flash setup`")
            }
        }
    }
}

fn run_launchctl_load(path: &Path) -> Result<()> {
    let output = Command::new("launchctl")
        .args(["load", "-w"])
        .arg(path)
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

fn current_uid() -> Result<String> {
    let output = Command::new("id").arg("-u").output().context("run id -u")?;
    if !output.status.success() {
        bail!("id -u failed: {}", String::from_utf8_lossy(&output.stderr));
    }
    let text = String::from_utf8(output.stdout).context("id -u output is not UTF-8")?;
    let uid = text.trim();
    if uid.is_empty() || !uid.chars().all(|character| character.is_ascii_digit()) {
        bail!("id -u returned an invalid uid: {uid}");
    }
    Ok(uid.to_string())
}

fn plist_path() -> Result<PathBuf> {
    Ok(crate::service::user_home()?.join("Library/LaunchAgents/com.flash.watcher.plist"))
}

fn xml_escape(path: &Path) -> Result<String> {
    let text = path
        .to_str()
        .context("path is not valid UTF-8; launchd plist files require UTF-8")?;
    if text.contains(['\n', '\r', '\0']) {
        bail!("path contains a newline or NUL byte; launchd plist files cannot represent it");
    }
    Ok(text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;"))
}
