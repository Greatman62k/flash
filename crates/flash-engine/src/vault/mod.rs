//! Content-addressed vault storage.

pub mod objects;
pub mod tree;

pub use objects::{ObjectKind, Vault, VaultLock};
pub use tree::{EntryKind, Tree, TreeEntry};
