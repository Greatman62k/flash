#![forbid(unsafe_code)]

//! Flash engine: vault, checkpoints, restore, and watcher.

pub mod checkpoint;
pub mod error;
pub mod history;
pub mod platform;
pub mod restore;
pub mod status;
pub mod types;
pub mod vault;
pub mod watch;
pub mod workspace;

pub use checkpoint::{BuiltSnapshot, build_snapshot, checkpoint, commit_snapshot};
pub use error::{Error, Result};
pub use history::{HistoryEntry, history, latest_guard_snapshot};
pub use restore::{
    RestoreAction, RestoreChange, RestorePreview, RestoreReport, preview_restore, restore_in_place,
    restore_to_new_dir, verify_snapshot,
};
pub use status::{ProjectStatus, project_status};
pub use types::{ObjectId, Snapshot, SnapshotKind};
pub use vault::{
    DEFAULT_RETENTION_MS, EntryKind, GcReport, ObjectKind, StatCache, Tree, TreeEntry, Vault,
    VaultLock, collect_garbage,
};
pub use watch::{WatchConfig, WatcherHandle};
pub use workspace::{ScanPolicy, ScannedEntry, capture_file, capture_symlink, scan_workspace};
