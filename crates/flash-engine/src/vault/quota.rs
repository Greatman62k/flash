//! An optional size limit for one vault.
//!
//! A vault has no limit unless its directory holds a `MAX_BYTES` file with the
//! largest size in bytes as one decimal number. A checkpoint is refused while
//! the vault is at or over that size, before anything is written: the guarded
//! command is blocked, history is never deleted to make room, and the limit is
//! lifted by raising the number or removing the file. One checkpoint can take
//! the vault past the limit; the save in front of a command is checked again
//! once stored, so that command does not run. Restores and undo are never
//! refused for the limit, although their safety copy can add to the vault.
//!
//! A file that cannot be read as a size is an error, not "no limit": a limit
//! that quietly stopped applying because of a typo would be worse than a block.
//!
//! [`set_limit`] and [`remove_limit`] are what `flash limit` calls. The file
//! can still be written by hand; the format has not changed.

use std::fs;
use std::io;

use crate::error::{Error, Result};
use crate::platform;
use crate::status::directory_size;
use crate::vault::Vault;
use crate::vault::fs::{io_error, write_atomic};

/// File in the vault directory that holds the limit.
pub const LIMIT_FILE: &str = "MAX_BYTES";

/// The limit in bytes, or `None` when the vault has none.
pub fn limit(vault: &Vault) -> Result<Option<u64>> {
    let path = vault.root().join(LIMIT_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(Error::Io {
                action: "read",
                path,
                source: error,
            });
        }
    };
    let invalid = |reason| Error::InvalidVaultLimit {
        path: path.clone(),
        reason,
    };
    match text.trim().parse::<u64>() {
        Ok(0) => Err(invalid("the limit must be greater than zero")),
        Ok(bytes) => Ok(Some(bytes)),
        Err(_) => Err(invalid("it is not a whole number of bytes")),
    }
}

/// Set the limit to `bytes`, replacing any limit already there, including one
/// that cannot be read. The file is replaced whole and synced, so a crash leaves
/// the old limit or the new one, never half of one. Zero is refused: it would
/// block every checkpoint, which is what `flash off` is for.
pub fn set_limit(vault: &Vault, bytes: u64) -> Result<()> {
    if bytes == 0 {
        return Err(Error::InvalidVaultLimit {
            path: vault.root().join(LIMIT_FILE),
            reason: "the limit must be greater than zero",
        });
    }
    write_atomic(vault.root(), LIMIT_FILE, format!("{bytes}\n").as_bytes())
}

/// Remove the limit. Returns whether there was one to remove.
pub fn remove_limit(vault: &Vault) -> Result<bool> {
    let path = vault.root().join(LIMIT_FILE);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(io_error("remove", &path, error)),
    }
    platform::sync_dir(vault.root())
        .map_err(|error| io_error("sync directory", vault.root(), error))?;
    Ok(true)
}

/// Fail if the vault is at or over its limit, measuring it now.
pub fn ensure_under_limit(vault: &Vault) -> Result<()> {
    let Some(limit) = limit(vault)? else {
        return Ok(());
    };
    let used = directory_size(vault.root())?;
    if used >= limit {
        return Err(Error::VaultOverLimit {
            path: vault.root().to_path_buf(),
            used,
            limit,
        });
    }
    Ok(())
}

/// What `flash status` says when the limit is the problem, given a size the
/// caller already has (status keeps a short-lived cached one).
pub(crate) fn problem_for_status(vault: &Vault, used: u64) -> Option<String> {
    match limit(vault) {
        Ok(Some(limit)) if used >= limit => Some(format!(
            "the vault is at its size limit: {} MiB used of {} MiB (MAX_BYTES)",
            used / (1024 * 1024),
            limit / (1024 * 1024)
        )),
        Ok(_) => None,
        Err(error) => Some(format!("the vault's size limit cannot be used: {error}")),
    }
}
