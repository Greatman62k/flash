#![forbid(unsafe_code)]

//! Flash engine: vault, checkpoints, restore, and watcher.

pub mod error;
pub mod platform;
pub mod types;
pub mod vault;

pub use error::{Error, Result};
pub use types::{ObjectId, Snapshot, SnapshotKind};
pub use vault::{EntryKind, ObjectKind, Tree, TreeEntry, Vault, VaultLock};
