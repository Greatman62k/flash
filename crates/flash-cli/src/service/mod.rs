//! Background service installation.

pub mod launchd;
pub(crate) mod stall;
pub mod systemd;

pub use launchd::render as render_launchd_plist;
pub use systemd::render as render_systemd_unit;

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;

const DAEMON_FRESH_MS: u64 = 5_000;

/// Install the platform background service.
pub fn install(flash_home: &Path, current_exe: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        systemd::install(flash_home, current_exe)
    }
    #[cfg(target_os = "macos")]
    {
        launchd::install(flash_home, current_exe)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (flash_home, current_exe);
        anyhow::bail!("background service is not supported on this platform")
    }
}

/// Path of the installed platform service file, if it exists.
pub fn installed_path() -> Result<Option<std::path::PathBuf>> {
    #[cfg(target_os = "linux")]
    {
        systemd::installed_path()
    }
    #[cfg(target_os = "macos")]
    {
        launchd::installed_path()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        Ok(None)
    }
}

/// Stop and remove the platform service file, if present.
pub fn uninstall(flash_home: &Path) -> Result<Option<std::path::PathBuf>> {
    #[cfg(target_os = "linux")]
    {
        let _ = flash_home;
        systemd::uninstall()
    }
    #[cfg(target_os = "macos")]
    {
        let _ = flash_home;
        launchd::uninstall()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = flash_home;
        Ok(None)
    }
}

/// Check that the platform service is installed and active (or a daemon is heartbeating).
pub fn check(flash_home: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        systemd::check(flash_home)
    }
    #[cfg(target_os = "macos")]
    {
        launchd::check(flash_home)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = flash_home;
        anyhow::bail!("background service is not supported on this platform")
    }
}

pub(crate) fn user_home() -> Result<std::path::PathBuf> {
    if let Some(home) = std::env::var_os("HOME")
        && !home.is_empty()
    {
        return Ok(std::path::PathBuf::from(home));
    }
    crate::project::home_dir()
}

pub(crate) fn daemon_is_fresh(flash_home: &Path) -> bool {
    let now = match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        Err(_) => 0,
    };
    crate::project::daemon_is_fresh(flash_home, now, DAEMON_FRESH_MS)
}
