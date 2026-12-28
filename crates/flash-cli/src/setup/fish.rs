//! Fish support. Fish does not read POSIX startup files or `BASH_ENV`, so it
//! gets its own environment file and a `conf.d` file, which every fish shell
//! reads, interactive or not.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};

use super::{MARKER_END, MARKER_START, SetupPaths, path_bytes};

/// Fish's configuration folder. `XDG_CONFIG_HOME` describes only the current
/// user, so it is ignored when `home` is some other folder.
pub(crate) fn config_dir(home: &Path) -> PathBuf {
    let current = std::env::var_os("HOME").is_some_and(|value| Path::new(&value) == home);
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|dir| current && dir.is_absolute())
        .unwrap_or_else(|| home.join(".config"))
        .join("fish")
}

/// Flash's fish startup file, when the user has a fish configuration.
pub(super) fn hook_file(home: &Path) -> Option<PathBuf> {
    let config = config_dir(home);
    config.is_dir().then(|| config.join("conf.d/flash.fish"))
}

/// A hook written to the default folder before `XDG_CONFIG_HOME` was set.
pub(crate) fn default_hook_file(home: &Path) -> PathBuf {
    home.join(".config/fish/conf.d/flash.fish")
}

pub(crate) fn is_fish_file(file: &Path) -> bool {
    file.extension() == Some(OsStr::new("fish"))
}

/// Inside fish single quotes only `\'` and `\\` are escapes.
fn quote(path: &Path) -> Result<Vec<u8>> {
    let bytes = path_bytes(path)?;
    if bytes.contains(&0) {
        bail!("path {} contains a NUL byte", path.display());
    }
    let mut out = vec![b'\''];
    for byte in bytes {
        if byte == b'\'' || byte == b'\\' {
            out.push(b'\\');
        }
        out.push(byte);
    }
    out.push(b'\'');
    Ok(out)
}

pub(crate) fn render_env_file(
    flash_home: &Path,
    bin_dir: &Path,
    user_bin: Option<&Path>,
) -> Result<Vec<u8>> {
    let bin = quote(bin_dir)?;
    let mut out = b"set -gx FLASH_HOME ".to_vec();
    out.extend(quote(flash_home)?);
    out.extend_from_slice(b"\ntest \"$PATH[1]\" = ");
    out.extend_from_slice(&bin);
    out.extend_from_slice(b"; or set -gx PATH ");
    out.extend_from_slice(&bin);
    out.extend_from_slice(b" $PATH\n");
    if let Some(user_bin) = user_bin {
        let dir = quote(user_bin)?;
        out.extend_from_slice(b"contains -- ");
        out.extend_from_slice(&dir);
        out.extend_from_slice(b" $PATH; or set -gx PATH $PATH ");
        out.extend_from_slice(&dir);
        out.push(b'\n');
    }
    Ok(out)
}

/// Report a missing or outdated `env.fish`.
pub(super) fn check_env_file(paths: &SetupPaths, problems: &mut Vec<String>) {
    let file = paths.flash_home.join("env.fish");
    let bin = paths.flash_home.join("bin");
    let expected = render_env_file(&paths.flash_home, &bin, super::user_bin(paths).as_deref()).ok();
    if fs::read(&file).ok() != expected {
        problems.push(format!(
            "fish environment file {} is missing or outdated; run `flash setup`",
            file.display()
        ));
    }
}

/// The block for `conf.d/flash.fish`. `env_path` is the POSIX `env.sh`; bash
/// scripts started from fish still need it in `BASH_ENV`.
pub(super) fn managed_block(env_path: &Path) -> Result<Vec<u8>> {
    // A leftover hook must stay quiet once `env.fish` is gone.
    let env_fish = quote(&env_path.with_extension("fish"))?;
    let load = [
        b"test -f ".as_slice(),
        &env_fish,
        b"; and source ",
        &env_fish,
    ]
    .concat();
    block(&load, env_path)
}

/// As written before the existence check.
pub(super) fn earlier_managed_block(env_path: &Path) -> Result<Vec<u8>> {
    let env_fish = quote(&env_path.with_extension("fish"))?;
    block(&[b"source ".as_slice(), &env_fish].concat(), env_path)
}

fn block(load: &[u8], env_path: &Path) -> Result<Vec<u8>> {
    Ok([
        MARKER_START.as_bytes(),
        b"\n",
        load,
        b"\nset -gx BASH_ENV ",
        &quote(env_path)?,
        b"\n",
        MARKER_END.as_bytes(),
    ]
    .concat())
}
