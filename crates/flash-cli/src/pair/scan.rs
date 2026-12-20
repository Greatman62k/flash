//! Reading every pair record in a Flash home.
//!
//! One loop serves both garbage collection (which must not guess when a record
//! is damaged) and `flash doctor` (which says which record is), so the two
//! cannot disagree about what counts as damaged.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use flash_engine::{ObjectId, ObjectKind, Vault};

use super::{DIR, PairRecord};

/// A record that parsed, and the project id it names as its partner.
pub(super) struct Parsed {
    pub record: PairRecord,
    pub partner_project: Option<String>,
}

/// One entry of a `pairs/` directory.
pub(super) struct Found {
    /// The worktree vault the entry sits in.
    pub vault_root: PathBuf,
    /// The error already says which file it was.
    pub parsed: Result<Parsed>,
}

/// Every entry of every `pairs/` directory under `<home>/projects`, except
/// those of the vault `skip`. Every entry is parsed, not only ones that look
/// like records: a damaged one might be the only thing naming a partner.
pub(super) fn scan(home: &Path, skip: Option<&Path>) -> Result<Vec<Found>> {
    let projects = home.join("projects");
    let vaults = match fs::read_dir(&projects) {
        Ok(vaults) => vaults,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("read {}", projects.display())),
    };
    let mut found = Vec::new();
    for vault in vaults {
        let vault_root = vault?.path();
        if skip == Some(vault_root.as_path()) {
            continue;
        }
        let Ok(records) = fs::read_dir(vault_root.join(DIR)) else {
            continue;
        };
        for record in records {
            let path = record?.path();
            let parsed = fs::read(&path)
                .with_context(|| format!("read {}", path.display()))
                .and_then(|bytes| parse(&bytes, &path));
            found.push(Found {
                vault_root: vault_root.clone(),
                parsed,
            });
        }
    }
    Ok(found)
}

fn parse(bytes: &[u8], path: &Path) -> Result<Parsed> {
    let record = PairRecord::from_bytes(bytes)
        .with_context(|| format!("read pair record {}", path.display()))?;
    Ok(Parsed {
        record,
        partner_project: PairRecord::partner_project_hex(bytes),
    })
}

/// Vaults opened for one pass over the records, each opened once.
///
/// Opening a vault walks all of it to check and tighten its permissions, so
/// opening it again for every record costs records times objects. An open
/// that failed is kept too, with its message: the answer for that vault does
/// not change between two records of one pass.
#[derive(Default)]
pub(super) struct OpenVaults {
    opened: HashMap<PathBuf, std::result::Result<Vault, String>>,
}

impl OpenVaults {
    /// The vault at `root`, or why it could not be opened.
    pub(super) fn get(&mut self, root: &Path) -> &std::result::Result<Vault, String> {
        self.opened
            .entry(root.to_path_buf())
            .or_insert_with(|| Vault::open(root).map_err(|error| error.to_string()))
    }

    /// Whether the worktree snapshot a record belongs to is gone from its
    /// vault. A vault that cannot be opened counts as not gone: the record is
    /// kept.
    pub(super) fn snapshot_is_gone(&mut self, vault_root: &Path, snapshot: ObjectId) -> bool {
        match self.get(vault_root) {
            Ok(vault) => !vault.object_path(ObjectKind::Snapshot, snapshot).exists(),
            Err(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault_with_snapshot(root: &Path, id: ObjectId, present: bool) -> Vault {
        let vault = Vault::create(root).expect("create vault");
        if present {
            fs::write(vault.object_path(ObjectKind::Snapshot, id), b"").expect("snapshot");
        }
        vault
    }

    fn id(number: u64) -> ObjectId {
        ObjectId::from_hex(&format!("{number:064x}")).expect("id")
    }

    #[test]
    fn a_vault_is_opened_once_for_every_record_of_a_pass() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path().join("vault");
        vault_with_snapshot(&root, id(1), true);
        let mut vaults = OpenVaults::default();
        assert!(!vaults.snapshot_is_gone(&root, id(1)));
        assert!(vaults.snapshot_is_gone(&root, id(2)));

        // Break the vault. A second open would now fail, and a vault that
        // cannot be opened counts as "not gone", so a pass that opened it
        // again would change its answer for a snapshot that is missing.
        fs::remove_file(root.join("FORMAT")).expect("break the vault");
        assert!(vaults.snapshot_is_gone(&root, id(2)));
        assert!(!vaults.snapshot_is_gone(&root, id(1)));
    }

    #[test]
    fn a_vault_that_cannot_be_opened_keeps_its_records_and_says_why_each_time() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path().join("not-a-vault");
        fs::create_dir_all(&root).expect("create directory");
        let mut vaults = OpenVaults::default();

        assert!(!vaults.snapshot_is_gone(&root, id(1)));
        let first = vaults.get(&root).as_ref().err().cloned();
        assert!(first.is_some_and(|message| !message.is_empty()));
        assert!(!vaults.snapshot_is_gone(&root, id(2)));
    }
}
