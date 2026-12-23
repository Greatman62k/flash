//! How much free disk a snapshot needs before it is written.

use std::path::Path;

use crate::error::{Error, Result};
use crate::platform;
use crate::types::SnapshotKind;
use crate::vault::Vault;

#[cfg(test)]
thread_local! {
    static AVAILABLE_OVERRIDE: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Make this thread's free-space checks see `available` bytes.
#[cfg(test)]
fn set_available(available: Option<u64>) {
    AVAILABLE_OVERRIDE.set(available);
}

fn available_bytes(path: &Path) -> std::io::Result<u64> {
    #[cfg(test)]
    if let Some(available) = AVAILABLE_OVERRIDE.get() {
        return Ok(available);
    }
    platform::available_bytes(path)
}

/// The safety copy a restore or undo takes may use more of the disk than other
/// snapshots: it is often how the person gets files back on a nearly full one.
/// It is still required, and it still keeps a margin free.
fn floor_for(kind: SnapshotKind) -> u64 {
    match kind {
        SnapshotKind::PreRestore => platform::RESTORE_FREE_SPACE_FLOOR,
        SnapshotKind::Baseline
        | SnapshotKind::Auto
        | SnapshotKind::Guard
        | SnapshotKind::Manual => platform::FREE_SPACE_FLOOR,
    }
}

pub(super) fn ensure_free_space(path: &Path, kind: SnapshotKind) -> Result<()> {
    let required = floor_for(kind);
    let available = available_bytes(path).map_err(|error| Error::Io {
        action: "check free space at",
        path: path.to_path_buf(),
        source: error,
    })?;
    if available < required {
        return Err(Error::LowDiskSpace {
            path: path.to_path_buf(),
            available,
            required,
        });
    }
    Ok(())
}

/// Whether `vault` can take the safety copy a restore needs: the disk floor and
/// the vault's size limit. For a caller that changes something else before the
/// restore and must not start if the restore would be refused.
pub fn ensure_restore_possible(vault: &Vault) -> Result<()> {
    ensure_free_space(vault.root(), SnapshotKind::PreRestore)?;
    crate::vault::quota::ensure_under_limit(vault)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use tempfile::TempDir;

    use super::*;
    use crate::checkpoint::checkpoint;
    use crate::restore::restore_in_place;
    use crate::types::ObjectId;

    const MIB: u64 = 1024 * 1024;

    /// A workspace whose saved file was then deleted.
    fn damaged() -> (TempDir, Vault, PathBuf, ObjectId) {
        let temp = TempDir::new().expect("temp dir");
        let workspace = temp.path().join("ws");
        fs::create_dir_all(&workspace).expect("workspace");
        fs::write(workspace.join("file.txt"), "saved").expect("file");
        let vault = Vault::create(&temp.path().join("vault")).expect("vault");
        let saved = checkpoint(&vault, &workspace, SnapshotKind::Guard, None).expect("checkpoint");
        fs::remove_file(workspace.join("file.txt")).expect("damage");
        (temp, vault, workspace, saved)
    }

    #[test]
    fn restore_still_works_where_a_new_checkpoint_is_refused() {
        let (_temp, vault, workspace, saved) = damaged();
        set_available(Some(512 * MIB));

        let refused = checkpoint(&vault, &workspace, SnapshotKind::Guard, None);
        assert!(
            matches!(refused, Err(Error::LowDiskSpace { .. })),
            "{refused:?}"
        );

        restore_in_place(&vault, saved, &workspace, true).expect("restore on a low disk");
        set_available(None);
        assert_eq!(
            fs::read_to_string(workspace.join("file.txt")).expect("restored"),
            "saved"
        );
    }

    #[test]
    fn restore_is_refused_without_room_for_its_safety_copy() {
        let (_temp, vault, workspace, saved) = damaged();
        let head = vault.read_head().expect("head");
        set_available(Some(100 * MIB));

        let refused = restore_in_place(&vault, saved, &workspace, true);
        set_available(None);
        assert!(
            matches!(refused, Err(Error::LowDiskSpace { .. })),
            "{refused:?}"
        );
        assert!(!workspace.join("file.txt").exists(), "nothing may change");
        assert_eq!(vault.read_head().expect("head"), head);
    }

    #[test]
    fn only_the_safety_copy_before_a_restore_gets_the_lower_floor() {
        for kind in [
            SnapshotKind::Baseline,
            SnapshotKind::Auto,
            SnapshotKind::Guard,
            SnapshotKind::Manual,
        ] {
            assert_eq!(floor_for(kind), platform::FREE_SPACE_FLOOR, "{kind:?}");
        }
        assert_eq!(floor_for(SnapshotKind::PreRestore), 256 * MIB);
    }
}
