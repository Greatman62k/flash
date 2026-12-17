//! Content-addressed vault storage.

pub mod cache;
pub(crate) mod fs;
pub mod objects;
pub mod snapshot;
pub mod tree;

pub use cache::StatCache;
pub use objects::{ObjectKind, Vault, VaultLock};
pub use tree::{EntryKind, Tree, TreeEntry};
