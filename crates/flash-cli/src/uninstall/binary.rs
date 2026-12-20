//! Removing the Flash executable itself for `flash uninstall --binary`.
//!
//! A binary installed by Cargo is removed through `cargo uninstall flash-cli`
//! (using the Cargo home its metadata lives in). Otherwise the executable is
//! deleted only when it is a regular file in a folder the current user owns
//! and not in a system path. Every refusal names the reason and the command
//! that removes it.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use anyhow::{Context, Result, bail};

#[cfg(unix)]
use std::os::unix::fs::MetadataExt;

/// What happened to the executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinaryOutcome {
    /// Removed by `cargo uninstall flash-cli` from this Cargo home.
    Cargo { path: PathBuf, cargo_home: PathBuf },
    /// Removed directly from a user-owned folder.
    Deleted(PathBuf),
    /// The executable was already gone.
    AlreadyGone(PathBuf),
}

/// Remove the executable at `path`.
pub fn remove(path: &Path) -> Result<BinaryOutcome> {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if let Some(cargo_home) = cargo_home_if_managed(&path) {
        return cargo_uninstall(&path, &cargo_home);
    }
    remove_manual(&path)
}

fn cargo_home_if_managed(exe: &Path) -> Option<PathBuf> {
    if exe.file_name() != Some(OsStr::new("flash")) {
        return None;
    }
    let bin_dir = exe.parent()?;
    if bin_dir.file_name() != Some(OsStr::new("bin")) {
        return None;
    }
    let cargo_home = bin_dir.parent()?;
    cargo_metadata_lists_flash(cargo_home).then(|| cargo_home.to_path_buf())
}

fn cargo_metadata_lists_flash(cargo_home: &Path) -> bool {
    if let Ok(bytes) = fs::read(cargo_home.join(".crates2.json"))
        && let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes)
    {
        return crates2_lists_flash(&value);
    }
    fs::read_to_string(cargo_home.join(".crates.toml"))
        .is_ok_and(|text| crates_toml_lists_flash(&text))
}

fn crates2_lists_flash(value: &serde_json::Value) -> bool {
    let Some(installs) = value.get("installs").and_then(|value| value.as_object()) else {
        return false;
    };
    installs.iter().any(|(key, entry)| {
        key.split_whitespace().next() == Some("flash-cli")
            && entry
                .get("bins")
                .and_then(|bins| bins.as_array())
                .is_some_and(|bins| bins.iter().any(|bin| bin.as_str() == Some("flash")))
    })
}

fn crates_toml_lists_flash(contents: &str) -> bool {
    let mut in_flash = false;
    for line in contents.lines() {
        let line = line.trim();
        if in_flash {
            if line.contains("\"flash\"") {
                return true;
            }
            if line.contains(']') {
                in_flash = false;
            }
        } else if line.starts_with("\"flash-cli ") {
            if line.contains("\"flash\"") {
                return true;
            }
            in_flash = !line.contains(']');
        }
    }
    false
}

fn cargo_uninstall(exe: &Path, cargo_home: &Path) -> Result<BinaryOutcome> {
    let output = match Command::new("cargo")
        .arg("uninstall")
        .arg("flash-cli")
        .env("CARGO_HOME", cargo_home)
        .output()
    {
        Ok(output) => output,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => bail!(
            "cannot remove the Flash binary at {}: `cargo` was not found on PATH; run `cargo uninstall flash-cli` yourself",
            exe.display()
        ),
        Err(error) => bail!(
            "cannot run `cargo uninstall flash-cli` for {}: {error}; run `cargo uninstall flash-cli` yourself",
            exe.display()
        ),
    };
    if !output.status.success() {
        let detail = command_detail(&output);
        bail!(
            "`cargo uninstall flash-cli` failed for {}: {detail}; run `cargo uninstall flash-cli` yourself",
            exe.display()
        );
    }
    if fs::symlink_metadata(exe).is_ok() {
        bail!(
            "`cargo uninstall flash-cli` reported success, but {} still exists; remove it yourself with `rm {}`",
            exe.display(),
            exe.display()
        );
    }
    Ok(BinaryOutcome::Cargo {
        path: exe.to_path_buf(),
        cargo_home: cargo_home.to_path_buf(),
    })
}

fn command_detail(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("exit status {}", output.status)
    }
}

