#![forbid(unsafe_code)]

//! Flash engine: vault, checkpoints, restore, and watcher.

pub mod error;
pub mod platform;
pub mod types;
pub mod vault;
pub mod workspace;

pub use error::{Error, Result};
pub use types::{ObjectId, Snapshot, SnapshotKind};
pub use vault::{EntryKind, ObjectKind, StatCache, Tree, TreeEntry, Vault, VaultLock};
pub use workspace::{ScanPolicy, ScannedEntry, capture_file, capture_symlink, scan_workspace};
