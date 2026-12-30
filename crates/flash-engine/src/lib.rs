#![forbid(unsafe_code)]

//! Flash engine: vault, checkpoints, restore, and watcher.

pub mod backfill;
pub mod checkpoint;
pub mod error;
pub mod history;
pub mod kept;
pub mod perf;
pub mod platform;
pub mod progress;
pub mod restore;
pub mod status;
pub mod types;
pub mod vault;
pub mod watch;
pub mod workspace;

pub use checkpoint::ensure_restore_possible;
pub use checkpoint::{
    BuiltSnapshot, SnapshotBuildReport, build_snapshot, build_snapshot_report, checkpoint,
    commit_snapshot,
};
pub use error::{Error, Result};
pub use history::{
    HistoryEntry, PathHistoryEntry, earlier_guard_snapshots, history, history_for_path,
    latest_guard_snapshot, latest_repository_snapshot, snapshot_at_or_before,
};
pub use kept::{KeptFile, KeptSet, PutBack, keep_files, kept_files, put_back};
pub use restore::{
    Loss, Removal, RestoreAction, RestoreChange, RestorePreview, RestoreReport, preview_restore,
    preview_restore_filtered, removals_since, restore_in_place, restore_in_place_filtered,
    restore_to_new_dir, restore_to_new_dir_filtered, verify_snapshot,
};
pub use status::{ProjectStatus, project_status};
pub use types::{ObjectId, Snapshot, SnapshotKind};
pub use vault::{
    DEFAULT_RETENTION_MS, EntryKind, Floor, GcReport, MIN_KEPT_ACTIVE_DAYS, MIN_KEPT_SNAPSHOTS,
    ObjectKind, SnapshotPin, StatCache, Tree, TreeEntry, Vault, VaultLock, collect_garbage,
    collect_garbage_keeping, collect_garbage_with_floor, has_refused_holes,
};
pub use watch::{WatchConfig, WatcherHandle};
pub use workspace::{
    PathFilter, ScanPolicy, ScanReport, ScannedEntry, capture_file, capture_symlink,
    scan_workspace, scan_workspace_report,
};