fn remove_manual(exe: &Path) -> Result<BinaryOutcome> {
    if is_system_location(exe) {
        bail!(
            "cannot remove the Flash binary at {}: it is in a system-owned path; remove it yourself with `rm {}` (use `sudo` if the folder is system-owned)",
            exe.display(),
            exe.display()
        );
    }
    let metadata = match fs::symlink_metadata(exe) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(BinaryOutcome::AlreadyGone(exe.to_path_buf()));
        }
        Err(error) => return Err(error).with_context(|| format!("stat {}", exe.display())),
    };
    if !metadata.file_type().is_file() {
        bail!(
            "cannot remove the Flash binary at {}: it is not a regular file; remove it yourself with `rm {}` (or `rm -r {}` if it is a directory)",
            exe.display(),
            exe.display(),
            exe.display()
        );
    }
    check_owner(exe, &metadata)?;
    match fs::remove_file(exe) {
        Ok(()) => Ok(BinaryOutcome::Deleted(exe.to_path_buf())),
        Err(error) => bail!(
            "could not remove the Flash binary at {}: {error}; remove it yourself with `rm {}` (use `sudo` if permissions require)",
            exe.display(),
            exe.display()
        ),
    }
}

#[cfg(unix)]
fn check_owner(exe: &Path, metadata: &fs::Metadata) -> Result<()> {
    let current = nix::unistd::Uid::current().as_raw();
    if metadata.uid() != current {
        bail!(
            "cannot remove the Flash binary at {}: the file is owned by uid {}, not you; remove it yourself with `sudo rm {}`",
            exe.display(),
            metadata.uid(),
            exe.display()
        );
    }
    let parent = exe
        .parent()
        .context("Flash binary has no parent directory")?;
    let parent_metadata =
        fs::metadata(parent).with_context(|| format!("stat {}", parent.display()))?;
    if parent_metadata.uid() != current {
        bail!(
            "cannot remove the Flash binary at {}: its folder {} is owned by uid {}, not you; remove it yourself with `sudo rm {}`",
            exe.display(),
            parent.display(),
            parent_metadata.uid(),
            exe.display()
        );
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_owner(exe: &Path, _metadata: &fs::Metadata) -> Result<()> {
    bail!(
        "cannot remove the Flash binary at {}: removing the executable is only supported on Unix; remove it yourself",
        exe.display()
    )
}

fn is_system_location(path: &Path) -> bool {
    const ROOTS: &[&str] = &[
        "/bin",
        "/sbin",
        "/usr",
        "/opt",
        "/System",
        "/Library",
        "/Applications",
    ];
    ROOTS.iter().any(|root| path.starts_with(root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crates2_metadata_detects_the_flash_binary() {
        let value: serde_json::Value = serde_json::from_str(
            r#"{"installs":{"flash-cli 0.1.0 (git+https://example.invalid/flash.git#abc)":{"bins":["flash"]},"other 1.0.0 (registry+x)":{"bins":["other"]}}}"#,
        )
        .expect("json");
        assert!(crates2_lists_flash(&value));
        let other: serde_json::Value =
            serde_json::from_str(r#"{"installs":{"other 1.0.0 (registry+x)":{"bins":["flash"]}}}"#)
                .expect("json");
        assert!(!crates2_lists_flash(&other));
    }

    #[test]
    fn crates_toml_metadata_detects_the_flash_binary() {
        let single =
            "[v1]\n\"flash-cli 0.1.0 (git+https://example.invalid/flash.git#abc)\" = [\"flash\"]\n";
        assert!(crates_toml_lists_flash(single));
        let multiline = "[v1]\n\"flash-cli 0.1.0 (git+https://example.invalid/flash.git#abc)\" = [\n    \"flash\",\n]\n";
        assert!(crates_toml_lists_flash(multiline));
        let other =
            "[v1]\n\"flash-cli 0.1.0 (git+https://example.invalid/flash.git#abc)\" = [\"other\"]\n";
        assert!(!crates_toml_lists_flash(other));
    }

    #[test]
    fn system_paths_are_refused_but_user_paths_are_not() {
        for path in [
            "/bin/flash",
            "/sbin/flash",
            "/usr/bin/flash",
            "/usr/local/bin/flash",
            "/opt/homebrew/bin/flash",
            "/System/flash",
            "/Library/flash",
            "/Applications/flash",
        ] {
            assert!(is_system_location(Path::new(path)), "{path}");
        }
        for path in [
            "/home/user/.cargo/bin/flash",
            "/tmp/flash/bin/flash",
            "/Users/user/.local/bin/flash",
        ] {
            assert!(!is_system_location(Path::new(path)), "{path}");
        }
    }
}
