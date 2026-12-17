//! Content-addressed vault storage.

pub mod cache;
pub(crate) mod fs;
pub mod gc;
pub mod objects;
pub mod snapshot;
pub mod tree;

pub use cache::StatCache;
pub use gc::{DEFAULT_RETENTION_MS, GcReport, collect_garbage};
pub use objects::{ObjectKind, SnapshotPin, Vault, VaultLock};
pub use tree::{EntryKind, Tree, TreeEntry};
