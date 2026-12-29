//! Content-addressed vault storage.

pub mod cache;
#[cfg(test)]
mod cache_tests;
pub(crate) mod fs;
pub mod gc;
pub mod objects;
pub mod quota;
pub(crate) mod shared_cache;
#[cfg(test)]
mod shared_cache_tests;
pub mod snapshot;
pub(crate) mod sparse;
#[cfg(test)]
mod sparse_tests;
pub mod tree;
mod verified;
#[cfg(test)]
mod verified_tests;

pub use cache::StatCache;
pub use gc::{
    DEFAULT_RETENTION_MS, Floor, GcReport, MIN_KEPT_ACTIVE_DAYS, MIN_KEPT_SNAPSHOTS,
    collect_garbage, collect_garbage_keeping, collect_garbage_with_floor,
};
pub use objects::{ObjectKind, SnapshotPin, Vault, VaultLock};
pub use sparse::has_refused_holes;
pub use tree::{EntryKind, Tree, TreeEntry};
