//! Turn what a person typed into a snapshot id: the full id or a unique start of it.

use anyhow::{Result, bail};
use flash_engine::{ObjectId, Vault, history};

/// Shortest accepted start of an id. `flash log` shows 12 characters.
const MIN_PREFIX_LEN: usize = 8;

pub fn resolve(vault: &Vault, text: &str) -> Result<ObjectId> {
    // A full id is used as given, even one outside this project's HEAD chain.
    if let Ok(id) = ObjectId::from_hex(text) {
        return Ok(id);
    }
    if text.len() >= ObjectId::HEX_LEN || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        bail!("{text:?} is not a snapshot id; run `flash log` to see snapshots");
    }
    if text.len() < MIN_PREFIX_LEN {
        bail!("snapshot id {text:?} is too short; type at least {MIN_PREFIX_LEN} characters");
    }
    let prefix = text.to_ascii_lowercase();
    let mut matches = history(vault)?
        .into_iter()
        .map(|entry| entry.id)
        .filter(|id| id.to_hex().starts_with(&prefix));
    let Some(id) = matches.next() else {
        bail!("no snapshot starts with {text:?}; run `flash log` to see snapshots");
    };
    if matches.next().is_some() {
        bail!("more than one snapshot starts with {text:?}; type more characters");
    }
    Ok(id)
}
