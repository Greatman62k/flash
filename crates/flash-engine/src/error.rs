use std::path::PathBuf;

use thiserror::Error;

use crate::types::ObjectId;

/// Engine errors.
#[derive(Debug, Error)]
pub enum Error {
    #[error("failed to {action} {path}: {source}; check permissions and free space, then retry")]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid object id {value:?}: {reason}; expected 64 hexadecimal characters")]
    InvalidObjectId { value: String, reason: &'static str },

    #[error("invalid tree entry name {name:?}: {reason}; use a single non-empty path component")]
    InvalidTreeName { name: Vec<u8>, reason: &'static str },

    #[error("tree contains duplicate entry {name:?}; remove the duplicate before saving")]
    DuplicateTreeEntry { name: Vec<u8> },

    #[error("tree is too large: {reason}; split the workspace or remove entries")]
    TreeTooLarge { reason: &'static str },

    #[error("malformed tree encoding: {reason}; the stored tree is damaged and cannot be restored")]
    MalformedTree { reason: &'static str },

    #[error(
        "unsupported tree encoding version {version}; use a Flash version that supports this vault"
    )]
    UnsupportedTreeVersion { version: u8 },

    #[error("invalid vault layout at {path}: {reason}; restore a valid vault or start a new one")]
    InvalidVaultLayout { path: PathBuf, reason: &'static str },

    #[error("invalid vault FORMAT at {path}: {reason}; restore a valid vault or start a new one")]
    InvalidVaultFormat { path: PathBuf, reason: &'static str },

    #[error("vault at {path} uses format version {version}; use a Flash version that supports it")]
    UnsupportedVaultVersion { path: PathBuf, version: u8 },

    #[error("invalid HEAD at {path}: {reason}; restore HEAD from a valid snapshot id")]
    InvalidHead { path: PathBuf, reason: &'static str },

    #[error(
        "object at {path} does not match its id {expected} (got {actual}); remove the damaged object and retry"
    )]
    CorruptObject {
        path: PathBuf,
        expected: ObjectId,
        actual: ObjectId,
    },

    #[error("invalid stat cache at {path}: {reason}; rebuild the cache by rescanning")]
    InvalidCache { path: PathBuf, reason: &'static str },

    #[error(
        "malformed snapshot encoding: {reason}; the stored snapshot is damaged and cannot be restored"
    )]
    MalformedSnapshot { reason: &'static str },

    #[error(
        "unsupported snapshot encoding version {version}; use a Flash version that supports this vault"
    )]
    UnsupportedSnapshotVersion { version: u8 },

    #[error("invalid workspace path {path}: {reason}; check the workspace and retry")]
    InvalidWorkspace { path: PathBuf, reason: &'static str },

    #[error("snapshot history is invalid: {reason}; repair or replace the vault")]
    InvalidHistory { reason: &'static str },

    #[error("restore target {path} is not empty; choose a new or empty directory")]
    TargetNotEmpty { path: PathBuf },

    #[error("invalid restore target {path}: {reason}; choose a writable directory")]
    InvalidTarget { path: PathBuf, reason: &'static str },

    #[error("no guarded command is available to undo; run a guarded Git command first")]
    NoGuardSnapshot,

    #[error(
        "snapshot {snapshot} does not contain any of the requested paths; check the paths and retry"
    )]
    NoMatchingPaths { snapshot: ObjectId },

    #[error("the filesystem watcher has stopped; restart the daemon or run `flash doctor`")]
    WatcherStopped,

    #[error("invalid watcher status at {path}: {reason}; restart the daemon or run `flash doctor`")]
    InvalidWatcherStatus { path: PathBuf, reason: &'static str },

    #[error("file {path} changed while it was being saved; retry after writes stop")]
    UnstableFile { path: PathBuf },

    #[error("path {path} is not a regular file; point Flash at a regular file")]
    NotRegularFile { path: PathBuf },

    #[error(
        "not enough free space at {path}: {available} bytes available, need {required}; free space and retry"
    )]
    LowDiskSpace {
        path: PathBuf,
        available: u64,
        required: u64,
    },
    #[error(
        "vault at {path} uses {used} bytes, which is at or over its size limit of {limit} bytes (set by MAX_BYTES in the vault directory); raise or remove it with `flash limit` and retry"
    )]
    VaultOverLimit {
        path: PathBuf,
        used: u64,
        limit: u64,
    },
    #[error(
        "vault at {path} uses {used} bytes with this save, which is at or over its size limit of {limit} bytes (set by MAX_BYTES in the vault directory), so the command was not run; the save is kept and listed by `flash log`. Raise or remove the limit with `flash limit` and retry"
    )]
    SaveCrossedLimit {
        path: PathBuf,
        used: u64,
        limit: u64,
        snapshot: ObjectId,
    },

    #[error(
        "cannot use the size limit in {path}: {reason}; set a valid one with `flash limit SIZE`, or remove it with `flash limit --remove`"
    )]
    InvalidVaultLimit { path: PathBuf, reason: &'static str },

    #[error(
        "{path} is a sparse file, {logical} bytes long with {holes} bytes of holes, which Flash would save as zeros; move it out of the workspace or shrink it, then retry"
    )]
    SparseFile {
        path: PathBuf,
        logical: u64,
        holes: u64,
    },

    #[error(
        "workspace changed while the checkpoint was being built at {path}; retry after writes stop"
    )]
    WorkspaceChanged { path: PathBuf },

    #[error(
        "{path} changed after the pre-restore snapshot was taken, so the restore stopped before overwriting or deleting it; retry once the edits stop"
    )]
    ChangedBeforeRestore { path: PathBuf },

    #[error(
        "restore failed after pre-restore snapshot {pre_restore_snapshot}: {reason}; the workspace may be partially modified; recover with `flash restore {pre_restore_snapshot} --yes`"
    )]
    RestoreFailed {
        pre_restore_snapshot: ObjectId,
        reason: String,
    },

    #[error(
        "workspace path {path} is a {kind}, which Flash does not support; remove it or move it outside the workspace and retry"
    )]
    UnsupportedFileType { path: PathBuf, kind: &'static str },

    #[error("Git lock file {path} did not clear; finish or remove the Git operation and retry")]
    GitLocked { path: PathBuf },
}

/// Engine result type.
impl Error {
    /// Whether a file or folder could not be used for want of permission.
    pub fn is_denied(&self) -> bool {
        matches!(self, Self::Io { source, .. } if source.kind() == std::io::ErrorKind::PermissionDenied)
    }
}

pub type Result<T> = std::result::Result<T, Error>;
