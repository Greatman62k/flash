//! Background service installation.

pub mod launchd;
pub mod systemd;

pub use launchd::render as render_launchd_plist;
pub use systemd::render as render_systemd_unit;

use std::path::Path;

use anyhow::Result;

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

/// Check that the platform service file is installed.
pub fn check() -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        systemd::check()
    }
    #[cfg(target_os = "macos")]
    {
        launchd::check()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        anyhow::bail!("background service is not supported on this platform")
    }
}
